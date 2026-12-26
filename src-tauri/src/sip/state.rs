use std::collections::VecDeque;
use std::sync::Arc;

use parking_lot::RwLock;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::models::*;

use super::engine::FALLBACK_EVENT_QUEUE_CAPACITY;
use super::{types::SipCall, CompletedCallHistory, SipEngine, SipEvent};

pub(super) fn try_send_sip_event(sender: &mpsc::Sender<SipEvent>, event: SipEvent) -> bool {
    match sender.try_send(event) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Full(_)) => {
            warn!("[SIP] Event queue is full; event was not accepted");
            false
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            warn!("[SIP] Event queue is closed; event was not accepted");
            false
        }
    }
}

pub(super) fn push_bounded_call_event(
    queue: &RwLock<VecDeque<CallStateEvent>>,
    event: CallStateEvent,
) {
    let mut queue = queue.write();
    if let Some(index) = queue
        .iter()
        .position(|existing| existing.call_id == event.call_id)
    {
        queue.remove(index);
    }
    while queue.len() >= FALLBACK_EVENT_QUEUE_CAPACITY {
        queue.pop_front();
    }
    queue.push_back(event);
}

fn incoming_call_status_from_parts(
    call_id: u32,
    call: Option<(&CallDirection, &CallState)>,
) -> Option<IncomingCallStatus> {
    let (direction, state) = call?;
    if *state == CallState::Disconnected {
        return None;
    }

    Some(IncomingCallStatus {
        call_id,
        state: state.clone(),
        direction: direction.clone(),
    })
}

impl SipEngine {
    pub fn get_incoming_call_details(&self, call_id: u32) -> Option<IncomingCallEvent> {
        let calls = self.calls.read();
        let call = calls.get(&call_id)?;
        if call.direction != CallDirection::Incoming || call.state == CallState::Disconnected {
            return None;
        }
        Some(IncomingCallEvent {
            call_id,
            remote_number: call.remote_number.clone(),
            remote_name: call.remote_name.clone(),
            remote_uri: call.remote_uri.clone(),
            remote_offered_video: call.remote_offered_video,
        })
    }

    pub fn get_active_calls(&self) -> Vec<ActiveCall> {
        let calls = self.calls.read();
        calls
            .values()
            .filter(|c| c.state != CallState::Disconnected)
            .map(|c| {
                let duration = c
                    .connected_at
                    .as_ref()
                    .and_then(|t| crate::timestamps::parse(t))
                    .map(|t| jiff::Timestamp::now().duration_since(t).as_secs().max(0) as u64)
                    .unwrap_or(0);

                ActiveCall {
                    id: c.call_id.to_string(),
                    call_id: c.call_id,
                    remote_uri: c.remote_uri.clone(),
                    remote_name: c.remote_name.clone(),
                    remote_number: c.remote_number.clone(),
                    direction: c.direction.clone(),
                    state: c.state.clone(),
                    started_at: c.started_at.clone(),
                    connected_at: c.connected_at.clone(),
                    duration_secs: duration,
                    is_muted: c.rtp_session.as_ref().is_some_and(|r| r.is_muted()),
                    is_on_hold: c.state == CallState::OnHold,
                    is_recording: c.recording.is_some(),
                    is_encrypted: c.srtp_active(),
                    media_security: c.media_security(),
                    in_conference: false,
                    local_video_enabled: c.local_video_enabled,
                    remote_offered_video: c.remote_offered_video,
                    video_negotiated: c.video_negotiated,
                    video_codec: c.negotiated_video_codec.clone(),
                    account_id: c.account_id.clone(),
                    remote_media_started: c
                        .rtp_session
                        .as_ref()
                        .is_some_and(|rtp| rtp.remote_media_started()),
                }
            })
            .collect()
    }

    pub fn get_incoming_call_status(&self, call_id: u32) -> Option<IncomingCallStatus> {
        let calls = self.calls.read();
        let call = calls.get(&call_id);
        incoming_call_status_from_parts(call_id, call.map(|call| (&call.direction, &call.state)))
    }

    pub fn get_call_quality_diagnostics(&self) -> Vec<CallQualityDiagnostics> {
        let calls = self.calls.read();
        calls
            .values()
            .filter(|c| c.state != CallState::Disconnected)
            .map(|c| {
                let duration = c
                    .connected_at
                    .as_ref()
                    .and_then(|t| crate::timestamps::parse(t))
                    .map(|t| jiff::Timestamp::now().duration_since(t).as_secs().max(0) as u64)
                    .unwrap_or(0);

                if let Some(rtp) = &c.rtp_session {
                    let snap = rtp.quality_snapshot();
                    let (input_device, output_device) = rtp.active_audio_devices();
                    CallQualityDiagnostics {
                        call_id: c.call_id,
                        state: c.state.clone(),
                        codec: c.negotiated_codec.name().to_string(),
                        duration_secs: duration,
                        active_input_device: Some(input_device),
                        active_output_device: Some(output_device),
                        rtp_input_device_available: snap.input_device_available,
                        rtp_output_device_available: snap.output_device_available,
                        rtp_input_device_errors: snap.input_device_errors,
                        rtp_output_device_errors: snap.output_device_errors,
                        rtp_output_recoveries: snap.output_recoveries,
                        rtp_quality_issues: rtp.quality_issue_codes(snap),
                        local_port: snap.local_port,
                        has_remote_addr: snap.has_remote_addr,
                        is_muted: snap.is_muted,
                        is_on_hold: c.state == CallState::OnHold || snap.is_held,
                        rtp_tx_expected: snap.tx_media_expected,
                        rtp_rx_expected: snap.rx_media_expected,
                        recv_packets: snap.recv_packets,
                        rtp_rx_wrong_payloads: snap.rx_wrong_payloads,
                        rtp_rx_invalid_payload_sizes: snap.rx_invalid_payload_sizes,
                        rtp_input_overruns: snap.input_overruns,
                        rtp_input_latency_drops: snap.input_latency_drops,
                        rtp_input_starvation_frames: snap.input_starvation_frames,
                        rtp_input_starvation_samples: snap.input_starvation_samples,
                        rtp_input_drift_expanded_frames: snap.input_drift_expanded_frames,
                        rtp_input_drift_compressed_frames: snap.input_drift_compressed_frames,
                        rtp_input_queue_depth_samples: snap.input_queue_depth_samples,
                        rtp_input_limiter_hits: snap.input_limiter_hits,
                        rtp_input_processed_samples: snap.input_processed_samples,
                        rtp_uplink_rms_dbfs: snap.uplink_rms_dbfs,
                        rtp_uplink_peak_dbfs: snap.uplink_peak_dbfs,
                        rtp_send_late_frames: snap.send_late_frames,
                        rtp_tx_packets: snap.tx_packets,
                        rtp_tx_would_block: snap.tx_would_block,
                        rtp_tx_errors: snap.tx_errors,
                        rtp_output_underruns: snap.output_underruns,
                        rtp_remote_source_changes: snap.remote_source_changes,
                        jb_packets_received: snap.jitter_stats.packets_received,
                        jb_packets_played: snap.jitter_stats.packets_played,
                        jb_packets_lost: snap.jitter_stats.packets_lost,
                        jb_packets_late: snap.jitter_stats.packets_late,
                        jb_packets_duplicate: snap.jitter_stats.packets_duplicate,
                        jb_underruns: snap.jitter_stats.underruns,
                        jb_current_depth: snap.jitter_stats.current_depth,
                        jb_packets_accepted: snap.jitter_stats.packets_accepted,
                        jb_target_depth: snap.jitter_stats.target_depth,
                        jb_network_gap_frames: snap.jitter_stats.network_gap_frames,
                        jb_plc_generated: snap.jitter_stats.plc_generated,
                        jb_empty_frames: snap.jitter_stats.empty_frames,
                        jb_prefetch_frames: snap.jitter_stats.prefetch_frames,
                        jb_rebuffer_events: snap.jitter_stats.rebuffer_events,
                        jb_rebuffer_frames: snap.jitter_stats.rebuffer_frames,
                        jb_capacity_discards: snap.jitter_stats.capacity_discards,
                        jb_intentional_discards: snap.jitter_stats.intentional_discards,
                        jb_stream_resets: snap.jitter_stats.stream_resets,
                        jb_manual_resets: snap.jitter_stats.manual_resets,
                        jb_ssrc_switches: snap.jitter_stats.ssrc_switches,
                        jb_interarrival_jitter_ticks: snap.jitter_stats.rfc_jitter,
                        jb_interarrival_jitter_peak_ticks: snap.jitter_stats.rfc_jitter_peak,
                    }
                } else {
                    CallQualityDiagnostics {
                        call_id: c.call_id,
                        state: c.state.clone(),
                        codec: c.negotiated_codec.name().to_string(),
                        duration_secs: duration,
                        active_input_device: None,
                        active_output_device: None,
                        rtp_input_device_available: false,
                        rtp_output_device_available: false,
                        rtp_input_device_errors: 0,
                        rtp_output_device_errors: 0,
                        rtp_output_recoveries: 0,
                        rtp_quality_issues: Vec::new(),
                        local_port: 0,
                        has_remote_addr: false,
                        is_muted: false,
                        is_on_hold: c.state == CallState::OnHold,
                        rtp_tx_expected: false,
                        rtp_rx_expected: false,
                        recv_packets: 0,
                        rtp_rx_wrong_payloads: 0,
                        rtp_rx_invalid_payload_sizes: 0,
                        rtp_input_overruns: 0,
                        rtp_input_latency_drops: 0,
                        rtp_input_starvation_frames: 0,
                        rtp_input_starvation_samples: 0,
                        rtp_input_drift_expanded_frames: 0,
                        rtp_input_drift_compressed_frames: 0,
                        rtp_input_queue_depth_samples: 0,
                        rtp_input_limiter_hits: 0,
                        rtp_input_processed_samples: 0,
                        rtp_uplink_rms_dbfs: None,
                        rtp_uplink_peak_dbfs: None,
                        rtp_send_late_frames: 0,
                        rtp_tx_packets: 0,
                        rtp_tx_would_block: 0,
                        rtp_tx_errors: 0,
                        rtp_output_underruns: 0,
                        rtp_remote_source_changes: 0,
                        jb_packets_received: 0,
                        jb_packets_played: 0,
                        jb_packets_lost: 0,
                        jb_packets_late: 0,
                        jb_packets_duplicate: 0,
                        jb_underruns: 0,
                        jb_current_depth: 0,
                        jb_packets_accepted: 0,
                        jb_target_depth: 0,
                        jb_network_gap_frames: 0,
                        jb_plc_generated: 0,
                        jb_empty_frames: 0,
                        jb_prefetch_frames: 0,
                        jb_rebuffer_events: 0,
                        jb_rebuffer_frames: 0,
                        jb_capacity_discards: 0,
                        jb_intentional_discards: 0,
                        jb_stream_resets: 0,
                        jb_manual_resets: 0,
                        jb_ssrc_switches: 0,
                        jb_interarrival_jitter_ticks: 0,
                        jb_interarrival_jitter_peak_ticks: 0,
                    }
                }
            })
            .collect()
    }

    pub fn poll_events(&self) -> Vec<CallStateEvent> {
        let mut events = self.pending_events.write();
        events.drain(..).collect()
    }

    pub(crate) fn get_completed_call_history(&self, call_id: u32) -> Option<CompletedCallHistory> {
        self.calls.read().get(&call_id)?.completed_history()
    }

    pub(crate) fn unstaged_completed_call_ids(&self) -> Vec<u32> {
        self.calls
            .read()
            .values()
            .filter(|call| call.unstaged_handoff().is_some())
            .map(|call| call.call_id)
            .collect()
    }
}

impl SipCall {
    pub(super) fn completed_history(&self) -> Option<CompletedCallHistory> {
        let handoff = self.unstaged_handoff()?;
        let evidence = self.end_evidence()?;
        let call_type = match &self.direction {
            CallDirection::Outgoing => CallHistoryType::Outgoing,
            CallDirection::Incoming => {
                if self.connected_at.is_some() {
                    CallHistoryType::Incoming
                } else if self
                    .last_incoming_invite_response
                    .as_ref()
                    .is_some_and(|cached| cached.response.starts_with("SIP/2.0 486 "))
                {
                    CallHistoryType::Declined
                } else {
                    CallHistoryType::Missed
                }
            }
        };

        let duration = self
            .connected_at
            .as_ref()
            .and_then(|t| crate::timestamps::parse(t))
            .and_then(|start| {
                crate::timestamps::parse(&evidence.ended_at)
                    .map(|end| end.duration_since(start).as_secs().max(0) as u64)
            })
            .unwrap_or(0);

        Some((
            CallRecord {
                id: self.history_id.clone(),
                remote_name: self.remote_name.clone(),
                remote_number: self.remote_number.clone(),
                call_type,
                started_at: self
                    .started_at
                    .clone()
                    .unwrap_or_else(|| evidence.ended_at.clone()),
                duration_secs: duration,
                account_id: self.account_id.clone(),
            },
            evidence,
            Arc::clone(handoff),
        ))
    }
}

impl SipEngine {
    pub fn mark_call_history_recorded(&self, call_id: u32) {
        if let Some(call) = self.calls.write().get_mut(&call_id) {
            call.history_recorded = true;
        }
    }

    pub fn event_rx(&self) -> &Arc<tokio::sync::Mutex<mpsc::Receiver<SipEvent>>> {
        &self.event_rx
    }

    pub(super) fn emit_call_state(&self, call_id: u32, state: &str) {
        debug!("[SIP] EMIT call-state: call_id={call_id}, state={state}");
        let (video_state, completed_history, media_security, media_error) = {
            let calls = self.calls.read();
            let call = calls.get(&call_id);
            let video = call.map(|call| {
                (
                    call.local_video_enabled,
                    call.remote_offered_video,
                    call.video_negotiated,
                )
            });
            let history = if state == "disconnected" {
                call.and_then(SipCall::completed_history).map(Box::new)
            } else {
                None
            };
            (
                video,
                history,
                call.and_then(SipCall::media_security),
                call.and_then(|call| call.media_error),
            )
        };

        let event = CallStateEvent {
            media_error,
            media_security,
            call_id,
            state: state.to_string(),
            local_video_enabled: video_state.map(|(local, _, _)| local),
            remote_offered_video: video_state.map(|(_, remote, _)| remote),
            video_negotiated: video_state.map(|(_, _, negotiated)| negotiated),
        };
        push_bounded_call_event(&self.pending_events, event);
        try_send_sip_event(
            &self.event_tx,
            SipEvent::CallState {
                media_error,
                media_security,
                call_id,
                state: state.to_string(),
                completed_history,
                local_video_enabled: video_state.map(|(local, _, _)| local),
                remote_offered_video: video_state.map(|(_, remote, _)| remote),
                video_negotiated: video_state.map(|(_, _, negotiated)| negotiated),
            },
        );
    }

    pub(super) fn emit_reg_status(&self, account_id: &str, status: &str, message: &str) {
        debug!(status, "[SIP] EMIT registration status");
        try_send_sip_event(
            &self.event_tx,
            SipEvent::RegistrationStatus {
                account_id: account_id.to_string(),
                status: status.to_string(),
                message: message.to_string(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(call_id: u32, state: &str) -> CallStateEvent {
        CallStateEvent {
            media_error: None,
            media_security: None,
            call_id,
            state: state.to_string(),
            local_video_enabled: None,
            remote_offered_video: None,
            video_negotiated: None,
        }
    }

    #[test]
    fn fallback_events_are_bounded_and_coalesce_per_call() {
        let queue = RwLock::new(VecDeque::new());
        push_bounded_call_event(&queue, event(1, "ringing"));
        push_bounded_call_event(&queue, event(1, "connected"));
        assert_eq!(queue.read().len(), 1);
        assert_eq!(queue.read().front().unwrap().state, "connected");

        for call_id in 2..=(FALLBACK_EVENT_QUEUE_CAPACITY as u32 + 2) {
            push_bounded_call_event(&queue, event(call_id, "ringing"));
        }
        assert_eq!(queue.read().len(), FALLBACK_EVENT_QUEUE_CAPACITY);
        assert_eq!(
            queue.read().back().unwrap().call_id,
            FALLBACK_EVENT_QUEUE_CAPACITY as u32 + 2
        );
    }

    #[test]
    fn incoming_call_status_exposes_only_active_state_and_direction() {
        let status = incoming_call_status_from_parts(
            42,
            Some((&CallDirection::Incoming, &CallState::Ringing)),
        );

        assert_eq!(
            status,
            Some(IncomingCallStatus {
                call_id: 42,
                state: CallState::Ringing,
                direction: CallDirection::Incoming,
            })
        );
        assert_eq!(incoming_call_status_from_parts(42, None), None);
        assert_eq!(
            incoming_call_status_from_parts(
                42,
                Some((&CallDirection::Incoming, &CallState::Disconnected)),
            ),
            None
        );
    }
}
