use std::net::SocketAddr;
use std::time::{Duration, Instant};

use tokio::sync::oneshot;
use tracing::warn;

use crate::models::{CallEndReason, CallState};

use super::types::SipCall;
use super::SipEngine;

pub(super) const HOLD_TIMEOUT: Duration = Duration::from_secs(32);
const INVITE_T1: Duration = Duration::from_millis(500);

pub(super) fn begin_local_hold(call: &mut SipCall, target: bool) {
    if let Some(rtp) = &call.rtp_session {
        rtp.set_held(target);
    }
    // Hardware gating is immediate; the public state still describes the last
    // confirmed offer/answer until the matching final response commits it.
    call.pending_local_hold = Some(target);
}

pub(super) struct HoldTransaction {
    pub(super) target: bool,
    packet: String,
    destination: SocketAddr,
    deadline: Instant,
    next_send: Instant,
    interval: Duration,
    pub(super) provisional_received: bool,
    completion: oneshot::Sender<Result<(), String>>,
}

impl HoldTransaction {
    fn retransmission_packet(mut packet: String, destination: SocketAddr) -> String {
        if super::wire::is_stream(destination) {
            // Reliable transports never use Timer A. Release SDES and
            // Authorization bytes immediately after the first send.
            zeroize::Zeroize::zeroize(&mut packet);
        }
        packet
    }

    pub(super) fn new(
        target: bool,
        packet: String,
        destination: SocketAddr,
        completion: oneshot::Sender<Result<(), String>>,
        now: Instant,
    ) -> Self {
        Self {
            target,
            packet: Self::retransmission_packet(packet, destination),
            destination,
            deadline: now + HOLD_TIMEOUT,
            next_send: now + INVITE_T1,
            interval: INVITE_T1,
            provisional_received: false,
            completion,
        }
    }

    pub(super) fn restart(&mut self, packet: String, destination: SocketAddr, now: Instant) {
        self.packet = Self::retransmission_packet(packet, destination);
        self.destination = destination;
        self.next_send = now + INVITE_T1;
        self.interval = INVITE_T1;
        self.provisional_received = false;
        // Authentication must not extend the operation's overall deadline.
    }

    fn send_failed(&mut self, result: std::io::Result<usize>, now: Instant) -> bool {
        match result {
            Ok(sent) => sent != self.packet.len(),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::TimedOut
                ) =>
            {
                self.next_send = now + Duration::from_millis(100);
                false
            }
            Err(_) => true,
        }
    }

    fn retransmission_due(&mut self, now: Instant) -> bool {
        if super::wire::is_stream(self.destination)
            || now >= self.deadline
            || self.provisional_received
            || now < self.next_send
        {
            return false;
        }
        self.interval = self.interval.saturating_mul(2).min(HOLD_TIMEOUT);
        self.next_send = now + self.interval;
        true
    }
}

impl SipEngine {
    /// IPC completes on the SIP result, after transport acceptance.
    pub async fn hold_call(&self, call_id: u32, hold: bool) -> Result<(), String> {
        let Some(result) = self.start_hold_call(call_id, hold)? else {
            return Ok(());
        };
        match tokio::time::timeout(HOLD_TIMEOUT + Duration::from_secs(1), result).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("Call ended before hold/resume completed".to_string()),
            Err(_) => {
                // Fallback if the receive loop stopped servicing deadlines.
                self.service_hold_transactions(Instant::now());
                Err("Hold/resume timed out; the call was ended".to_string())
            }
        }
    }

    pub(super) fn finish_hold_response(&self, call_id: u32, status: u16) {
        let mut calls = self.calls.write();
        let Some(call) = calls.get_mut(&call_id) else {
            return;
        };
        if call
            .local_invite
            .as_ref()
            .is_some_and(super::types::LocalInviteOperation::is_pending_reinvite)
        {
            return; // Provisional response or a new authenticated attempt.
        }
        let Some(transaction) = call.hold_transaction.take() else {
            return;
        };
        let terminal = matches!(status, 408 | 481);
        let result = if terminal {
            self.terminate_failed_hold(call, CallEndReason::SipFailure, Some(status));
            Err("Hold/resume failed; the call was ended by the SIP server".to_string())
        } else if (200..300).contains(&status)
            && call.state != CallState::Disconnected
            && call.local_hold == transaction.target
        {
            Ok(())
        } else {
            Err("Hold/resume was not accepted. Please try again.".to_string())
        };
        drop(calls);
        if terminal {
            self.emit_call_state(call_id, "disconnected");
        }
        let _ = transaction.completion.send(result);
    }

    fn terminate_failed_hold(
        &self,
        call: &mut SipCall,
        reason: CallEndReason,
        sip_status: Option<u16>,
    ) {
        // RFC 3261 14.1: timeout/408/481 ends the dialog; media cannot safely
        // be resumed on an unconfirmed assumption about the peer's state.
        if let Some(destination) = call.remote_addr {
            self.send_bye_for_confirmed_dialog(call, destination);
        }
        if let Some(operation) = call.local_invite.as_mut() {
            operation.attempt.final_response_status.get_or_insert(408);
        }
        call.pending_local_hold = None;
        call.disconnect(reason, sip_status);
    }

    pub(super) fn service_hold_transactions(&self, now: Instant) {
        let mut completed = Vec::new();
        {
            let mut calls = self.calls.write();
            for call in calls.values_mut() {
                let Some(transaction) = call.hold_transaction.as_mut() else {
                    continue;
                };
                let already_ended = call.state == CallState::Disconnected;
                let timed_out = now >= transaction.deadline;
                let send_failed = !already_ended
                    && !timed_out
                    && transaction.retransmission_due(now)
                    && self.socket.as_ref().map_or(true, |socket| {
                        let result = socket
                            .try_send_to(transaction.packet.as_bytes(), transaction.destination);
                        transaction.send_failed(result, now)
                    });
                if !already_ended && !timed_out && !send_failed {
                    continue;
                }
                let Some(transaction) = call.hold_transaction.take() else {
                    continue;
                };
                if let Some(operation) = call.local_invite.as_mut() {
                    operation.attempt.final_response_status.get_or_insert(408);
                }
                call.pending_local_hold = None;
                if !already_ended {
                    let reason = if timed_out {
                        CallEndReason::SignalingTimeout
                    } else {
                        CallEndReason::TransportFailure
                    };
                    self.terminate_failed_hold(call, reason, None);
                    warn!(
                        call_id = call.call_id,
                        "[SIP] Hold/resume transaction expired or transport failed"
                    );
                }
                let message = if already_ended {
                    "Call ended before hold/resume completed"
                } else if timed_out {
                    "Hold/resume timed out; the call was ended"
                } else {
                    "Hold/resume transport failed; the call was ended"
                };
                completed.push((
                    call.call_id,
                    !already_ended,
                    transaction.completion,
                    message,
                ));
            }
        }
        for (call_id, emit, completion, message) in completed {
            if emit {
                self.emit_call_state(call_id, "disconnected");
            }
            let _ = completion.send(Err(message.to_string()));
        }
    }
}

#[cfg(test)]
pub(in crate::sip) mod tests {
    use super::*;
    use crate::models::CallDirection;
    use crate::rtp::codec::CodecType;

    fn transaction(now: Instant) -> (HoldTransaction, oneshot::Receiver<Result<(), String>>) {
        let (tx, rx) = oneshot::channel();
        (
            HoldTransaction::new(
                true,
                "synthetic INVITE".into(),
                "192.0.2.2:5060".parse().unwrap(),
                tx,
                now,
            ),
            rx,
        )
    }

    pub(in crate::sip) fn pending_call(
        now: Instant,
    ) -> (SipCall, oneshot::Receiver<Result<(), String>>) {
        let (transaction, result) = transaction(now);
        (
            SipCall {
                call_id: 1,
                report: crate::sip::call_report::CallReportTrace::new(now),
                direction: CallDirection::Outgoing,
                remote_uri: "sip:peer@example.invalid".into(),
                remote_name: String::new(),
                remote_number: String::new(),
                remote_tag: "remote".into(),
                local_tag: "local".into(),
                call_id_header: "hold-test".into(),
                local_cseq: 10,
                incoming_invite_cseq: 0,
                remote_invite_cseq: 0,
                last_remote_bye_cseq: None,
                last_incoming_invite_response: None,
                last_rejected_invite_response: None,
                answer_cancel: None,
                completed_acks: Default::default(),
                pending_answer: None,
                tls_answer_media: None,
                local_hold: false,
                remote_hold: false,
                remote_media_direction: "sendrecv",
                pending_local_hold: Some(true),
                local_invite: Some(super::super::types::LocalInviteOperation::new(
                    super::super::types::LocalInvitePurpose::Reinvite,
                    vec![CodecType::PCMU],
                    10,
                    "z9hG4bK-hold".into(),
                    "sip:peer@example.invalid".into(),
                    "192.0.2.2:5060".parse().unwrap(),
                )),
                hold_transaction: Some(transaction),
                confirmed_dialog_termination_sent: false,
                termination: None,
                invite_provisional_received: false,
                terminal_retention_until: None,
                sdp_session_id: 1,
                sdp_session_ver: 2,
                state: CallState::Connected,
                setup_deadline: None,
                setup_timeout_response: None,
                rtp_session: None,
                video_rtp_session: None,
                recording: None,
                started_at: None,
                connected_at: Some("2026-01-01T00:00:00Z".into()),
                history_recorded: false,
                history_id: uuid::Uuid::new_v4().to_string(),
                account_id: "test".into(),
                registration_id: "registration-call-id".into(),
                local_user: "local".into(),
                local_domain: "example.invalid".into(),
                remote_contact: None,
                route_set: vec![],
                pending_refer: None,
                refer_subscriptions_started: 0,
                last_remote_refer_notify_cseq: None,
                incoming_invite_branch: None,
                incoming_via: None,
                incoming_from: None,
                incoming_to: None,
                incoming_sdp: None,
                audio_security: Default::default(),
                media_error: None,
                remote_addr: Some("192.0.2.2:5060".parse().unwrap()),
                negotiated_remote_rtp_addr: Some("192.0.2.2:4000".parse().unwrap()),
                negotiated_codec: CodecType::PCMU,
                local_video_enabled: false,
                remote_offered_video: false,
                video_negotiated: false,
                negotiated_video_codec: None,
            },
            result,
        )
    }

    pub(in crate::sip) fn response(status: u16, cseq: u32, direction: &str) -> String {
        let body = format!("v=0\r\no=- 1 2 IN IP4 192.0.2.2\r\ns=-\r\nc=IN IP4 192.0.2.2\r\nt=0 0\r\nm=audio 4000 RTP/AVP 0\r\na=rtpmap:0 PCMU/8000\r\na=ptime:20\r\na={direction}\r\n");
        format!("SIP/2.0 {status} Test\r\nVia: SIP/2.0/UDP 192.0.2.1:5060;branch=z9hG4bK-hold\r\nFrom: <sip:local@example.invalid>;tag=local\r\nTo: <sip:peer@example.invalid>;tag=remote\r\nCall-ID: hold-test\r\nContact: <sip:peer@example.invalid>\r\nCSeq: {cseq} INVITE\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{body}", body.len())
    }

    #[test]
    fn stream_hold_keeps_the_deadline_without_replaying_or_storing_the_offer() {
        let now = Instant::now();
        for peer in ["[fd43:5458::1]:5061", "[fd43:5443::1]:5060"] {
            let flow = peer.parse().unwrap();
            let (tx, _rx) = oneshot::channel();
            let mut hold = HoldTransaction::new(true, "synthetic offer".into(), flow, tx, now);
            assert!(hold.packet.is_empty());
            assert!(!hold.retransmission_due(now + INVITE_T1));
            hold.restart("synthetic retry".into(), flow, now + INVITE_T1);
            assert!(hold.packet.is_empty());
            assert!(!hold.retransmission_due(now + Duration::from_secs(3)));
            assert_eq!(hold.deadline, now + HOLD_TIMEOUT);
        }
    }

    #[test]
    fn retransmits_with_backoff_and_stops_after_provisional_response() {
        let now = Instant::now();
        let (mut transaction, _result) = transaction(now);
        assert!(!transaction.retransmission_due(now + Duration::from_millis(499)));
        assert!(transaction.retransmission_due(now + INVITE_T1));
        assert!(!transaction.retransmission_due(now + Duration::from_secs(1)));
        assert!(transaction.retransmission_due(now + Duration::from_millis(1500)));
        transaction.provisional_received = true;
        assert!(!transaction.retransmission_due(now + Duration::from_secs(8)));
        transaction.restart(
            "authenticated INVITE".into(),
            transaction.destination,
            now + Duration::from_secs(10),
        );
        assert_eq!(transaction.deadline, now + HOLD_TIMEOUT);
        assert_eq!(transaction.packet, "authenticated INVITE");
        assert!(transaction.retransmission_due(now + Duration::from_millis(10500)));
        assert!(!transaction.retransmission_due(now + HOLD_TIMEOUT));
    }

    #[test]
    fn transient_udp_backpressure_retries_without_aborting_the_call() {
        let now = Instant::now();
        let (mut transaction, _result) = transaction(now);
        for kind in [
            std::io::ErrorKind::WouldBlock,
            std::io::ErrorKind::Interrupted,
            std::io::ErrorKind::TimedOut,
        ] {
            assert!(!transaction.send_failed(Err(std::io::Error::from(kind)), now));
            assert!(!transaction.retransmission_due(now + Duration::from_millis(99)));
            assert!(transaction.retransmission_due(now + Duration::from_millis(100)));
        }
        for attempt in 1..250 {
            let instant = now + Duration::from_millis(attempt * 100);
            assert!(!transaction.send_failed(
                Err(std::io::Error::from(std::io::ErrorKind::WouldBlock)),
                instant
            ));
            assert!(transaction.retransmission_due(instant + Duration::from_millis(100)));
        }
        assert!(!transaction.send_failed(Ok(transaction.packet.len()), now));
        assert!(transaction.send_failed(Ok(0), now));
        assert!(transaction.send_failed(
            Err(std::io::Error::from(std::io::ErrorKind::ConnectionRefused)),
            now
        ));
    }

    #[test]
    fn hold_answer_survives_dtmf_cseq_advance_and_duplicate_final_reply() {
        let engine = SipEngine::without_transport_for_test();
        let (mut call, mut result) = pending_call(Instant::now());
        call.local_cseq += 1; // SIP INFO allocates a new dialog CSeq while INVITE waits.
        engine.calls.write().insert(1, call);
        let packet = response(200, 10, "inactive");
        engine.handle_invite_response(&packet, 200, "192.0.2.2:5060".parse().unwrap());
        assert_eq!(result.try_recv(), Ok(Ok(())));
        {
            let calls = engine.calls.read();
            let call = &calls[&1];
            assert!(!call
                .local_invite
                .as_ref()
                .is_some_and(super::super::types::LocalInviteOperation::is_pending_reinvite));
            assert!(call.hold_transaction.is_none());
            assert!(call.local_hold);
            assert_eq!(call.local_cseq, 11);
        }
        engine.poll_events();
        engine.handle_invite_response(&packet, 200, "192.0.2.2:5060".parse().unwrap());
        assert!(engine.poll_events().is_empty());
    }

    #[test]
    fn pending_hold_snapshot_remains_confirmed_until_the_final_answer() {
        let engine = SipEngine::without_transport_for_test();
        let (mut call, mut result) = pending_call(Instant::now());
        call.pending_local_hold = None;
        begin_local_hold(&mut call, true);
        engine.calls.write().insert(1, call);
        let snapshot = engine.get_active_calls();
        assert_eq!(snapshot[0].state, CallState::Connected);
        assert!(!snapshot[0].is_on_hold);
        assert!(matches!(
            result.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        engine.handle_invite_response(
            &response(183, 10, "inactive"),
            183,
            "192.0.2.2:5060".parse().unwrap(),
        );
        assert!(!engine.get_active_calls()[0].is_on_hold);
        engine.handle_invite_response(
            &response(200, 10, "inactive"),
            200,
            "192.0.2.2:5060".parse().unwrap(),
        );
        assert_eq!(result.try_recv(), Ok(Ok(())));
        assert!(engine.get_active_calls()[0].is_on_hold);
    }

    #[tokio::test]
    async fn next_hold_request_waits_for_previous_rpc_completion_after_final_commit() {
        let mut engine = SipEngine::without_transport_for_test();
        engine.socket = Some(std::sync::Arc::new(
            tokio::net::UdpSocket::bind("127.0.0.1:0")
                .await
                .unwrap()
                .into(),
        ));
        for target in [true, false] {
            let (mut call, mut result) = pending_call(Instant::now());
            // Reproduce the state after the final-response handler releases the
            // call lock, before its completion guard settles the original RPC.
            call.local_invite
                .as_mut()
                .unwrap()
                .attempt
                .final_response_status = Some(200);
            call.local_hold = target;
            call.pending_local_hold = None;
            call.state = if target {
                CallState::OnHold
            } else {
                CallState::Connected
            };
            call.hold_transaction.as_mut().unwrap().target = target;
            engine.calls.write().insert(1, call);

            assert_eq!(
                engine.start_hold_call(1, !target).unwrap_err(),
                "Previous re-INVITE still pending"
            );
            assert!(matches!(
                result.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
            assert_eq!(
                engine.calls.read()[&1]
                    .hold_transaction
                    .as_ref()
                    .unwrap()
                    .target,
                target
            );

            engine.finish_hold_response(1, 200);
            assert_eq!(result.try_recv(), Ok(Ok(())));
            assert!(engine.calls.read()[&1].hold_transaction.is_none());
            assert!(engine.start_hold_call(1, target).unwrap().is_none());
        }
    }

    #[test]
    fn other_successful_final_responses_complete_hold_instead_of_timing_out() {
        let engine = SipEngine::without_transport_for_test();
        let (call, mut result) = pending_call(Instant::now());
        engine.calls.write().insert(1, call);
        engine.handle_invite_response(
            &response(202, 10, "inactive"),
            202,
            "192.0.2.2:5060".parse().unwrap(),
        );
        assert_eq!(result.try_recv(), Ok(Ok(())));
        assert!(!engine.calls.read()[&1]
            .local_invite
            .as_ref()
            .is_some_and(super::super::types::LocalInviteOperation::is_pending_reinvite));
    }

    #[test]
    fn successful_resume_clears_both_hold_flags_after_dtmf() {
        let engine = SipEngine::without_transport_for_test();
        let (mut call, mut result) = pending_call(Instant::now());
        call.local_cseq = 11;
        call.local_hold = true;
        call.remote_hold = true;
        call.remote_media_direction = "inactive";
        call.pending_local_hold = Some(false);
        call.hold_transaction.as_mut().unwrap().target = false;
        engine.calls.write().insert(1, call);
        engine.handle_invite_response(
            &response(200, 10, "sendrecv"),
            200,
            "192.0.2.2:5060".parse().unwrap(),
        );
        assert_eq!(result.try_recv(), Ok(Ok(())));
        let calls = engine.calls.read();
        let call = &calls[&1];
        assert_eq!(call.state, CallState::Connected);
        assert!(!call.local_hold);
        assert!(!call.remote_hold);
        assert!(!call
            .local_invite
            .as_ref()
            .is_some_and(super::super::types::LocalInviteOperation::is_pending_reinvite));
    }

    #[test]
    fn rejected_hold_and_resume_restore_the_previous_policy_and_finish_ipc() {
        for target in [true, false] {
            for status in [302, 488, 491] {
                let engine = SipEngine::without_transport_for_test();
                let (mut call, mut result) = pending_call(Instant::now());
                call.local_hold = !target;
                call.pending_local_hold = Some(target);
                call.hold_transaction.as_mut().unwrap().target = target;
                engine.calls.write().insert(1, call);
                engine.handle_invite_response(
                    &response(status, 10, "inactive"),
                    status,
                    "192.0.2.2:5060".parse().unwrap(),
                );
                assert!(result.try_recv().unwrap().is_err());
                let calls = engine.calls.read();
                let call = &calls[&1];
                assert_eq!(call.local_hold, !target);
                assert!(!call
                    .local_invite
                    .as_ref()
                    .is_some_and(super::super::types::LocalInviteOperation::is_pending_reinvite));
                assert!(call.hold_transaction.is_none());
                assert_eq!(
                    call.state,
                    if target {
                        CallState::Connected
                    } else {
                        CallState::OnHold
                    }
                );
            }
        }
    }

    #[test]
    fn stale_or_foreign_response_cannot_complete_pending_hold() {
        let engine = SipEngine::without_transport_for_test();
        let (call, mut result) = pending_call(Instant::now());
        engine.calls.write().insert(1, call);
        engine.handle_invite_response(
            &response(200, 9, "inactive"),
            200,
            "192.0.2.2:5060".parse().unwrap(),
        );
        engine.handle_invite_response(
            &response(200, 10, "inactive"),
            200,
            "192.0.2.99:5060".parse().unwrap(),
        );
        engine.handle_invite_response(
            &response(200, 10, "inactive").replace("z9hG4bK-hold", "z9hG4bK-other"),
            200,
            "192.0.2.2:5060".parse().unwrap(),
        );
        assert!(matches!(
            result.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(engine.calls.read()[&1]
            .local_invite
            .as_ref()
            .is_some_and(super::super::types::LocalInviteOperation::is_pending_reinvite));
    }

    #[test]
    fn timeout_after_provisional_reply_ends_call_and_late_success_cannot_revive_it() {
        let now = Instant::now();
        let engine = SipEngine::without_transport_for_test();
        let (call, mut result) = pending_call(now);
        engine.calls.write().insert(1, call);
        engine.handle_invite_response(
            &response(100, 10, "inactive"),
            100,
            "192.0.2.2:5060".parse().unwrap(),
        );
        engine.service_hold_transactions(now + HOLD_TIMEOUT);
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.end_reason, CallEndReason::SignalingTimeout);
        assert_eq!(evidence.sip_status, None);
        assert!(result
            .try_recv()
            .unwrap()
            .unwrap_err()
            .contains("timed out"));
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
        assert_eq!(engine.poll_events().len(), 1);
        engine.service_hold_transactions(now + HOLD_TIMEOUT + HOLD_TIMEOUT);
        engine.handle_invite_response(
            &response(200, 10, "inactive"),
            200,
            "192.0.2.2:5060".parse().unwrap(),
        );
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
        assert!(engine.poll_events().is_empty());
    }

    #[test]
    fn hangup_releases_pending_operation_without_emitting_another_disconnect() {
        let now = Instant::now();
        let engine = SipEngine::without_transport_for_test();
        let (mut call, mut result) = pending_call(now);
        call.state = CallState::Disconnected;
        engine.calls.write().insert(1, call);
        engine.service_hold_transactions(now);
        assert!(result.try_recv().unwrap().is_err());
        assert!(!engine.calls.read()[&1]
            .local_invite
            .as_ref()
            .is_some_and(super::super::types::LocalInviteOperation::is_pending_reinvite));
        assert!(engine.poll_events().is_empty());
    }

    #[test]
    fn rejection_received_between_hangup_and_sweeper_cannot_revive_call() {
        let now = Instant::now();
        let engine = SipEngine::without_transport_for_test();
        let (mut call, mut result) = pending_call(now);
        call.state = CallState::Disconnected;
        engine.calls.write().insert(1, call);
        engine.handle_invite_response(
            &response(488, 10, "inactive"),
            488,
            "192.0.2.2:5060".parse().unwrap(),
        );
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
        engine.service_hold_transactions(now);
        assert!(result.try_recv().unwrap().is_err());
    }

    #[test]
    fn non_200_success_after_initial_cancellation_cannot_revive_call() {
        let engine = SipEngine::without_transport_for_test();
        let (mut call, _result) = pending_call(Instant::now());
        call.connected_at = None;
        call.state = CallState::Disconnected;
        call.local_invite.as_mut().unwrap().purpose =
            super::super::types::LocalInvitePurpose::Initial;
        call.pending_local_hold = None;
        call.hold_transaction = None;
        engine.calls.write().insert(1, call);
        engine.handle_invite_response(
            &response(202, 10, "sendrecv"),
            202,
            "192.0.2.2:5060".parse().unwrap(),
        );
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
    }

    #[test]
    fn unusable_success_answer_rolls_back_and_reports_failure() {
        let engine = SipEngine::without_transport_for_test();
        let (call, mut result) = pending_call(Instant::now());
        engine.calls.write().insert(1, call);
        engine.handle_invite_response(
            &response(200, 10, "sendrecv"),
            200,
            "192.0.2.2:5060".parse().unwrap(),
        );
        assert!(result.try_recv().unwrap().is_err());
        assert_eq!(engine.calls.read()[&1].state, CallState::Connected);
    }

    #[test]
    fn server_timeout_or_missing_dialog_ends_call() {
        for status in [408, 481] {
            let engine = SipEngine::without_transport_for_test();
            let (call, mut result) = pending_call(Instant::now());
            engine.calls.write().insert(1, call);
            engine.handle_invite_response(
                &response(status, 10, "inactive"),
                status,
                "192.0.2.2:5060".parse().unwrap(),
            );
            assert!(result.try_recv().unwrap().is_err());
            assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
            let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
            assert_eq!(evidence.end_reason, CallEndReason::SipFailure);
            assert_eq!(evidence.sip_status, Some(status));
        }
    }
}
