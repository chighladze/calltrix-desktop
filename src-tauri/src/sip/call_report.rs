use std::sync::Arc;
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;

use crate::call_history::HistoryHandoff;
use crate::models::{
    AnswerAckStatus, CallActionSource, CallEndEvidence, CallEndReason, CallProgressStage,
    CallRtpStartup, CallState,
};
use crate::recording::CallRecording;
use crate::rtp::diagnostics::CallMediaTrace;
use crate::rtp::session::{RtpQualitySnapshot, RtpSession};
use crate::rtp::video_session::VideoRtpSession;

use super::sdp::LocalMediaPermissions;
use super::types::SipCall;
use super::SipEngine;

use super::answer::ACK_WINDOW as INITIAL_ANSWER_ACK_WINDOW;

enum InitialAnswerAck {
    NotSent,
    WaitingUntil(Instant),
    Received,
    ReceivedLate,
}

impl InitialAnswerAck {
    fn status_at(&self, now: Instant) -> AnswerAckStatus {
        match self {
            Self::NotSent => AnswerAckStatus::NotExpected,
            Self::WaitingUntil(deadline) if now >= *deadline => AnswerAckStatus::TimedOut,
            Self::WaitingUntil(_) => AnswerAckStatus::Unconfirmed,
            Self::Received => AnswerAckStatus::Received,
            Self::ReceivedLate => AnswerAckStatus::ReceivedLate,
        }
    }
}

struct CallEnd {
    at: String,
    reason: CallEndReason,
    sip_status: Option<u16>,
    answer_ack: AnswerAckStatus,
    rtp_startup: Option<CallRtpStartup>,
    handoff: Arc<HistoryHandoff>,
}

pub(super) struct EndedCallMedia {
    recording: Option<Arc<CallRecording>>,
    _audio: Option<Arc<RtpSession>>,
    video: Option<Arc<VideoRtpSession>>,
}

impl EndedCallMedia {
    pub(super) fn stop(self) {
        if let Some(recording) = self.recording {
            recording.stop();
        }
        if let Some(video) = self.video {
            video.stop();
        }
    }
}

pub(super) struct CallReportTrace {
    answer: InitialAnswerAck,
    answer_source: Option<CallActionSource>,
    end_source: Option<CallActionSource>,
    furthest_stage: CallProgressStage,
    media: CallMediaTrace,
    end: Option<CallEnd>,
}

impl CallReportTrace {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            answer: InitialAnswerAck::NotSent,
            answer_source: None,
            end_source: None,
            furthest_stage: CallProgressStage::Setup,
            media: CallMediaTrace::new(now),
            end: None,
        }
    }

    pub(super) fn mark_stage(&mut self, stage: CallProgressStage) {
        if self.end.is_none() {
            self.furthest_stage = self.furthest_stage.max(stage);
        }
    }

    pub(super) fn record_answer(&mut self, source: CallActionSource) {
        if self.end.is_none() && self.furthest_stage < CallProgressStage::Connected {
            // A new claim after a failed audio open can come from another
            // control. A repeat for an established call must keep its owner.
            self.answer_source = Some(source);
            self.mark_stage(CallProgressStage::Answering);
        }
    }

    pub(super) fn record_end_source(&mut self, source: CallActionSource) {
        if self.end.is_none() {
            self.end_source = Some(source);
        }
    }

    pub(super) fn initial_answer_sent(&mut self, now: Instant) {
        if self.end.is_none() && matches!(self.answer, InitialAnswerAck::NotSent) {
            self.answer = InitialAnswerAck::WaitingUntil(now + INITIAL_ANSWER_ACK_WINDOW);
        }
    }

    pub(super) fn acknowledge(&mut self, now: Instant) {
        if let InitialAnswerAck::WaitingUntil(deadline) = self.answer {
            if self.end.is_none() {
                self.answer = if now >= deadline {
                    InitialAnswerAck::ReceivedLate
                } else {
                    InitialAnswerAck::Received
                };
                self.mark_stage(CallProgressStage::AnswerAcknowledged);
            }
        }
    }

    fn finish(
        &mut self,
        now: Instant,
        reason: CallEndReason,
        sip_status: Option<u16>,
        snapshot: Option<RtpQualitySnapshot>,
        rtp_startup: Option<CallRtpStartup>,
    ) {
        if self.end.is_none() {
            self.media.finish(now, snapshot);
            let rtp_startup = rtp_startup
                .zip(self.media.rtp_phases().after_answer)
                .map(|(startup, counts)| startup.through(counts));
            self.end_source = match reason {
                CallEndReason::RemoteBye | CallEndReason::RemoteCancel => {
                    Some(CallActionSource::RemotePeer)
                }
                CallEndReason::SipFailure => self
                    .end_source
                    .or(sip_status.map(|_| CallActionSource::RemotePeer)),
                CallEndReason::LocalHangup
                | CallEndReason::LocalDecline
                | CallEndReason::LocalRedirect => self.end_source,
                CallEndReason::SetupTimeout
                | CallEndReason::SignalingTimeout
                | CallEndReason::TransportFailure
                | CallEndReason::MediaFailure
                | CallEndReason::Transfer => Some(CallActionSource::Application),
                CallEndReason::Unknown => None,
            };
            self.end = Some(CallEnd {
                at: crate::timestamps::now(),
                reason,
                sip_status: sip_status.filter(|status| (200..=699).contains(status)),
                answer_ack: self.answer.status_at(now),
                rtp_startup,
                handoff: Arc::new(HistoryHandoff::new(now)),
            });
        }
    }
}

impl SipCall {
    pub(super) fn unstaged_handoff(&self) -> Option<&Arc<HistoryHandoff>> {
        let handoff = &self.report.end.as_ref()?.handoff;
        (self.state == CallState::Disconnected && !self.history_recorded && !handoff.is_staged())
            .then_some(handoff)
    }

    // Allocation alone does not establish media. Preserve prior observations
    // if an early negotiation is cleared by an authentication retry.
    fn report_media_snapshot(&self) -> Option<RtpQualitySnapshot> {
        let snapshot = self.rtp_session.as_ref()?.quality_snapshot();
        observed_media(self.negotiated_remote_rtp_addr.is_some(), snapshot)
    }

    pub(super) fn discard_answer_media(&mut self, snapshot: RtpQualitySnapshot) {
        self.report
            .media
            .discard_pre_answer_session(Instant::now(), snapshot);
    }

    pub(super) fn mark_connected(
        &mut self,
        permissions: LocalMediaPermissions,
        activate: impl FnOnce(&RtpSession),
    ) {
        if self.connected_at.is_none() && self.report.end.is_none() {
            let now = Instant::now();
            if let Some(session) = &self.rtp_session {
                let (early_rx, early_tx) = session.startup.mark_connected(
                    now,
                    permissions.rx_enabled,
                    permissions.tx_enabled,
                );
                let mut baseline = session.quality_snapshot();
                // Early RTP may still be flowing on an outgoing call. Use the
                // same boundary as the workers, even if a packet just arrived.
                baseline.jitter_stats.packets_accepted = early_rx;
                baseline.tx_packets = early_tx;
                self.report.media.mark_connected(
                    now,
                    observed_media(self.negotiated_remote_rtp_addr.is_some(), baseline),
                );
                activate(session);
                self.report
                    .media
                    .prime_answer_interval(now, baseline, session.quality_snapshot());
            } else {
                self.report.media.mark_connected(now, None);
            }
            self.setup_deadline = None;
            self.connected_at = Some(crate::timestamps::now());
            self.report.mark_stage(CallProgressStage::Connected);
        }
    }

    pub(super) fn disconnect(&mut self, reason: CallEndReason, sip_status: Option<u16>) {
        self.detach_ended_media(reason, sip_status).stop();
    }

    pub(super) fn detach_ended_media(
        &mut self,
        reason: CallEndReason,
        sip_status: Option<u16>,
    ) -> EndedCallMedia {
        self.detach_ended_media_at(reason, sip_status, Instant::now())
    }

    pub(super) fn detach_ended_media_at(
        &mut self,
        reason: CallEndReason,
        sip_status: Option<u16>,
        now: Instant,
    ) -> EndedCallMedia {
        // Keep the INVITE identity for late final responses, never the
        // outbound packet (which may carry credentials) after teardown.
        if let Some(operation) = self.local_invite.as_mut() {
            operation.calling = None;
        }
        self.answer_cancel = None;
        self.tls_answer_media = None;
        if !self
            .pending_answer
            .as_ref()
            .is_some_and(|answer| answer.bye_requested || answer.rejected)
        {
            self.pending_answer = None;
        }
        if self.audio_security.required() && self.pending_answer.is_none() {
            self.last_incoming_invite_response = None;
        }
        self.audio_security = Default::default();
        self.incoming_sdp = None;
        if self.report.end.is_none() {
            let snapshot = self.report_media_snapshot();
            let startup = self
                .rtp_session
                .as_ref()
                .and_then(|session| session.startup.snapshot(now));
            self.report
                .finish(now, reason, sip_status, snapshot, startup);
        }
        // Revoke capture before publishing the terminal state. Native driver
        // cleanup belongs to the RTP supervisor and never joins here.
        if let Some(audio) = &self.rtp_session {
            audio.stop();
        }
        self.state = CallState::Disconnected;
        EndedCallMedia {
            recording: self.recording.take(),
            _audio: self.rtp_session.take(),
            video: self.video_rtp_session.take(),
        }
    }

    pub(super) fn end_evidence(&self) -> Option<CallEndEvidence> {
        let end = self.report.end.as_ref()?;
        Some(CallEndEvidence {
            ended_at: end.at.clone(),
            connected_at: self.connected_at.clone(),
            end_reason: end.reason,
            sip_status: end.sip_status,
            answer_ack: end.answer_ack,
            answer_source: self.report.answer_source,
            end_source: self.report.end_source,
            furthest_stage: Some(self.report.furthest_stage),
            rtp_phases: Some(self.report.media.rtp_phases()),
            rtp_startup: end.rtp_startup,
            media: self.report.media.samples(),
            media_truncated: self.report.media.truncated(),
        })
    }
}

fn observed_media(negotiated: bool, snapshot: RtpQualitySnapshot) -> Option<RtpQualitySnapshot> {
    (negotiated || snapshot.jitter_stats.packets_accepted > 0 || snapshot.tx_packets > 0)
        .then_some(snapshot)
}

impl SipEngine {
    pub(super) fn sample_call_media(&self, now: Instant) {
        for call in self.calls.write().values_mut() {
            if call.state != CallState::Disconnected && call.report.media.due(now) {
                if let Some(snapshot) = call.report_media_snapshot() {
                    call.report.media.observe(now, snapshot);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn matched_bye_reaches_the_persisted_report_for_the_original_history_row() {
        use crate::call_history::HistoryWriter;
        use crate::db::Database;
        use crate::sip::dialog::tests::{offline_dialog, request};
        use crate::sip::SipEvent;

        let (engine, peer) = offline_dialog(CallState::Connected).await;
        let (history_id, connected_at) = {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            call.remote_name = "Synthetic call-report peer".into();
            call.remote_number = "+15550100321".into();
            call.started_at = Some("2026-01-01T01:00:00Z".into());
            call.connected_at = None;
            call.report.record_answer(CallActionSource::IncomingWindow);
            let sent = Instant::now();
            call.report.initial_answer_sent(sent);
            call.pending_answer = Some(crate::sip::answer::PendingAnswer::new(
                sent,
                42,
                peer.local_addr().unwrap(),
            ));
            call.mark_connected(
                crate::sip::sdp::local_media_permissions_for_remote_direction("sendrecv").unwrap(),
                |_| {},
            );
            (call.history_id.clone(), call.connected_at.clone().unwrap())
        };
        let db = Arc::new(Database::open(&":memory:".into()).unwrap());
        let launch_id = uuid::Uuid::new_v4();
        let (updated, mut notification) = tokio::sync::mpsc::unbounded_channel();
        let writer = HistoryWriter::start(db.clone(), launch_id, move || {
            let _ = updated.send(());
        });
        let input = writer.start_intake(|_| None, |_| {});

        let peer_addr = peer.local_addr().unwrap();
        engine.observe_invite_ack(&request("ACK", "", ""), peer_addr);
        engine.handle_incoming_bye(&request("BYE", "", ""), peer_addr);
        let event = engine.event_rx().lock().await.try_recv().unwrap();
        let SipEvent::CallState {
            call_id,
            completed_history: Some(history),
            ..
        } = event
        else {
            panic!("missing terminal history handoff");
        };
        // Exercise the owned event after reclaiming the original SIP dialog.
        engine.calls.write().remove(&call_id);
        input.try_send((call_id, history)).unwrap();
        tokio::time::timeout(Duration::from_secs(30), notification.recv())
            .await
            .unwrap()
            .unwrap();
        let report = db.completed_call_report(&history_id).unwrap().unwrap();
        assert_eq!(report.report_id.to_string(), history_id);
        assert_eq!(report.launch_id, launch_id);
        assert_eq!(report.schema_version, 2);
        assert_eq!(report.evidence.end_reason, CallEndReason::RemoteBye);
        assert_eq!(report.evidence.connected_at, Some(connected_at));
        assert_eq!(
            report.evidence.answer_source,
            Some(CallActionSource::IncomingWindow)
        );
        assert_eq!(
            report.evidence.end_source,
            Some(CallActionSource::RemotePeer)
        );
        assert_eq!(
            report.evidence.furthest_stage,
            Some(CallProgressStage::AnswerAcknowledged)
        );
        assert_eq!(report.evidence.rtp_phases, Some(Default::default()));
        let history = db.get_call_history(Some(1)).unwrap();
        assert_eq!(history[0].id, history_id);
        let exported = serde_json::to_string(&report).unwrap();
        for private in [
            &history[0].remote_name[..],
            &history[0].remote_number,
            &history[0].account_id,
            "dialog-call-id",
            "example.invalid",
        ] {
            assert!(!exported.contains(private));
        }
        writer.shutdown();
    }

    #[test]
    fn packets_before_first_sdp_are_early_media_even_if_the_answer_has_no_provisional_sdp() {
        let start = Instant::now();
        let mut trace = CallMediaTrace::new(start);
        let idle = RtpQualitySnapshot::default();
        assert!(observed_media(false, idle).is_none());
        assert!(observed_media(true, idle).is_some());
        let mut early = idle;
        early.jitter_stats.packets_accepted = 7;
        trace.mark_connected(start, observed_media(false, early));
        let mut final_read = early;
        final_read.jitter_stats.packets_accepted = 9;
        final_read.tx_packets = 1;
        trace.finish(
            start + Duration::from_millis(200),
            observed_media(true, final_read),
        );
        let phases = trace.rtp_phases();
        assert_eq!(phases.before_answer.unwrap().rx_packets, 7);
        assert_eq!(phases.after_answer.unwrap().rx_packets, 2);
        assert_eq!(phases.after_answer.unwrap().tx_packets, 1);

        let mut cancelled = CallMediaTrace::new(start);
        cancelled.finish(start, observed_media(false, final_read));
        assert_eq!(cancelled.rtp_phases().before_answer.unwrap().rx_packets, 9);
        assert!(cancelled.rtp_phases().after_answer.is_none());
    }

    #[test]
    fn ack_deadline_uses_receipt_time_and_freezes_with_terminal_evidence() {
        let start = Instant::now();
        let deadline = start + INITIAL_ANSWER_ACK_WINDOW;
        for (ack, finish, expected) in [
            (None, start, AnswerAckStatus::Unconfirmed),
            (None, deadline, AnswerAckStatus::TimedOut),
            (Some(start), deadline, AnswerAckStatus::Received),
            (Some(deadline), deadline, AnswerAckStatus::ReceivedLate),
        ] {
            let mut trace = CallReportTrace::new(start);
            trace.initial_answer_sent(start);
            trace.initial_answer_sent(start + Duration::from_secs(5));
            if let Some(at) = ack {
                trace.acknowledge(at);
            }
            trace.finish(finish, CallEndReason::RemoteBye, None, None, None);
            trace.acknowledge(deadline + Duration::from_secs(1));
            trace.finish(
                deadline + Duration::from_secs(2),
                CallEndReason::LocalHangup,
                None,
                None,
                None,
            );
            let end = trace.end.unwrap();
            assert_eq!(end.reason, CallEndReason::RemoteBye);
            assert_eq!(end.answer_ack, expected);
        }
    }

    #[test]
    fn startup_evidence_freezes_with_a_short_bye_and_preserves_first_interval_errors() {
        let at = Instant::now();
        let mut trace = CallReportTrace::new(at);
        let mut snapshot = RtpQualitySnapshot {
            has_remote_addr: true,
            tx_media_expected: true,
            rx_media_expected: true,
            ..Default::default()
        };
        trace.media.mark_connected(at, Some(snapshot));
        let startup = crate::rtp::startup::RtpStartup::default();
        startup.mark_connected(at, true, true);
        startup.record_tx();
        snapshot.tx_packets = 1;
        snapshot.tx_errors = 1;
        snapshot.rx_wrong_payloads = 1;
        let end = at + Duration::from_millis(65);
        trace.finish(
            end,
            CallEndReason::RemoteBye,
            None,
            Some(snapshot),
            startup.snapshot(end),
        );
        let stored = trace.end.as_ref().unwrap().rtp_startup.unwrap();
        assert_eq!(stored.connected_duration_ms, 65);
        assert_eq!(stored.tx_packets_first3s, 1);
        assert_eq!(stored.first_rx_ms, None);
        assert_eq!(stored.rx_packets_first3s, 0);
        let issues = &trace.media.samples()[0].issues;
        assert!(issues.contains(&crate::models::CallMediaIssue::SendError));
        assert!(issues.contains(&crate::models::CallMediaIssue::ReceiveContract));
        assert!(!issues.contains(&crate::models::CallMediaIssue::NoIncomingRtp));
        startup.record_rx(1);
        trace.finish(end, CallEndReason::LocalHangup, None, None, None);
        assert_eq!(trace.end.unwrap().rtp_startup, Some(stored));
    }

    #[test]
    fn completed_history_counts_whole_seconds_and_clamps_clock_rollback() {
        for (ended_at, expected) in [
            ("2026-01-01T00:00:02.899999999Z", 1),
            ("2026-01-01T00:00:02.900Z", 2),
            ("2026-01-01T00:00:00.950Z", 0),
            ("2025-12-31T23:59:58.000Z", 0),
        ] {
            let (mut call, _) = crate::sip::hold::tests::pending_call(Instant::now());
            call.connected_at = Some("2026-01-01T05:30:00.900+05:30".into());
            call.disconnect(CallEndReason::RemoteBye, None);
            call.report.end.as_mut().unwrap().at = ended_at.into();
            let (history, evidence, _) = call.completed_history().unwrap();
            assert_eq!(history.duration_secs, expected, "{ended_at}");
            assert_eq!(evidence.ended_at, ended_at);
        }
    }

    #[test]
    fn setup_timeout_has_no_media_or_network_status_when_no_dialog_was_established() {
        let now = Instant::now();
        let engine = SipEngine::without_transport_for_test();
        let (mut call, _) = crate::sip::hold::tests::pending_call(now);
        call.direction = crate::models::CallDirection::Incoming;
        call.connected_at = None;
        call.state = CallState::Ringing;
        call.setup_deadline = Some(now);
        engine.calls.write().insert(1, call);
        engine.service_call_setups(now);
        let (history, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(history.duration_secs, 0);
        assert_eq!(evidence.end_reason, CallEndReason::SetupTimeout);
        assert_eq!(evidence.connected_at, None);
        assert_eq!(evidence.sip_status, None);
        assert_eq!(evidence.answer_ack, AnswerAckStatus::NotExpected);
        assert!(evidence.media.is_empty());
        assert!(evidence.rtp_startup.is_none());
    }
}
