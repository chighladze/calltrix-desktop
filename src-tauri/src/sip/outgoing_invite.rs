//! Initial INVITE client transaction on the SIP receive loop.
//! A challenge creates a new transaction but never extends call setup.

use std::io;
use std::time::{Duration, Instant};

#[cfg(test)]
use tokio::net::UdpSocket;

use crate::models::CallEndReason;

use super::call_control::ensure_complete_datagram_send;
use super::types::{LocalInviteOperation, LocalInvitePurpose};

const T1: Duration = Duration::from_millis(500);
const TIMER_B: Duration = T1.saturating_mul(64);

// The packet can include a digest response. Do not derive Debug, serialize
// it or keep it on a disconnected call.
#[derive(Clone)]
pub(super) struct CallingInvite {
    packet: String,
    next_send: Instant,
    interval: Duration,
    deadline: Instant,
}

impl LocalInviteOperation {
    /// The calls lock serializes the nonblocking send and timer installation
    /// with CANCEL, response matching and replacement of a challenged attempt.
    pub(super) fn send_initial(
        &mut self,
        socket: &super::wire::SipSocket,
        mut packet: String,
        now: Instant,
    ) -> io::Result<()> {
        debug_assert_eq!(self.purpose, LocalInvitePurpose::Initial);
        let sent = ensure_complete_datagram_send(
            socket.try_send_to(packet.as_bytes(), self.attempt.identity.destination),
            packet.len(),
        );
        if super::wire::is_stream(self.attempt.identity.destination) {
            zeroize::Zeroize::zeroize(&mut packet);
        }
        sent?;
        self.calling = Some(CallingInvite {
            packet,
            next_send: now + T1,
            interval: T1,
            deadline: now + TIMER_B,
        });
        Ok(())
    }

    /// RFC 3261 §17.1.1.2. Only Calling owns timers A and B. The receive
    /// loop sends at most one datagram per attempt per pass, even after sleep.
    pub(super) fn service_initial_invite(
        &mut self,
        socket: Option<&super::wire::SipSocket>,
        now: Instant,
    ) -> Option<CallEndReason> {
        let tx = self.calling.as_mut()?;
        if now >= tx.deadline {
            return Some(CallEndReason::SignalingTimeout);
        }
        if super::wire::is_stream(self.attempt.identity.destination) || now < tx.next_send {
            return None;
        }
        let Some(socket) = socket else {
            return Some(CallEndReason::TransportFailure);
        };
        let result = socket.try_send_to(tx.packet.as_bytes(), self.attempt.identity.destination);
        match ensure_complete_datagram_send(result, tx.packet.len()) {
            Ok(()) => {
                tx.interval *= 2;
                tx.next_send = now + tx.interval;
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                        | io::ErrorKind::TimedOut
                ) =>
            {
                // No packet sent. Retry on a later sweep without extending B.
                tx.next_send = now + Duration::from_millis(100);
            }
            Err(_) => return Some(CallEndReason::TransportFailure),
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::CallState;
    use crate::sip::parsing::extract_single_header;
    use crate::sip::transaction::termination_tests::{engine, invite_response, receive};
    use crate::sip::{hold, inbound, SipEngine};

    const SETUP: Duration = Duration::from_secs(64);
    const REQUEST: &str = "INVITE sip:peer@example.invalid SIP/2.0\r\n\
        Via: SIP/2.0/UDP 127.0.0.1;branch=z9hG4bK-hold\r\n\
        From: <sip:local@example.invalid>;tag=local\r\n\
        To: <sip:peer@example.invalid>\r\nCall-ID: hold-test\r\n\
        CSeq: 10 INVITE\r\nMax-Forwards: 70\r\nContent-Length: 0\r\n\r\n";

    async fn start() -> (SipEngine, UdpSocket, Instant) {
        let (engine, peer) = engine(true).await;
        let now = Instant::now();
        {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            call.setup_deadline = Some(now + SETUP);
            call.local_invite
                .as_mut()
                .unwrap()
                .send_initial(engine.socket.as_deref().unwrap(), REQUEST.into(), now)
                .unwrap();
        }
        assert!(receive(&peer).await == REQUEST); // Drop the first datagram.
        (engine, peer, now)
    }

    fn calling(engine: &SipEngine) -> bool {
        engine.calls.read()[&1]
            .local_invite
            .as_ref()
            .unwrap()
            .calling
            .is_some()
    }

    fn no_packet(peer: &UdpSocket) {
        assert_eq!(
            peer.try_recv_from(&mut [0; 4096]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[tokio::test]
    async fn mixed_tcp_setup_keeps_timer_b_and_authentication_on_the_original_stream() {
        let (engine, _peer) = engine(true).await;
        let (listener, udp) = crate::sip::wire::tests::tls_peer_with_udp_probe()
            .await
            .unwrap();
        let server = listener.local_addr().unwrap();
        let socket = engine.socket.as_deref().unwrap();
        let flow = socket.connect_tcp(server).await.unwrap();
        let (_connected, _) = listener.accept().await.unwrap();
        let replacement = socket.connect_tcp(server).await.unwrap();
        let (_other, _) = listener.accept().await.unwrap();
        let mut context =
            inbound::tests::context("local", "example.invalid", "127.0.0.1", true, false);
        context.account.transport = crate::models::Transport::UdpTcp;
        context.server_addr = Some(server);
        context.mixed_tcp = Some(flow);
        engine
            .registered_accounts
            .write()
            .insert("test".into(), context);
        let now = Instant::now();
        {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            call.remote_addr = Some(flow);
            let operation = call.local_invite.as_mut().unwrap();
            operation.attempt.identity.destination = flow;
            operation.send_initial(socket, REQUEST.into(), now).unwrap();
            assert!(operation.calling.as_ref().unwrap().packet.is_empty());
            assert_eq!(operation.service_initial_invite(None, now + T1), None);
            assert_eq!(
                operation
                    .clone()
                    .service_initial_invite(None, now + TIMER_B),
                Some(CallEndReason::SignalingTimeout)
            );
        }
        let trying = invite_response(100);
        let tcp = trying.replace("SIP/2.0/UDP", "SIP/2.0/TCP");
        engine.handle_invite_response(&trying, 100, server);
        engine.handle_invite_response(&trying, 100, flow);
        engine.handle_invite_response(&tcp, 100, replacement);
        assert!(calling(&engine));
        engine.handle_invite_response(&tcp, 100, flow);
        assert!(!calling(&engine));
        let unauthorized = invite_response(401).replace("Content-Length: 0",
            "WWW-Authenticate: Digest realm=\"example.invalid\", nonce=\"synthetic\"\r\nContent-Length: 0");
        let challenge = unauthorized.replace("SIP/2.0/UDP", "SIP/2.0/TCP");
        engine.handle_invite_response(&unauthorized, 401, server);
        engine.handle_invite_response(&challenge, 401, replacement);
        assert_eq!(engine.calls.read()[&1].local_cseq, 10);
        engine.handle_invite_response(&challenge, 401, flow);
        let calls = engine.calls.read();
        let retry = calls[&1].local_invite.as_ref().unwrap();
        assert_eq!(retry.attempt.identity.cseq, 11);
        assert_eq!(retry.attempt.identity.destination, flow);
        assert!(retry.calling.as_ref().unwrap().packet.is_empty());
        no_packet(&udp);
        socket.shutdown();
    }

    #[tokio::test]
    async fn timer_a_replays_exact_request_until_timer_b_then_late_success_gets_ack_and_bye() {
        let (engine, peer, start) = start().await;
        for millis in [500, 1500, 3500, 7500, 15500, 31500] {
            let due = start + Duration::from_millis(millis);
            engine.service_call_setups(due - Duration::from_millis(1));
            no_packet(&peer);
            engine.service_call_setups(due);
            assert!(receive(&peer).await == REQUEST);
        }
        assert!(engine.get_completed_call_history(1).is_none());
        engine.service_call_setups(start + TIMER_B);
        engine.service_call_setups(start + SETUP);
        no_packet(&peer);
        assert!(!calling(&engine));
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.end_reason, CallEndReason::SignalingTimeout);
        assert_eq!(evidence.sip_status, None);
        assert_eq!(engine.poll_events().len(), 1);
        let success = hold::tests::response(200, 10, "sendrecv");
        for first in [true, false] {
            engine.handle_invite_response(&success, 200, peer.local_addr().unwrap());
            assert!(receive(&peer).await.starts_with("ACK "));
            if first {
                assert!(receive(&peer).await.starts_with("BYE "));
            }
        }
        no_packet(&peer);
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
        assert!(engine.poll_events().is_empty());
    }

    #[tokio::test]
    async fn only_a_valid_matching_response_can_stop_calling() {
        let (engine, peer, now) = start().await;
        let source = peer.local_addr().unwrap();
        let trying = invite_response(100);
        for bad in [
            trying.replace("10 INVITE", "11 INVITE"),
            trying.replace("z9hG4bK-hold", "z9hG4bK-stale"),
            trying.replace("hold-test", "other-call"),
            trying.replace("tag=local", "tag=other"),
            trying.replace("Content-Length: 0", "Content-Length: 42"),
            trying.replace("Call-ID:", "i: other\r\nCall-ID:"),
            trying.replace("SIP/2.0/UDP", "SIP/2.0/TCP"),
        ] {
            engine.handle_invite_response(&bad, 100, source);
        }
        engine.handle_invite_response(&trying, 100, "192.0.2.1:5060".parse().unwrap());
        let ok = hold::tests::response(200, 10, "sendrecv");
        for invalid in [
            ok.replace(";tag=remote", ""),
            ok.replace("tag=remote", "tag=remote;tag=another"),
            ok.replace("Contact:", "Other:"),
            ok.replace("Contact:", "m: <sip:other@example.invalid>\r\nContact:"),
        ] {
            engine.handle_invite_response(&invalid, 200, source);
            assert!(calling(&engine));
        }
        engine.handle_invite_response(&invite_response(700), 700, source);
        engine.service_call_setups(now + T1);
        assert!(receive(&peer).await == REQUEST);
        engine.handle_invite_response(&invite_response(486), 486, source);
        assert!(receive(&peer).await.starts_with("ACK "));
        assert!(!calling(&engine));
        engine.service_call_setups(now + Duration::from_secs(2));
        no_packet(&peer);
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.end_reason, CallEndReason::SipFailure);
        assert_eq!(evidence.sip_status, Some(486));
    }

    #[tokio::test]
    async fn provisional_response_stops_both_timers_but_preserves_setup_timeout_and_cancel() {
        for status in [100, 180, 183] {
            let (engine, peer, now) = start().await;
            engine.handle_invite_response(
                &invite_response(status),
                status,
                peer.local_addr().unwrap(),
            );
            assert!(!calling(&engine));
            engine.service_call_setups(now + T1);
            engine.service_call_setups(now + TIMER_B);
            assert!(engine.get_completed_call_history(1).is_none());
            engine.service_call_setups(now + SETUP);
            let cancel = receive(&peer).await;
            assert!(cancel.starts_with("CANCEL "));
            assert!(cancel.contains("CSeq: 10 CANCEL"));
            let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
            assert_eq!(evidence.end_reason, CallEndReason::SetupTimeout);
        }
    }

    #[tokio::test]
    async fn local_hangup_stops_retries_even_while_cancel_waits_for_provisional() {
        let (engine, peer, now) = start().await;
        engine.hangup_call(1).unwrap();
        engine.service_call_setups(now + T1);
        assert!(!calling(&engine));
        engine.handle_invite_response(&invite_response(100), 100, peer.local_addr().unwrap());
        assert!(receive(&peer).await.starts_with("CANCEL "));
        engine.service_call_setups(now + TIMER_B);
        no_packet(&peer);
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.end_reason, CallEndReason::LocalHangup);
    }

    #[tokio::test]
    async fn unsupported_answer_mime_finishes_signaling_without_opening_audio() {
        let (engine, peer, _) = start().await;
        let response = hold::tests::response(200, 10, "sendrecv")
            .replace("application/sdp", "text/plain")
            .replace("Contact: <", "Contact: \"Doe, Jane\" <");
        engine.handle_invite_response(&response, 200, peer.local_addr().unwrap());
        assert!(receive(&peer).await.starts_with("ACK "));
        assert!(receive(&peer).await.starts_with("BYE "));
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.end_reason, CallEndReason::MediaFailure);
        assert!(evidence.connected_at.is_none());
    }

    #[tokio::test]
    async fn replaced_registration_cannot_sign_the_previous_invite() {
        let (engine, peer, now) = start().await;
        let source = peer.local_addr().unwrap();
        let mut context =
            inbound::tests::context("local", "example.invalid", "127.0.0.1", true, false);
        context.server_addr = Some(source);
        context.call_id_header = "another-registration".into();
        engine
            .registered_accounts
            .write()
            .insert("test".into(), context);
        let response = invite_response(401).replace("Content-Length: 0",
            "WWW-Authenticate: Digest realm=\"example.invalid\", nonce=\"synthetic\"\r\nContent-Length: 0");
        engine.handle_invite_response(&response, 401, source);
        assert!(receive(&peer).await.starts_with("ACK "));
        engine.service_call_setups(now + T1);
        no_packet(&peer);
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
    }

    #[tokio::test]
    async fn authentication_replaces_attempt_and_retransmits_only_the_new_request() {
        for (status, challenge) in [(401, "WWW-Authenticate"), (407, "Proxy-Authenticate")] {
            let (engine, peer, now) = start().await;
            let source = peer.local_addr().unwrap();
            let mut context =
                inbound::tests::context("local", "example.invalid", "127.0.0.1", true, false);
            context.server_addr = Some(source);
            engine
                .registered_accounts
                .write()
                .insert("test".into(), context);
            engine.handle_invite_response(&hold::tests::response(183, 10, "sendrecv"), 183, source);
            assert!(engine.calls.read()[&1].negotiated_remote_rtp_addr.is_some());
            let response = invite_response(status).replace("Content-Length: 0",
                &format!("{challenge}: Digest realm=\"example.invalid\", nonce=\"synthetic\", algorithm=MD5\r\nContent-Length: 0"));
            engine.handle_invite_response(&response, status, source);
            let first_ack = receive(&peer).await;
            assert!(first_ack.starts_with("ACK "));
            let retry = receive(&peer).await;
            assert!(engine.calls.read()[&1].negotiated_remote_rtp_addr.is_none());
            assert!(retry.starts_with("INVITE "));
            assert!(retry.contains("CSeq: 11 INVITE"));
            let due = {
                let calls = engine.calls.read();
                let call = &calls[&1];
                assert_eq!(call.setup_deadline, Some(now + SETUP));
                let tx = call
                    .local_invite
                    .as_ref()
                    .unwrap()
                    .calling
                    .as_ref()
                    .unwrap();
                assert_eq!(tx.deadline, tx.next_send + (TIMER_B - T1));
                tx.next_send
            };
            engine.handle_invite_response(&response, status, source);
            assert!(receive(&peer).await == first_ack);
            engine.handle_invite_response(&invite_response(180), 180, source);
            engine.service_call_setups(due);
            assert!(receive(&peer).await == retry);
            let trying = invite_response(100).replace("10 INVITE", "11 INVITE");
            let confirmed = trying.replace(
                extract_single_header(&trying, "Via").unwrap(),
                extract_single_header(&retry, "Via").unwrap(),
            );
            engine.handle_invite_response(&confirmed, 100, source);
            assert!(!calling(&engine));
            engine.service_call_setups(due + T1 * 2);
            no_packet(&peer);
        }
    }

    #[tokio::test]
    async fn transport_failure_on_retry_is_not_a_sip_rejection_or_timeout() {
        let (mut engine, peer, now) = start().await;
        engine.socket = None;
        engine.service_call_setups(now + T1);
        assert!(!calling(&engine));
        no_packet(&peer);
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.end_reason, CallEndReason::TransportFailure);
        assert_eq!(evidence.sip_status, None);
    }
}
