use std::hash::{DefaultHasher, Hash, Hasher};

use super::parsing::{
    collect_via_headers, extract_param, extract_single_header, extract_tag_from_to,
};
use super::USER_AGENT;

pub(super) fn generate_tag() -> String {
    format!("{:08x}", rand::random::<u32>())
}

pub(super) fn generate_branch() -> String {
    format!("z9hG4bK{:08x}", rand::random::<u32>())
}

/// A response to a locally originated transaction must echo our Via,
/// including the protocol used for that request.
pub(super) fn response_branch(msg: &str, src: std::net::SocketAddr) -> Option<String> {
    let via = extract_single_header(msg, "Via")?;
    if !via
        .split_whitespace()
        .next()?
        .eq_ignore_ascii_case(super::wire::via_protocol(src))
    {
        return None;
    }
    extract_param(via, "branch")
}

fn stateless_transaction_tag(call_id: &str, cseq: &str) -> String {
    let mut hasher = DefaultHasher::new();
    call_id.hash(&mut hasher);
    cseq.hash(&mut hasher);
    format!("{:08x}", hasher.finish() as u32)
}

pub(super) fn build_stateless_response(msg: &str, status: u16, reason: &str) -> Option<String> {
    let via_headers = collect_via_headers(msg);
    let from = extract_single_header(msg, "From")?;
    let to = extract_single_header(msg, "To")?;
    let call_id = extract_single_header(msg, "Call-ID")?;
    let cseq = extract_single_header(msg, "CSeq")?;
    if via_headers.is_empty() || from.is_empty() || to.is_empty() || call_id.is_empty() {
        return None;
    }

    let tagged_to = if extract_tag_from_to(to).is_empty() {
        format!("{to};tag={}", stateless_transaction_tag(call_id, cseq))
    } else {
        to.to_string()
    };
    Some(format!(
        "SIP/2.0 {status} {reason}\r\n\
         {via_headers}\
         From: {from}\r\n\
         To: {tagged_to}\r\n\
         Call-ID: {call_id}\r\n\
         CSeq: {cseq}\r\n\
         User-Agent: {USER_AGENT}\r\n\
         Content-Length: 0\r\n\r\n"
    ))
}

pub(super) fn build_invite_not_acceptable_response(
    via_headers: &str,
    from_header: &str,
    to_header: &str,
    local_tag: &str,
    call_id: &str,
    invite_cseq: u32,
) -> String {
    format!(
        "SIP/2.0 488 Not Acceptable Here\r\n\
         {via_headers}\
         From: {from_header}\r\n\
         To: {to_header};tag={local_tag}\r\n\
         Call-ID: {call_id}\r\n\
         CSeq: {invite_cseq} INVITE\r\n\
         User-Agent: {USER_AGENT}\r\n\
         Content-Length: 0\r\n\r\n"
    )
}

pub(super) fn build_in_dialog_invite_error_response(
    status: u16,
    reason: &str,
    via_headers: &str,
    from_header: &str,
    to_header: &str,
    call_id: &str,
    invite_cseq: u32,
) -> String {
    format!(
        "SIP/2.0 {status} {reason}\r\n\
         {via_headers}\
         From: {from_header}\r\n\
         To: {to_header}\r\n\
         Call-ID: {call_id}\r\n\
         CSeq: {invite_cseq} INVITE\r\n\
         User-Agent: {USER_AGENT}\r\n\
         Content-Length: 0\r\n\r\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stateless_response_preserves_transaction_headers_without_payload() {
        let request = "MESSAGE sip:1001@pbx.example SIP/2.0\r\n\
                       Via: SIP/2.0/UDP 192.0.2.10:5060;branch=z9hG4bK-test\r\n\
                       From: <sip:1002@pbx.example>;tag=remote\r\n\
                       To: <sip:1001@pbx.example>\r\n\
                       Call-ID: synthetic-call\r\n\
                       CSeq: 7 MESSAGE\r\n\
                       Content-Length: 4\r\n\r\ntest";

        let response = build_stateless_response(request, 404, "Not Found").unwrap();
        assert!(response.starts_with("SIP/2.0 404 Not Found\r\n"));
        assert!(response.contains("Call-ID: synthetic-call\r\n"));
        assert!(response.contains("CSeq: 7 MESSAGE\r\n"));
        assert!(response.contains("To: <sip:1001@pbx.example>;tag="));
        assert!(response.ends_with("Content-Length: 0\r\n\r\n"));
        assert!(!response.contains("\r\n\r\ntest"));
    }

    #[test]
    fn stateless_response_is_stable_and_ignores_body_header_lines() {
        let request = "MESSAGE sip:1001@pbx.example SIP/2.0\r\n\
                       Via: SIP/2.0/UDP 192.0.2.10:5060;branch=z9hG4bK-test\r\n\
                       From: <sip:1002@pbx.example>;tag=remote\r\n\
                       To: <sip:1001@pbx.example>\r\n\
                       Call-ID: synthetic-call\r\n\
                       CSeq: 7 MESSAGE\r\n\
                       Content-Length: 35\r\n\r\n\
                       Via: SIP/2.0/UDP attacker:5060";

        let first = build_stateless_response(request, 400, "Bad Request").unwrap();
        let second = build_stateless_response(request, 400, "Bad Request").unwrap();
        assert_eq!(first, second);
        assert_eq!(first.matches("\r\nVia:").count(), 1);

        let duplicate_call_id = request.replacen(
            "Call-ID: synthetic-call",
            "Call-ID: synthetic-call\r\ni: duplicate",
            1,
        );
        assert!(build_stateless_response(&duplicate_call_id, 400, "Bad Request").is_none());
    }
}

/// RFC 3261 non-INVITE client transaction. The receive-loop owns timer E/F;
/// no per-call task survives a stopped engine. Local disconnect is independent.
pub(super) struct NonInviteTransaction {
    packet: String,
    destination: std::net::SocketAddr,
    pub(super) method: &'static str,
    cseq: u32,
    branch: String,
    deadline: std::time::Instant,
    next_send: std::time::Instant,
    interval: std::time::Duration,
    provisional: bool,
    pub(super) waiting_for_provisional: bool,
}

pub(super) const NON_INVITE_T1: std::time::Duration = std::time::Duration::from_millis(500);
pub(super) const NON_INVITE_T2: std::time::Duration = std::time::Duration::from_secs(4);
pub(super) const NON_INVITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(32);

pub(super) fn non_invite_interval(
    current: std::time::Duration,
    provisional: bool,
) -> std::time::Duration {
    if provisional {
        NON_INVITE_T2
    } else {
        current.saturating_mul(2).min(NON_INVITE_T2)
    }
}

impl NonInviteTransaction {
    pub(super) fn new(
        packet: String,
        destination: std::net::SocketAddr,
        method: &'static str,
        cseq: u32,
        branch: String,
        now: std::time::Instant,
        waiting_for_provisional: bool,
    ) -> Self {
        Self {
            packet,
            destination,
            method,
            cseq,
            branch,
            deadline: now + NON_INVITE_TIMEOUT,
            next_send: now + NON_INVITE_T1,
            interval: NON_INVITE_T1,
            provisional: false,
            waiting_for_provisional,
        }
    }

    pub(super) fn send(&self, socket: &super::wire::SipSocket) {
        match socket.try_send_to(self.packet.as_bytes(), self.destination) {
            Ok(sent) if sent == self.packet.len() => {}
            _ => tracing::warn!(method = self.method, "[SIP] Termination send unconfirmed"),
        }
    }

    pub(super) fn start_after_provisional(
        &mut self,
        socket: &super::wire::SipSocket,
        now: std::time::Instant,
    ) {
        if self.waiting_for_provisional && now < self.deadline {
            self.waiting_for_provisional = false;
            self.deadline = now + NON_INVITE_TIMEOUT;
            self.next_send = now + NON_INVITE_T1;
            self.send(socket);
        }
    }

    fn due(&mut self, now: std::time::Instant) -> bool {
        if super::wire::is_stream(self.destination)
            || self.waiting_for_provisional
            || now < self.next_send
            || now >= self.deadline
        {
            return false;
        }
        self.interval = non_invite_interval(self.interval, self.provisional);
        self.next_send = now + self.interval;
        true
    }
}

impl super::SipEngine {
    pub(super) fn service_termination_transactions(&self, now: std::time::Instant) {
        let mut calls = self.calls.write();
        for call in calls.values_mut() {
            let Some(tx) = call.termination.as_mut() else {
                continue;
            };
            if now >= tx.deadline {
                tracing::warn!(
                    call_id = call.call_id,
                    method = tx.method,
                    "[SIP] Local teardown complete; remote termination unconfirmed (timeout)"
                );
                call.termination = None;
            } else if tx.due(now) {
                if let Some(socket) = &self.socket {
                    tx.send(socket);
                }
            }
        }
    }

    pub(super) fn handle_termination_response(
        &self,
        msg: &str,
        status: u16,
        src: std::net::SocketAddr,
    ) {
        if !(100..700).contains(&status) {
            return;
        }
        let (Some(id), Some(cseq), Some(from), Some(to), Some(branch)) = (
            extract_single_header(msg, "Call-ID"),
            extract_single_header(msg, "CSeq"),
            extract_single_header(msg, "From"),
            extract_single_header(msg, "To"),
            response_branch(msg, src),
        ) else {
            return;
        };
        let mut calls = self.calls.write();
        let Some(call) = calls.values_mut().find(|call| call.call_id_header == id) else {
            return;
        };
        let Some(tx) = call.termination.as_mut() else {
            return;
        };
        if tx.waiting_for_provisional
            || src != tx.destination
            || cseq != format!("{} {}", tx.cseq, tx.method)
            || branch != tx.branch
            || extract_tag_from_to(from) != call.local_tag
            || (tx.method == "BYE" && extract_tag_from_to(to) != call.remote_tag)
        {
            return;
        }
        if status < 200 {
            tx.provisional = true;
            return;
        }
        tracing::info!(
            call_id = call.call_id,
            method = tx.method,
            sip_status = status,
            "[SIP] Termination transaction received final response"
        );
        call.termination = None;
    }

    pub(super) fn send_invite_ack(
        &self,
        call: &mut super::types::SipCall,
        response: &str,
        status: u16,
        src: std::net::SocketAddr,
        cseq: u32,
    ) {
        let (Some(socket), Some(to)) = (&self.socket, extract_single_header(response, "To")) else {
            return;
        };
        let Some(attempt) = call
            .local_invite
            .as_ref()
            .map(|operation| &operation.attempt.identity)
            .filter(|attempt| attempt.cseq == cseq)
        else {
            return;
        };
        let packet = if status < 300 {
            let Some(ack) = self.build_dialog_ack(call, cseq) else {
                return;
            };
            ack
        } else {
            // A non-2xx ACK belongs to the exact challenged/failed INVITE attempt.
            // Dialog INFO/REFER and target refresh cannot change its URI or branch.
            let request_uri = &attempt.request_uri;
            let route_headers = &attempt.route_headers;
            format!("ACK {} SIP/2.0\r\nVia: SIP/2.0/UDP {}:{};branch={}{}\r\nMax-Forwards: 70\r\n{route_headers}From: <sip:{}@{}>;tag={}\r\nTo: {}\r\nCall-ID: {}\r\nCSeq: {} ACK\r\nContent-Length: 0\r\n\r\n",
                request_uri, self.contact_ip(), self.local_port(), attempt.via_branch, self.via_rport_param(),
                call.local_user, call.local_domain, call.local_tag, to, call.call_id_header, cseq)
        };
        call.completed_acks
            .send(socket, attempt, status, src, to, packet);
    }
}

#[cfg(test)]
pub(super) mod termination_tests {
    use super::*;
    use crate::models::{CallActionSource, CallDirection, CallProgressStage, CallState};
    use crate::sip::{hold, SipEngine};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tokio::net::UdpSocket;

    pub(in crate::sip) async fn engine(early: bool) -> (SipEngine, UdpSocket) {
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut engine = SipEngine::without_transport_for_test();
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        socket.writable().await.unwrap();
        engine.socket = Some(Arc::new(socket.into()));
        let (mut call, _) = hold::tests::pending_call(Instant::now());
        call.state = if early {
            CallState::Dialing
        } else {
            CallState::Connected
        };
        call.direction = CallDirection::Outgoing;
        call.connected_at = (!early).then(|| "2026-01-01T00:00:00Z".into());
        call.hold_transaction = None;
        call.pending_local_hold = None;
        call.local_invite.as_mut().unwrap().purpose = if early {
            super::super::types::LocalInvitePurpose::Initial
        } else {
            super::super::types::LocalInvitePurpose::Reinvite
        };
        call.local_invite
            .as_mut()
            .unwrap()
            .attempt
            .identity
            .destination = peer.local_addr().unwrap();
        call.remote_addr = Some(peer.local_addr().unwrap());
        engine.calls.write().insert(1, call);
        (engine, peer)
    }

    pub(in crate::sip) async fn receive(peer: &UdpSocket) -> String {
        let mut bytes = [0; 4096];
        let (len, _) = tokio::time::timeout(Duration::from_secs(1), peer.recv_from(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        String::from_utf8(bytes[..len].to_vec()).unwrap()
    }

    fn reply(packet: &str, status: u16) -> String {
        let headers = ["Via", "From", "To", "Call-ID", "CSeq"]
            .map(|name| {
                format!(
                    "{name}: {}\r\n",
                    extract_single_header(packet, name).unwrap()
                )
            })
            .join("");
        format!("SIP/2.0 {status} Test\r\n{headers}Content-Length: 0\r\n\r\n")
    }

    #[tokio::test]
    async fn lost_bye_and_response_retry_identical_transaction_then_stop() {
        let (engine, peer) = engine(false).await;
        engine.hangup_call(1).unwrap();
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
        let first = receive(&peer).await; // Simulate the first datagram being lost.
        assert!(first.starts_with("BYE "));
        let events = engine.pending_events.read().len();
        engine.hangup_call(1).unwrap();
        assert_eq!(engine.pending_events.read().len(), events);
        let next = engine.calls.read()[&1]
            .termination
            .as_ref()
            .unwrap()
            .next_send;
        engine.service_termination_transactions(next);
        assert_eq!(receive(&peer).await, first);
        // Peer processed BYE but its first response was lost.
        let next = engine.calls.read()[&1]
            .termination
            .as_ref()
            .unwrap()
            .next_send;
        engine.service_termination_transactions(next);
        assert_eq!(receive(&peer).await, first);
        let response = reply(&first, 200);
        engine.handle_termination_response(&response, 200, peer.local_addr().unwrap());
        engine.handle_termination_response(&response, 200, peer.local_addr().unwrap());
        engine.service_termination_transactions(next + NON_INVITE_TIMEOUT);
        assert!(engine.calls.read()[&1].termination.is_none());
        assert!(
            tokio::time::timeout(Duration::from_millis(20), receive(&peer))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn unrelated_response_cannot_complete_bye_and_timeout_releases_transaction() {
        let (engine, peer) = engine(false).await;
        engine.hangup_call(1).unwrap();
        let response = reply(&receive(&peer).await, 200);
        for invalid in [
            response.replace("hold-test", "other-call"),
            response.replace("tag=local", "tag=other"),
            response.replace("tag=remote", "tag=other"),
            response.replace(" BYE", " CANCEL"),
            response.replace("CSeq: 11", "CSeq: 12"),
            response.replace("branch=z9hG4bK", "branch=z9hG4bK-other"),
            response.replace("SIP/2.0/UDP", "SIP/2.0/TCP"),
        ] {
            engine.handle_termination_response(&invalid, 200, peer.local_addr().unwrap());
            assert!(engine.calls.read()[&1].termination.is_some());
        }
        engine.handle_termination_response(&response, 200, "127.0.0.1:1".parse().unwrap());
        assert!(engine.calls.read()[&1].termination.is_some());
        engine.calls.write().get_mut(&1).unwrap().history_recorded = true;
        engine.ensure_call_capacity().unwrap();
        assert!(engine.calls.read().contains_key(&1));
        let deadline = engine.calls.read()[&1]
            .termination
            .as_ref()
            .unwrap()
            .deadline;
        engine.service_termination_transactions(deadline);
        assert!(engine.calls.read()[&1].termination.is_none());
        engine.handle_termination_response(&response, 200, peer.local_addr().unwrap());
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
    }

    pub(in crate::sip) fn invite_response(status: u16) -> String {
        format!("SIP/2.0 {status} Test\r\nVia: SIP/2.0/UDP 127.0.0.1;branch=z9hG4bK-hold\r\nFrom: <sip:local@example.invalid>;tag=local\r\nTo: <sip:peer@example.invalid>;tag=remote\r\nCall-ID: hold-test\r\nContact: <sip:peer@example.invalid>\r\nCSeq: 10 INVITE\r\nContent-Length: 0\r\n\r\n")
    }

    #[tokio::test]
    async fn cancelled_outgoing_report_keeps_the_furthest_correlated_provisional_stage() {
        for (message, status, expected) in [
            (
                invite_response(180).replace("z9hG4bK-hold", "z9hG4bK-other"),
                180,
                CallProgressStage::Setup,
            ),
            (invite_response(100), 100, CallProgressStage::Proceeding),
            (invite_response(183), 183, CallProgressStage::Proceeding),
            (invite_response(180), 180, CallProgressStage::Ringing),
            (
                hold::tests::response(183, 10, "sendrecv"),
                183,
                CallProgressStage::EarlyMedia,
            ),
        ] {
            let (engine, peer) = engine(true).await;
            let source = peer.local_addr().unwrap();
            engine.handle_invite_response(&message, status, source);
            if expected == CallProgressStage::EarlyMedia {
                engine.handle_invite_response(&invite_response(180), 180, source);
            }
            engine
                .hangup_call_from(1, CallActionSource::MainWindow)
                .unwrap();
            engine.handle_invite_response(&hold::tests::response(200, 10, "sendrecv"), 200, source);
            let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
            assert_eq!(evidence.furthest_stage, Some(expected));
            assert_eq!(evidence.answer_source, None);
            assert!(evidence.connected_at.is_none());
            assert_eq!(evidence.end_source, Some(CallActionSource::MainWindow));
        }
    }

    #[tokio::test]
    async fn outgoing_report_distinguishes_local_auth_failure_from_a_peer_refusal() {
        let challenge = invite_response(401).replace(
            "Content-Length: 0",
            "WWW-Authenticate: Digest realm=\"example.invalid\", nonce=\"synthetic\"\r\nContent-Length: 0",
        );
        for (message, status, expected_source) in [
            (challenge, 401, CallActionSource::Application),
            (invite_response(486), 486, CallActionSource::RemotePeer),
        ] {
            let (engine, peer) = engine(true).await;
            engine.handle_invite_response(&message, status, peer.local_addr().unwrap());
            let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
            assert_eq!(evidence.sip_status, Some(status));
            assert_eq!(evidence.end_source, Some(expected_source));
            assert_eq!(evidence.answer_source, None);
        }
    }

    #[tokio::test]
    async fn outgoing_answer_is_attributed_to_the_peer_and_needs_usable_media_to_connect() {
        for (ok, expected, connected) in [
            (invite_response(200), CallProgressStage::Answering, false),
            (
                hold::tests::response(200, 10, "sendrecv"),
                CallProgressStage::Connected,
                true,
            ),
        ] {
            let (engine, peer) = engine(true).await;
            let source = peer.local_addr().unwrap();
            engine.handle_invite_response(&ok, 200, source);
            engine.handle_invite_response(&ok, 200, source);
            engine
                .hangup_call_from(1, CallActionSource::Hotkey)
                .unwrap();
            let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
            assert_eq!(evidence.answer_source, Some(CallActionSource::RemotePeer));
            assert_eq!(evidence.furthest_stage, Some(expected));
            assert_eq!(evidence.connected_at.is_some(), connected);
            assert_eq!(
                evidence.end_source,
                Some(if connected {
                    CallActionSource::Hotkey
                } else {
                    CallActionSource::Application
                })
            );
        }
    }

    #[tokio::test]
    async fn cancel_waits_for_provisional_and_racing_success_gets_ack_and_one_bye() {
        let (engine, peer) = engine(true).await;
        engine.calls.write().get_mut(&1).unwrap().local_cseq = 11; // INFO must not alter CANCEL identity.
        engine.hangup_call(1).unwrap();
        assert!(
            engine.calls.read()[&1]
                .termination
                .as_ref()
                .unwrap()
                .waiting_for_provisional
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(20), receive(&peer))
                .await
                .is_err()
        );
        engine.handle_invite_response(&invite_response(100), 100, peer.local_addr().unwrap());
        let cancel = receive(&peer).await;
        assert!(cancel.starts_with("CANCEL "));
        assert!(cancel.contains("CSeq: 10 CANCEL"));
        assert!(cancel.contains("branch=z9hG4bK-hold"));
        engine.handle_invite_response(&invite_response(200), 200, peer.local_addr().unwrap());
        assert!(receive(&peer).await.starts_with("ACK "));
        let bye = receive(&peer).await;
        assert!(bye.starts_with("BYE "));
        engine.handle_invite_response(&invite_response(200), 200, peer.local_addr().unwrap());
        assert!(receive(&peer).await.starts_with("ACK "));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), receive(&peer))
                .await
                .is_err()
        );
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
        assert!(engine.calls.read()[&1].setup_deadline.is_none());
        engine.handle_termination_response(&reply(&bye, 200), 200, peer.local_addr().unwrap());
        assert!(engine.calls.read()[&1].termination.is_none());
    }

    #[tokio::test]
    async fn cancelled_invite_failure_and_duplicates_receive_transaction_ack() {
        let (engine, peer) = engine(true).await;
        engine
            .calls
            .write()
            .get_mut(&1)
            .unwrap()
            .invite_provisional_received = true;
        engine.hangup_call(1).unwrap();
        let cancel = receive(&peer).await;
        engine.handle_termination_response(&reply(&cancel, 200), 200, peer.local_addr().unwrap());
        for _ in 0..2 {
            engine.handle_invite_response(&invite_response(487), 487, peer.local_addr().unwrap());
            let ack = receive(&peer).await;
            assert!(ack.starts_with("ACK sip:peer@example.invalid "));
            assert!(ack.contains("branch=z9hG4bK-hold"));
            assert!(ack.contains("CSeq: 10 ACK"));
        }
        assert!(engine.calls.read()[&1].termination.is_none());
    }

    #[tokio::test]
    async fn proxy_challenge_ack_and_retry_preserve_frozen_target_and_correct_auth_header() {
        for (status, challenge, authorization) in [
            (401, "WWW-Authenticate", "Authorization"),
            (407, "Proxy-Authenticate", "Proxy-Authorization"),
        ] {
            let (engine, peer) = engine(false).await;
            let mut context = crate::sip::inbound::tests::context(
                "local",
                "example.invalid",
                "127.0.0.1",
                true,
                false,
            );
            context.server_addr = Some(peer.local_addr().unwrap());
            engine
                .registered_accounts
                .write()
                .insert("test".into(), context);
            {
                let mut calls = engine.calls.write();
                let call = calls.get_mut(&1).unwrap();
                call.local_cseq = 15;
                call.remote_uri = "sip:changed@example.invalid".into();
                let identity = &mut call.local_invite.as_mut().unwrap().attempt.identity;
                identity.request_uri = "sip:frozen@example.invalid".into();
                identity.route_headers = "Route: <sip:127.0.0.1;lr>\r\n".into();
            }
            let response = invite_response(status).replace("Content-Length: 0", &format!("{challenge}: Digest realm=\"example.invalid\", nonce=\"synthetic-nonce\", algorithm=MD5\r\nContent-Length: 0"));
            engine.handle_invite_response(&response, status, peer.local_addr().unwrap());
            let ack = receive(&peer).await;
            assert!(ack.starts_with("ACK sip:frozen@example.invalid SIP/2.0"));
            assert!(ack.contains("branch=z9hG4bK-hold"));
            assert!(ack.contains("CSeq: 10 ACK\r\n"));
            assert!(ack.contains("Route: <sip:127.0.0.1;lr>\r\n"));
            let authenticated = receive(&peer).await;
            assert!(authenticated.starts_with("INVITE sip:frozen@example.invalid SIP/2.0"));
            assert!(authenticated.contains("CSeq: 16 INVITE\r\n"));
            assert!(authenticated
                .lines()
                .any(|line| line.starts_with(&format!("{authorization}: Digest "))));
            let other = if status == 407 {
                "Authorization:"
            } else {
                "Proxy-Authorization:"
            };
            assert!(!authenticated.lines().any(|line| line.starts_with(other)));
            assert!(authenticated.contains("Route: <sip:127.0.0.1;lr>\r\n"));
            engine.handle_invite_response(&response, status, peer.local_addr().unwrap());
            assert!(receive(&peer).await == ack);
            assert!(
                tokio::time::timeout(Duration::from_millis(20), receive(&peer))
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn stream_termination_has_timer_f_without_timer_e() {
        let now = Instant::now();
        for token in ["[fd43:5458::1]:5061", "[fd43:5443::1]:5060"] {
            for method in ["CANCEL", "BYE"] {
                let mut tx = NonInviteTransaction::new(
                    method.into(),
                    token.parse().unwrap(),
                    method,
                    1,
                    "branch".into(),
                    now,
                    false,
                );
                assert!(!tx.due(now + NON_INVITE_T1));
                assert!(!tx.due(now + Duration::from_secs(31)));
                assert_eq!(tx.deadline, now + NON_INVITE_TIMEOUT);
            }
        }
    }

    #[test]
    fn timer_e_backs_off_caps_at_t2_and_never_runs_after_f() {
        let now = Instant::now();
        let mut tx = NonInviteTransaction::new(
            "BYE".into(),
            "127.0.0.1:5060".parse().unwrap(),
            "BYE",
            1,
            "branch".into(),
            now,
            false,
        );
        for ms in [
            500, 1500, 3500, 7500, 11500, 15500, 19500, 23500, 27500, 31500,
        ] {
            assert!(!tx.due(now + Duration::from_millis(ms - 1)));
            assert!(tx.due(now + Duration::from_millis(ms)));
        }
        assert!(!tx.due(now + NON_INVITE_TIMEOUT));
    }
}
