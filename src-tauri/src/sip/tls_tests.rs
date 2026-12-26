use super::{dialog::tests::offline_dialog, inbound, wire, SipEngine};
use crate::models::{Account, CallState, SrtpMode, Transport};
use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::time::timeout;
use tokio_rustls::server::TlsStream;

const WAIT: Duration = Duration::from_secs(5);

#[tokio::test]
async fn eof_during_unregister_blocks_other_identities_until_expiry_but_allows_retry() {
    let (engine, _peer) = offline_dialog(CallState::Connected).await;
    let token = "[fd43:5458::1]:5061".parse().unwrap();
    let now = std::time::Instant::now();
    let account = {
        let mut regs = engine.registered_accounts.write();
        let ctx = regs.get_mut("account-1").unwrap();
        ctx.server_addr = Some(token);
        ctx.account.transport = Transport::Tls;
        ctx.tls_binding_until = Some(now + Duration::from_secs(61));
        ctx.pending_unregister = true;
        ctx.account.clone()
    };
    engine.tls_connection_closed(token);
    assert!(engine
        .confirm_previous_accounts_offline(&account)
        .await
        .is_ok());
    let mut other = account.clone();
    other.id = "account-2".into();
    assert!(engine
        .confirm_previous_accounts_offline(&other)
        .await
        .is_err());
    assert!(!engine.tls_handover_blocked(&other, now + Duration::from_secs(62)));
    let mut downgraded = account;
    downgraded.transport = Transport::Udp;
    assert!(engine.tls_handover_blocked(&downgraded, now));
}
type Peer = BufReader<TlsStream<TcpStream>>;

async fn test_endpoint(
    trust: bool,
) -> (
    Arc<SipEngine>,
    Account,
    TcpListener,
    tokio_rustls::TlsAcceptor,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut account =
        inbound::tests::context("1001", "pbx.example", "127.0.0.1", false, false).account;
    account.server = "127.0.0.1".into();
    account.port = listener.local_addr().unwrap().port();
    account.transport = Transport::Tls;
    account.srtp = SrtpMode::Required;

    let (acceptor, config) = wire::tests::test_pair(trust);
    let socket = wire::SipSocket::from(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    socket.set_test_client_config(config);
    let mut engine = SipEngine::without_transport_for_test();
    engine.socket = Some(Arc::new(socket));
    (Arc::new(engine), account, listener, acceptor)
}

async fn read_packet(peer: &mut Peer) -> String {
    timeout(WAIT, async {
        let mut text = String::new();
        while !text.ends_with("\r\n\r\n") {
            assert!(peer.read_line(&mut text).await.unwrap() > 0);
            assert!(text.len() < 32768);
        }
        let length: usize = super::parsing::extract_header(&text, "Content-Length")
            .unwrap()
            .parse()
            .unwrap();
        let mut body = vec![0; length];
        peer.read_exact(&mut body).await.unwrap();
        text.push_str(std::str::from_utf8(&body).unwrap());
        text
    })
    .await
    .expect("SIP packet over verified TLS")
}

async fn respond(peer: &mut Peer, message: &str, status: &str, headers: &str) {
    let mut response = format!("SIP/2.0 {status}\r\n");
    for name in ["Via", "From", "To", "Call-ID", "CSeq"] {
        let value = super::parsing::extract_header(message, name).unwrap();
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str(&format!("{headers}Content-Length: 0\r\n\r\n"));
    peer.write_all(response.as_bytes()).await.unwrap();
}

fn incoming(secure: bool) -> String {
    let profile = if secure { "RTP/SAVP" } else { "RTP/AVP" };
    let crypto = if secure {
        "a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwd\r\n"
    } else {
        ""
    };
    let body = format!("v=0\r\no=- 10 1 IN IP4 127.0.0.1\r\ns=test\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 22000 {profile} 0\r\na=rtpmap:0 PCMU/8000\r\n{crypto}");
    format!(
        "INVITE sip:1001@pbx.example SIP/2.0\r\n\
        Via: SIP/2.0/TLS 127.0.0.1:5061;branch=z9hG4bK-test-{secure}\r\n\
        From: <sip:1002@pbx.example>;tag=test\r\nTo: <sip:1001@pbx.example>\r\n\
        Max-Forwards: 70\r\nCall-ID: test-{secure}\r\nCSeq: 1 INVITE\r\n\
        Contact: <sip:1002@127.0.0.1:5061;transport=tls>\r\n\
        Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn tls_register_challenge_required_srtp_and_connection_loss() {
    let (engine, account, listener, acceptor) = test_endpoint(true).await;
    let task = tokio::spawn(engine.clone().recv_loop());
    let accept = async {
        let (tcp, endpoint) = listener.accept().await.unwrap();
        (
            BufReader::new(acceptor.accept(tcp).await.unwrap()),
            endpoint,
        )
    };
    let stopped = AtomicBool::new(false);
    let (result, (mut peer, endpoint)) = timeout(WAIT, async {
        tokio::join!(engine.register_account(&account, &stopped), accept)
    })
    .await
    .unwrap();
    result.unwrap();
    let request = read_packet(&mut peer).await;
    assert!(request.starts_with("REGISTER sip:pbx.example SIP/2.0"));
    assert!(request.contains(&format!("Via: SIP/2.0/TLS {endpoint};")));
    assert!(request.contains(&format!("Contact: <sip:1001@{endpoint};transport=tls>")));
    assert!(!request.contains("Authorization:"));
    // Timer E must not retransmit on reliable transport.
    assert!(timeout(Duration::from_millis(650), peer.read_u8())
        .await
        .is_err());
    respond(&mut peer,&request,"401 Unauthorized","WWW-Authenticate: Digest realm=\"pbx.example\", nonce=\"sample\", algorithm=MD5, qop=\"auth\"\r\n").await;
    let authorized = read_packet(&mut peer).await;
    assert!(authorized.contains("Authorization: Digest "));
    assert!(!authorized.contains(&account.password));
    respond(&mut peer, &authorized, "200 OK", "Expires: 300\r\n").await;
    peer.write_all(incoming(false).as_bytes()).await.unwrap();
    assert!(read_packet(&mut peer).await.starts_with("SIP/2.0 488 "));
    assert_eq!(engine.registered_account_id().as_deref(), Some("account-1"));
    assert!(engine.get_active_calls().is_empty());
    peer.write_all(incoming(true).as_bytes()).await.unwrap();
    assert!(read_packet(&mut peer).await.starts_with("SIP/2.0 100 "));
    let ringing = read_packet(&mut peer).await;
    assert!(ringing.starts_with("SIP/2.0 180 "));
    assert!(ringing.contains(&format!("Contact: <sip:1001@{endpoint};transport=tls>")));
    assert_eq!(engine.get_active_calls().len(), 1);
    drop(peer);
    timeout(WAIT, async {
        while !engine.registered_accounts.read().is_empty() || !engine.get_active_calls().is_empty()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("closed TLS flow must release its registration and call");
    engine.stop();
    timeout(WAIT, task).await.unwrap().unwrap();
}

#[tokio::test]
async fn certificate_failure_stops_registration_without_udp_retry() {
    let (engine, account, listener, acceptor) = test_endpoint(false).await;
    let plain = UdpSocket::bind(listener.local_addr().unwrap())
        .await
        .unwrap();
    let stopped = AtomicBool::new(false);
    let (result, _) = timeout(WAIT, async {
        tokio::join!(engine.register_account(&account, &stopped), async {
            let (tcp, _) = listener.accept().await.unwrap();
            assert!(acceptor.accept(tcp).await.is_err());
        })
    })
    .await
    .unwrap();
    assert!(result
        .unwrap_err()
        .contains("certificate verification failed"));
    assert!(engine.registered_accounts.read().is_empty());
    assert!(engine.socket.as_ref().unwrap().tls_flows().is_empty());
    assert!(timeout(Duration::from_millis(100), plain.recv(&mut [0; 8]))
        .await
        .is_err());
    engine.stop();
}

#[tokio::test]
async fn late_close_is_scoped_to_the_authenticated_connection() {
    let (engine, _peer) = offline_dialog(CallState::Connected).await;
    let token = "[fd43:5458::1]:5061".parse().unwrap();
    let other = "[fd43:5458::2]:5061".parse().unwrap();
    engine
        .calls
        .write()
        .values_mut()
        .next()
        .unwrap()
        .remote_addr = Some(token);
    engine
        .registered_accounts
        .write()
        .values_mut()
        .next()
        .unwrap()
        .server_addr = Some(other);
    engine.tls_connection_closed(token);
    assert_eq!(
        engine.calls.read().values().next().unwrap().state,
        CallState::Disconnected
    );
    assert_eq!(engine.registered_accounts.read().len(), 1);
    engine.tls_connection_closed(other);
    assert!(engine.registered_accounts.read().is_empty());
}
