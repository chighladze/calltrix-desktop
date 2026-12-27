use super::*;
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::{RootCertStore, ServerConfig};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

const WAIT: Duration = Duration::from_secs(3);
const RESPONSE: &str =
    "SIP/2.0 200 OK\r\nVia: SIP/2.0/TLS 127.0.0.1;branch=z9hG4bK-wire\r\nContent-Length: 0\r\n\r\n";

fn register(port: u16) -> String {
    format!(
        "REGISTER sip:pbx.invalid SIP/2.0\r\n\
             Via: SIP/2.0/UDP 127.0.0.1:{port};branch=z9hG4bK-wire;rport\r\n\
             Contact: <sip:100@127.0.0.1:{port}>\r\n\
             CSeq: 1 REGISTER\r\nContent-Length: 0\r\n\r\n"
    )
}

pub(in crate::sip) fn test_pair(trust_root: bool) -> (TlsAcceptor, Arc<ClientConfig>) {
    let rcgen::CertifiedKey { cert, signing_key } = rcgen::generate_simple_self_signed(vec![
        "pbx.invalid".to_string(),
        "127.0.0.1".to_string(),
    ])
    .unwrap();
    let key = PrivatePkcs8KeyDer::from(signing_key.serialize_der());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server = ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], key.into())
        .unwrap();
    let mut roots = RootCertStore::empty();
    if trust_root {
        roots.add(cert.der().clone()).unwrap();
    }
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    (TlsAcceptor::from(Arc::new(server)), Arc::new(config))
}

async fn socket() -> SipSocket {
    UdpSocket::bind("127.0.0.1:0").await.unwrap().into()
}

// Windows may reserve a port for one protocol only. Bind the UDP downgrade
// probe first, then keep both sockets open on the same loopback address.
pub(in crate::sip) async fn tls_peer_with_udp_probe() -> io::Result<(TcpListener, UdpSocket)> {
    let mut retries = 16;
    loop {
        let probe = UdpSocket::bind("127.0.0.1:0").await?;
        match TcpListener::bind(probe.local_addr()?).await {
            Ok(listener) => return Ok((listener, probe)),
            Err(error)
                if retries > 0
                    && matches!(
                        error.kind(),
                        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                    ) =>
            {
                retries -= 1;
            }
            Err(error) => return Err(error),
        }
    }
}

#[tokio::test]
async fn trusted_flow_routes_replies_and_cannot_be_reused_after_close() {
    let wire = socket().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = listener.local_addr().unwrap();
    let (acceptor, config) = test_pair(true);
    wire.set_test_client_config(config);
    let request = register(wire.local_addr().unwrap().port());
    let mut first = None;

    for _ in 0..2 {
        let server = async {
            let (socket, client) = listener.accept().await.unwrap();
            (acceptor.accept(socket).await.unwrap(), client)
        };
        let (connected, (mut server, client)) = timeout(WAIT, async {
            tokio::join!(wire.connect_tls("pbx.invalid", peer), server)
        })
        .await
        .unwrap();

        let token = connected.unwrap();
        assert!(is_tls(token));
        assert_eq!(physical_peer(token), peer);
        assert_eq!(wire.local_tls_addr(token), Some(client));
        assert_eq!(wire.tls_flows(), vec![token]);
        if let Some(old) = first {
            assert_ne!(token.ip(), physical_peer(token).ip());
            assert_ne!(token, old);
            assert!(wire.try_send_to(request.as_bytes(), old).is_err());
        }
        first = Some(token);
        assert_eq!(
            wire.try_send_to(request.as_bytes(), token).unwrap(),
            request.len()
        );

        let mut input = BufReader::new(&mut server);
        let frame = timeout(WAIT, framing::next_packet(&mut input, WAIT))
            .await
            .unwrap()
            .unwrap();
        let frame = std::str::from_utf8(&frame).unwrap();
        assert!(frame.contains(&format!(
            "Via: SIP/2.0/TLS {client};branch=z9hG4bK-wire;rport"
        )));
        assert!(frame.contains(&format!("Contact: <sip:100@{client};transport=tls>")));

        server.write_all(b"\r\n").await.unwrap();
        server.flush().await.unwrap();
        server.write_all(b"\r\n").await.unwrap();
        server.flush().await.unwrap();
        let mut pong = [0u8; 2];
        timeout(WAIT, server.read_exact(&mut pong))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&pong, b"\r\n");
        // A UDP-shaped Via cannot enter a TLS transaction. The following
        // valid reply spans a receive timeout and a coalesced second reply.
        server
            .write_all(RESPONSE.replace("/TLS ", "/UDP ").as_bytes())
            .await
            .unwrap();
        server.write_all(&RESPONSE.as_bytes()[..14]).await.unwrap();
        server.flush().await.unwrap();
        let mut buffer = [0u8; 1024];
        assert!(
            timeout(Duration::from_millis(20), wire.receive(&mut buffer))
                .await
                .is_err()
        );
        server.write_all(&RESPONSE.as_bytes()[14..]).await.unwrap();
        server.write_all(RESPONSE.as_bytes()).await.unwrap();
        server.flush().await.unwrap();
        for _ in 0..2 {
            let WireEvent::Packet(size, source) = timeout(WAIT, wire.receive(&mut buffer))
                .await
                .unwrap()
                .unwrap()
            else {
                panic!("expected complete SIP frame")
            };
            assert_eq!(source, token);
            assert_eq!(&buffer[..size], RESPONSE.as_bytes());
        }

        server.shutdown().await.unwrap();
        assert!(
            matches!(timeout(WAIT, wire.receive(&mut buffer)).await.unwrap().unwrap(),
            WireEvent::Closed(source) if source == token)
        );
        assert!(wire.local_tls_addr(token).is_none());
        assert!(wire.send_to(request.as_bytes(), token).await.is_err());
    }
}

#[tokio::test]
async fn untrusted_or_wrong_hostname_never_exposes_a_flow_or_downgrades() {
    for (trusted, name) in [(false, "pbx.invalid"), (true, "other.invalid")] {
        let wire = socket().await;
        let (listener, plain) = tls_peer_with_udp_probe().await.unwrap();
        let peer = listener.local_addr().unwrap();
        let (acceptor, config) = test_pair(trusted);
        let server = async {
            let (socket, _) = listener.accept().await.unwrap();
            assert!(acceptor.accept(socket).await.is_err());
        };
        let (result, _) = timeout(WAIT, async {
            tokio::join!(wire.connect_tls_with_config(name, peer, config), server)
        })
        .await
        .unwrap();
        let message = result.unwrap_err();
        assert!(message.contains("TLS") && message.contains("certificate"));
        assert!(!message.contains(name));
        assert!(wire.tls_flows().is_empty());
        assert!(
            timeout(Duration::from_millis(100), plain.recv(&mut [0; 64]))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn shutdown_cancels_a_pending_handshake_and_rejects_another_connection() {
    let wire = socket().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = listener.local_addr().unwrap();
    wire.set_test_client_config(test_pair(true).1);
    let server = async {
        let (_tcp, _) = listener.accept().await.unwrap();
        wire.shutdown();
    };
    let (result, _) = timeout(WAIT, async {
        tokio::join!(wire.connect_tls("pbx.invalid", peer), server)
    })
    .await
    .unwrap();
    assert!(result.is_err());
    assert!(wire.connect_tls("pbx.invalid", peer).await.is_err());
    assert!(wire.tls_flows().is_empty());
}

#[tokio::test]
async fn framing_is_octet_exact_bounded_and_rejects_ambiguous_lengths() {
    let valid =
        "MESSAGE sip:100@pbx.invalid SIP/2.0\r\nv: SIP/2.0/TLS 127.0.0.1\r\nl: 6\r\n\r\né\r\n\r\n";
    let packet = format!("{valid}{RESPONSE}");
    let mut stream = BufReader::with_capacity(1, packet.as_bytes());
    for expected in [valid, RESPONSE] {
        let frame = framing::next_packet(&mut stream, WAIT).await.unwrap();
        assert_eq!(frame.as_slice(), expected.as_bytes());
        assert!(framing::matches_via(&frame, "SIP/2.0/TLS"));
    }

    for field in [
        "",
        "l: 0\r\n",
        "Content-Length: 0",
        "l: +1",
        "l: -1",
        "l: 1\r\nContent-Length: 1",
        "l: 1\r\n l: 1",
        "l: 32768",
        "Content-Length: 18446744073709551616",
        "l: 5",
    ] {
        let msg = format!("SIP/2.0 200 OK\r\nVia: SIP/2.0/TLS 127.0.0.1\r\n{field}\r\n\r\nx");
        let mut stream = msg.as_bytes();
        if field.starts_with("l: 0") || field == "Content-Length: 0" {
            // A single zero-length frame is valid regardless of trailing octets.
            assert!(framing::next_packet(&mut stream, WAIT).await.is_ok());
        } else {
            assert!(framing::next_packet(&mut stream, WAIT).await.is_err());
        }
    }
    let too_long = vec![b'x'; 32769];
    assert!(framing::next_packet(&mut too_long.as_slice(), WAIT)
        .await
        .is_err());
}

#[test]
fn updates_local_contacts_preserving_reply_via_redirect_target_and_body() {
    let address = "127.0.0.1:5999".parse().unwrap();
    let body =
        "Via: SIP/2.0/UDP 127.0.0.1:5060;branch=test\r\nContact: <sip:100@127.0.0.1:5060>\r\n";
    let packet = format!(
        "SIP/2.0 200 OK\r\n\
        Via: SIP/2.0/TLS 192.0.2.1:5061;branch=z9hG4bK-x\r\n\
        Via: SIP/2.0/UDP 192.0.2.15:5060;branch=z9hG4bK-y\r\n\
        Contact: <sip:100@127.0.0.1:5060>\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let frame = framing::tls_packet(packet.as_bytes(), address, 5060).unwrap();
    let frame = std::str::from_utf8(&frame).unwrap();
    assert!(frame.contains("Contact: <sip:100@127.0.0.1:5999;transport=tls>"));
    assert!(frame.contains("Via: SIP/2.0/UDP 192.0.2.15:5060;branch=z9hG4bK-y"));
    assert!(frame.ends_with(body));
    let preformatted = framing::tls_packet(frame.as_bytes(), address, 5060).unwrap();
    assert_eq!(preformatted.as_slice(), frame.as_bytes());
    let local = frame.replace(":5999;transport=tls>", ":5999>");
    let updated = framing::tls_packet(local.as_bytes(), address, 5060).unwrap();
    assert_eq!(updated.as_slice(), frame.as_bytes());

    let redirect = packet.replace("200 OK", "302 Moved Temporarily");
    let frame = framing::tls_packet(redirect.as_bytes(), address, 5060).unwrap();
    assert_eq!(frame.as_slice(), redirect.as_bytes());
    assert!(framing::check_udp(frame.as_slice()).is_err());
    assert!(framing::check_udp(
        b"INVITE sip:100@pbx.invalid SIP/2.0\r\n\r\na=crypto:1 inline:synthetic\r\n"
    )
    .is_err());
}
