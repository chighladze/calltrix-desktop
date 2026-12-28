//! INVITE final response retransmission (RFC 3261 sections 13.3.1.4, 15 and 17.2.1).
//! One pending response per dialog, serviced by the existing SIP receive loop.
//! The packet remains in the dialog cache, never in diagnostics or call history.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use super::SipEngine;
use crate::models::{CallEndReason, CallState};

const T1: Duration = Duration::from_millis(500);
const T2: Duration = Duration::from_secs(4);
pub(super) const ACK_WINDOW: Duration = T1.saturating_mul(64);

pub(super) struct PendingAnswer {
    pub(super) cseq: u32,
    pub(super) destination: SocketAddr,
    pub(super) bye_requested: bool,
    pub(super) rejected: bool,
    deadline: Instant,
    next_send: Instant,
    interval: Duration,
}

impl PendingAnswer {
    pub(super) fn new(now: Instant, cseq: u32, destination: SocketAddr) -> Self {
        Self {
            cseq,
            destination,
            bye_requested: false,
            rejected: false,
            deadline: now + ACK_WINDOW,
            next_send: now + T1,
            interval: T1,
        }
    }

    fn retry_due(&mut self, now: Instant) -> bool {
        // The 2xx ACK is end-to-end, even across a reliable first hop.
        // Only non-2xx Timer G retransmissions are UDP-specific.
        if (self.rejected && super::wire::is_stream(self.destination))
            || now < self.next_send
            || now >= self.deadline
        {
            return false;
        }
        self.interval = (self.interval * 2).min(T2);
        // Never send a burst to catch up after sleep or a slow receive loop.
        self.next_send = now + self.interval;
        true
    }
}

impl super::types::SipCall {
    // A non-2xx final response finishes the call immediately. Timers G/H
    // still apply until a transaction ACK arrives, with no dialog BYE.
    pub(super) fn cache_initial_rejection(
        &mut self,
        response: String,
        dest: SocketAddr,
        now: Instant,
    ) {
        let cseq = self.incoming_invite_cseq;
        self.last_incoming_invite_response =
            Some(super::types::CachedInviteResponse { cseq, response });
        self.pending_answer = Some(PendingAnswer {
            rejected: true,
            ..PendingAnswer::new(now, cseq, dest)
        });
    }
}

impl SipEngine {
    pub(super) fn service_pending_answers(&self, now: Instant) {
        let mut ended = Vec::new();
        {
            let mut calls = self.calls.write();
            for call in calls.values_mut() {
                let Some(answer) = call.pending_answer.as_mut() else {
                    continue;
                };
                if now < answer.deadline {
                    if answer.retry_due(now) {
                        // A nonblocking send under the dialog lock
                        // cannot race an ACK, BYE or replacement of the cache.
                        if let (Some(socket), Some(packet)) = (
                            &self.socket,
                            call.last_incoming_invite_response
                                .as_ref()
                                .filter(|packet| packet.cseq == answer.cseq),
                        ) {
                            if !matches!(socket.try_send_to(packet.response.as_bytes(), answer.destination),
                                Ok(n) if n == packet.response.len())
                            {
                                tracing::warn!("[SIP] Answer retransmission unconfirmed");
                            }
                        }
                    }
                    continue;
                }

                let destination = answer.destination;
                let rejected = answer.rejected;
                call.pending_answer = None;
                call.last_incoming_invite_response = None;
                if rejected {
                    continue;
                }
                self.send_bye_for_confirmed_dialog(call, destination);
                // A local hangup stops media immediately. Only its BYE was
                // deferred. Never replace its terminal event or history.
                if call.state != CallState::Disconnected {
                    let media =
                        call.detach_ended_media_at(CallEndReason::SignalingTimeout, None, now);
                    ended.push((call.call_id, media));
                }
            }
        }
        for (id, media) in ended {
            self.emit_call_state(id, "disconnected");
            media.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AnswerAckStatus, CallActionSource, CallDirection};
    use crate::sip::dialog::tests::{offline_dialog, request};
    use crate::sip::types::CachedInviteResponse;
    use tokio::net::UdpSocket;

    const OK: &str =
        "SIP/2.0 200 OK\r\nCall-ID: dialog-call-id\r\nCSeq: 42 INVITE\r\nContent-Length: 0\r\n\r\n";

    fn arm(engine: &SipEngine, start: Instant, dest: SocketAddr, cseq: u32) {
        let mut calls = engine.calls.write();
        let call = calls.get_mut(&1).unwrap();
        call.remote_invite_cseq = cseq;
        if cseq == call.incoming_invite_cseq {
            call.report.initial_answer_sent(start);
        }
        call.last_incoming_invite_response = Some(CachedInviteResponse {
            cseq,
            response: OK.replace("42 INVITE", &format!("{cseq} INVITE")),
        });
        call.pending_answer = Some(PendingAnswer::new(start, cseq, dest));
    }

    async fn receive(peer: &UdpSocket) -> String {
        let mut bytes = [0u8; 2048];
        let (len, _) = tokio::time::timeout(Duration::from_secs(2), peer.recv_from(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        String::from_utf8(bytes[..len].to_vec()).unwrap()
    }

    #[tokio::test]
    async fn declined_call_replays_until_transaction_ack_or_timeout_without_bye() {
        for acknowledged in [true, false] {
            let (engine, peer) = offline_dialog(CallState::Ringing).await;
            let dest = peer.local_addr().unwrap();
            engine.hangup_call(1).unwrap();
            let response = receive(&peer).await;
            assert!(response.starts_with("SIP/2.0 486"));
            let ack = request("ACK", "", "");
            engine.observe_invite_ack(&ack.replace("dialog-1", "another"), dest);
            let now = Instant::now();
            engine.service_pending_answers(now + T1);
            assert_eq!(receive(&peer).await, response);
            if acknowledged {
                engine.observe_invite_ack(&ack, dest);
                assert!(engine.calls.read()[&1].pending_answer.is_none());
            }
            engine.service_pending_answers(now + ACK_WINDOW);
            assert!(engine.calls.read()[&1].pending_answer.is_none());
            assert!(peer.try_recv_from(&mut [0; 2048]).is_err());
            assert!(!engine.calls.read()[&1].confirmed_dialog_termination_sent);
        }
    }

    #[test]
    fn reliable_first_hop_suppresses_only_non_success_retransmissions() {
        let now = Instant::now();
        for flow in ["[fd43:5443::1]:5060", "[fd43:5458::1]:5061"] {
            let mut answer = PendingAnswer::new(now, 42, flow.parse().unwrap());
            answer.rejected = true;
            assert!(!answer.retry_due(now + T1));
            answer.rejected = false;
            assert!(answer.retry_due(now + T1));
        }
    }

    #[tokio::test]
    async fn tcp_answer_waits_for_ack_on_the_same_stream_before_opening_media() {
        let (engine, _peer) = offline_dialog(CallState::Connected).await;
        let flow = "[fd43:5443::1]:5060".parse().unwrap();
        arm(&engine, Instant::now(), flow, 42);
        {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            call.remote_addr = Some(flow);
            let permissions =
                crate::sip::sdp::local_media_permissions_for_remote_direction("sendrecv").unwrap();
            call.tls_answer_media = Some(crate::sip::types::TlsAnswerMedia::Initial(permissions));
        }
        let udp = request("ACK", "", "");
        let tcp = udp.replace("SIP/2.0/UDP", "SIP/2.0/TCP");
        engine.observe_invite_ack(&udp, flow);
        engine.observe_invite_ack(&tcp, "[fd43:5443::1]:5061".parse().unwrap());
        engine.observe_invite_ack(&tcp, "[fd43:5443::1:0:1]:5060".parse().unwrap());
        assert!(engine.calls.read()[&1].pending_answer.is_some());
        engine.observe_invite_ack(&tcp, flow);
        let calls = engine.calls.read();
        assert!(calls[&1].pending_answer.is_none());
        assert!(calls[&1].tls_answer_media.is_none());
    }

    #[test]
    fn timer_doubles_caps_and_does_not_catch_up_after_sleep() {
        let start = Instant::now();
        let mut pending = PendingAnswer::new(start, 42, "192.0.2.1:5060".parse().unwrap());
        for ms in [500, 1500, 3500, 7500, 11500] {
            let due = start + Duration::from_millis(ms);
            assert!(!pending.retry_due(due - Duration::from_millis(1)));
            assert!(pending.retry_due(due));
            assert!(!pending.retry_due(due));
        }
        assert!(pending.retry_due(start + Duration::from_secs(28)));
        assert!(!pending.retry_due(start + ACK_WINDOW));
    }

    #[tokio::test]
    async fn dropped_answer_repeats_exact_packet_until_matching_ack() {
        let (engine, peer) = offline_dialog(CallState::OnHold).await;
        let dest = peer.local_addr().unwrap();
        let now = Instant::now();
        arm(&engine, now, dest, 42);
        let ack = request("ACK", "", "");
        engine.observe_invite_ack(&ack, "192.0.2.2:5060".parse().unwrap());
        for invalid in [
            ack.replace("42 ACK", "43 ACK"),
            ack.replace("local-tag", "other"),
            ack.replace("dialog-call-id", "other"),
            ack.replace("remote-tag", "other"),
            ack.replace("Content-Length: 0", "Content-Length: 1"),
        ] {
            engine.observe_invite_ack(&invalid, dest);
        }
        engine.service_pending_answers(now + T1);
        assert_eq!(receive(&peer).await, OK);
        engine.service_pending_answers(now + T1 * 3);
        assert_eq!(receive(&peer).await, OK);
        engine.observe_invite_ack(&ack, dest);
        engine.observe_invite_ack(&ack, dest);
        engine.service_pending_answers(now + ACK_WINDOW);
        let calls = engine.calls.read();
        assert!(calls[&1].pending_answer.is_none());
        assert_eq!(calls[&1].state, CallState::OnHold);
        assert!(calls[&1].termination.is_none());
        assert!(engine.pending_events.read().is_empty());
    }

    #[tokio::test]
    async fn lost_ack_stops_call_and_starts_one_bye_without_rewriting_history() {
        let (engine, peer) = offline_dialog(CallState::Connected).await;
        let now = Instant::now();
        let dest = peer.local_addr().unwrap();
        arm(&engine, now, dest, 42);
        engine.service_pending_answers(now + ACK_WINDOW);
        assert!(receive(&peer).await.starts_with("BYE "));
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.answer_ack, AnswerAckStatus::TimedOut);
        assert_eq!(evidence.end_reason, CallEndReason::SignalingTimeout);
        assert_eq!(evidence.end_source, Some(CallActionSource::Application));
        let cseq = engine.calls.read()[&1].local_cseq;
        engine.observe_invite_ack(&request("ACK", "", ""), dest);
        engine.service_pending_answers(now + ACK_WINDOW * 2);
        assert_eq!(engine.calls.read()[&1].local_cseq, cseq);
        assert_eq!(engine.get_completed_call_history(1).unwrap().1, evidence);
        assert_eq!(engine.event_rx().lock().await.len(), 1);
    }

    #[tokio::test]
    async fn local_hangup_before_ack_stops_media_and_defers_bye_until_ack_or_timeout() {
        for ack in [false, true] {
            let (engine, peer) = offline_dialog(CallState::Connected).await;
            let dest = peer.local_addr().unwrap();
            let now = Instant::now();
            arm(&engine, now, dest, 42);
            engine.hangup_call(1).unwrap();
            assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
            assert!(engine.calls.read()[&1].termination.is_none());
            engine.service_pending_answers(now + T1);
            assert_eq!(receive(&peer).await, OK);
            if ack {
                engine.observe_invite_ack(&request("ACK", "", ""), dest);
                assert!(engine.calls.read()[&1].termination.is_some());
            }
            engine.service_pending_answers(now + ACK_WINDOW);
            assert!(receive(&peer).await.starts_with("BYE "));
            let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
            assert_eq!(evidence.end_reason, CallEndReason::LocalHangup);
            assert_eq!(engine.event_rx().lock().await.len(), 1);
        }
    }

    #[tokio::test]
    async fn remote_bye_cancels_retries_also_when_local_hangup_is_pending() {
        for local in [false, true] {
            let (engine, peer) = offline_dialog(CallState::Connected).await;
            let dest = peer.local_addr().unwrap();
            let now = Instant::now();
            arm(&engine, now, dest, 42);
            if local {
                engine.hangup_call(1).unwrap();
            }
            let bye = request("BYE", "", "").replace("42 BYE", "43 BYE");
            engine.handle_incoming_bye(&bye, dest);
            assert!(receive(&peer).await.starts_with("SIP/2.0 200"));
            engine.service_pending_answers(now + ACK_WINDOW);
            {
                let calls = engine.calls.read();
                assert!(calls[&1].pending_answer.is_none());
                assert!(calls[&1].termination.is_none());
                assert_eq!(calls[&1].state, CallState::Disconnected);
            }
            assert_eq!(engine.event_rx().lock().await.len(), 1);
        }
    }

    #[tokio::test]
    async fn reinvite_ack_does_not_change_initial_answer_evidence() {
        let (engine, peer) = offline_dialog(CallState::Connected).await;
        let dest = peer.local_addr().unwrap();
        engine.calls.write().get_mut(&1).unwrap().direction = CallDirection::Outgoing;
        let now = Instant::now();
        arm(&engine, now, dest, 45);
        let ack = request("ACK", "", "");
        engine.observe_invite_ack(&ack, dest);
        engine.service_pending_answers(now + T1);
        assert!(receive(&peer).await.contains("45 INVITE"));
        engine.observe_invite_ack(&ack.replace("42 ACK", "45 ACK"), dest);
        assert!(engine.calls.read()[&1].pending_answer.is_none());
        engine.hangup_call(1).unwrap();
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.answer_ack, AnswerAckStatus::NotExpected);
    }
}
