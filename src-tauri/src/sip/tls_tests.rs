use super::{dialog::tests::offline_dialog, inbound, wire, SipEngine};
use crate::models::{Account, CallState, SrtpMode, Transport};
use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, UdpSocket};
use tokio::time::timeout;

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
async fn client(listener: &TcpListener, transport: Transport) -> (Arc<SipEngine>, Account) {
    let mut account =
        inbound::tests::context("1001", "pbx.example", "127.0.0.1", false, false).account;
    account.server = "127.0.0.1".into();
    account.port = listener.local_addr().unwrap().port();
    account.srtp = if transport == Transport::Tls {
        SrtpMode::Required
    } else {
        SrtpMode::Disabled
    };
    account.transport = transport;

    let socket = wire::SipSocket::from(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let mut engine = SipEngine::without_transport_for_test();
    engine.socket = Some(Arc::new(socket));
    (Arc::new(engine), account)
}

async fn test_endpoint(
    listener: &TcpListener,
    trust: bool,
) -> (Arc<SipEngine>, Account, tokio_rustls::TlsAcceptor) {
    let (engine, account) = client(listener, Transport::Tls).await;
    let (acceptor, config) = wire::tests::test_pair(trust);
    engine
        .socket
        .as_ref()
        .unwrap()
        .set_test_client_config(config);
    (engine, account, acceptor)
}

async fn read_packet<S: tokio::io::AsyncRead + Unpin>(peer: &mut BufReader<S>) -> String {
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
    .expect("SIP packet over the connected stream")
}

fn response(message: &str, status: &str, headers: &str) -> String {
    let mut response = format!("SIP/2.0 {status}\r\n");
    for name in ["Via", "From", "To", "Call-ID", "CSeq"] {
        let value = super::parsing::extract_header(message, name).unwrap();
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str(&format!("{headers}Content-Length: 0\r\n\r\n"));
    response
}

async fn respond<S: tokio::io::AsyncWrite + Unpin>(
    peer: &mut S,
    message: &str,
    status: &str,
    headers: &str,
) {
    peer.write_all(response(message, status, headers).as_bytes())
        .await
        .unwrap();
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
async fn tcp_authenticates_and_rings_on_the_same_connection_without_using_udp() {
    let (listener, udp) = wire::tests::tls_peer_with_udp_probe().await.unwrap();
    let (engine, account) = client(&listener, Transport::Tcp).await;
    let task = tokio::spawn(engine.clone().recv_loop());
    engine
        .register_account(&account, &AtomicBool::new(false))
        .await
        .unwrap();
    let (tcp, endpoint) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    let mut peer = BufReader::new(tcp);
    let request = read_packet(&mut peer).await;
    assert!(request.starts_with("REGISTER "));
    assert_eq!(
        super::parsing::extract_header(&request, "User-Agent"),
        Some(concat!("Calltrix/", env!("CARGO_PKG_VERSION")))
    );
    assert!(request.contains(&format!("Via: SIP/2.0/TCP {endpoint};")));
    let contact = format!("Contact: <sip:1001@{endpoint};transport=tcp>");
    assert!(request.contains(&contact));
    respond(&mut peer, &request, "401 Unauthorized", "WWW-Authenticate: Digest realm=\"pbx.example\", nonce=\"sample\", algorithm=MD5, qop=\"auth\"\r\n").await;
    let authorized = read_packet(&mut peer).await;
    assert!(authorized.contains("Authorization: Digest "));
    assert!(!authorized.contains(&account.password));
    assert!(authorized.contains(&contact));
    respond(
        &mut peer,
        &authorized,
        "200 OK",
        &format!("{contact};expires=300\r\n"),
    )
    .await;
    let invite = incoming(false)
        .replace("SIP/2.0/TLS", "SIP/2.0/TCP")
        .replace("transport=tls", "transport=tcp");
    peer.write_all(invite.as_bytes()).await.unwrap();
    assert!(read_packet(&mut peer).await.starts_with("SIP/2.0 100 "));
    let ringing = read_packet(&mut peer).await;
    assert!(ringing.starts_with("SIP/2.0 180 "));
    assert!(ringing.contains(&contact));
    assert_eq!(engine.get_active_calls().len(), 1);
    assert!(udp.try_recv(&mut [0; 8]).is_err());
    drop(peer);
    timeout(WAIT, async {
        while !engine.registered_accounts.read().is_empty() || !engine.get_active_calls().is_empty()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("lost TCP must release the binding and the call");
    engine.stop();
    timeout(WAIT, task).await.unwrap().unwrap();
}

#[tokio::test]
async fn mixed_transport_reuses_tcp_for_large_messages_and_keeps_udp_registration() {
    let (listener, udp) = wire::tests::tls_peer_with_udp_probe().await.unwrap();
    let (engine, account) = client(&listener, Transport::UdpTcp).await;
    let task = tokio::spawn(engine.clone().recv_loop());
    engine
        .register_account(&account, &AtomicBool::new(false))
        .await
        .unwrap();
    let mut buf = [0; 4096];
    let (len, endpoint) = timeout(WAIT, udp.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    let request = std::str::from_utf8(&buf[..len]).unwrap();
    assert!(request.starts_with("REGISTER "));
    assert!(request.contains("Via: SIP/2.0/UDP "));
    let ok = response(request, "200 OK", "Expires: 300\r\n");
    udp.send_to(ok.as_bytes(), endpoint).await.unwrap();
    timeout(WAIT, async {
        while engine.registered_account_id().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let registrar = udp.local_addr().unwrap();
    assert!(engine
        .initial_request_destination(&account, "stale", registrar, 1600)
        .await
        .is_err());
    engine
        .send_message_with_id("1002", "short", &account, "small".into())
        .await
        .unwrap();
    let (len, source) = timeout(WAIT, udp.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(source, endpoint);
    assert!(buf[..len].starts_with(b"MESSAGE "));
    assert!(buf[..len].ends_with(b"short"));
    let body = "é".repeat(750);
    engine
        .send_message_with_id("1002", &body, &account, "large".into())
        .await
        .unwrap();
    let (tcp, local) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    let mut peer = BufReader::new(tcp);
    let message = read_packet(&mut peer).await;
    assert!(message.starts_with("MESSAGE "));
    assert!(message.contains(&format!("Via: SIP/2.0/TCP {local};")));
    assert!(message.contains(&format!("Contact: <sip:1001@{local};transport=tcp>")));
    assert!(message.ends_with(&body));
    engine
        .send_message_with_id("1002", &body, &account, "another".into())
        .await
        .unwrap();
    assert!(read_packet(&mut peer).await.ends_with(&body));
    assert_eq!(engine.socket.as_ref().unwrap().stream_flows().len(), 1);
    drop(peer);
    timeout(WAIT, async {
        while engine.registered_accounts.read()[&account.id]
            .mixed_tcp
            .is_some()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("auxiliary EOF should retire just that flow");
    assert_eq!(
        engine
            .ensure_account_registered_with_current_configuration(&account)
            .unwrap()
            .1,
        registrar
    );
    engine.unregister_account(&account.id);
    let (len, source) = timeout(WAIT, udp.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(source, endpoint);
    assert!(std::str::from_utf8(&buf[..len])
        .unwrap()
        .contains("Expires: 0"));
    engine.stop();
    timeout(WAIT, task).await.unwrap().unwrap();
}

#[tokio::test]
async fn tls_register_challenge_required_srtp_and_connection_loss() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (engine, account, acceptor) = test_endpoint(&listener, true).await;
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
    let (listener, plain) = wire::tests::tls_peer_with_udp_probe().await.unwrap();
    let (engine, account, acceptor) = test_endpoint(&listener, false).await;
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
    assert!(engine.socket.as_ref().unwrap().stream_flows().is_empty());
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
