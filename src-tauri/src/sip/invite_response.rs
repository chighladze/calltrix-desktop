use std::net::SocketAddr;

use tracing::{debug, info, warn};

use crate::models::{CallActionSource, CallDirection, CallEndReason, CallProgressStage, CallState};

use super::auth::compute_digest_auth;
use super::call_control::ensure_complete_datagram_send;
use super::parsing::{
    extract_header, extract_param, extract_sdp_connection, extract_single_header,
    extract_tag_from_to, extract_uri_from_contact, validated_tag,
};
use super::sdp::{
    answer_direction_is_compatible, build_active_video_mline, build_rejected_video_mline,
    build_sdp_ex, effective_offer_codecs, local_media_permissions_for_remote_direction,
    local_offer_direction, parse_sdp_direction, parse_sdp_media_with_preferences,
    parse_sdp_video_codec_with_preferences, parse_sdp_video_media_with_preferences,
    sdp_has_active_video_media, should_advertise_telephone_event,
};
use super::transaction::generate_branch;
use super::types::{
    established_call_state, established_state_name, is_late_invite_response_for_disconnected_call,
    LocalInviteOperation, LocalInvitePurpose, SipCall,
};
use super::SipEngine;

#[derive(Clone, PartialEq, Eq)]
struct InviteResponseKey {
    cseq: u32,
    via_branch: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InviteResponseClaim {
    Current,
    DuplicateFinal,
    Unmatched,
}

fn invite_response_matches(call: &SipCall, key: &InviteResponseKey, source: SocketAddr) -> bool {
    call.local_invite
        .as_ref()
        .is_some_and(|operation| operation.matches_response(key.cseq, &key.via_branch, source))
}

fn claim_invite_response(
    call: &mut SipCall,
    key: &InviteResponseKey,
    source: SocketAddr,
    status: u16,
) -> InviteResponseClaim {
    let Some(operation) = call.local_invite.as_mut() else {
        return InviteResponseClaim::Unmatched;
    };
    claim_invite_operation_response(operation, key, source, status)
}

fn claim_invite_operation_response(
    operation: &mut LocalInviteOperation,
    key: &InviteResponseKey,
    source: SocketAddr,
    status: u16,
) -> InviteResponseClaim {
    if !operation.matches_response(key.cseq, &key.via_branch, source) {
        return InviteResponseClaim::Unmatched;
    }
    if operation.attempt.final_response_status.is_some() {
        return if status >= 200 {
            InviteResponseClaim::DuplicateFinal
        } else {
            InviteResponseClaim::Unmatched
        };
    }
    if status >= 200 {
        operation.attempt.final_response_status = Some(status);
    }
    InviteResponseClaim::Current
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InviteSuccessMediaDecision {
    ApplyNegotiatedMedia,
    RetainEstablishedMedia,
    TerminateInitialDialog,
}

pub(super) fn decide_invite_success_media(
    was_established: bool,
    has_acceptable_audio: bool,
) -> InviteSuccessMediaDecision {
    match (was_established, has_acceptable_audio) {
        (_, true) => InviteSuccessMediaDecision::ApplyNegotiatedMedia,
        (true, false) => InviteSuccessMediaDecision::RetainEstablishedMedia,
        (false, false) => InviteSuccessMediaDecision::TerminateInitialDialog,
    }
}

fn take_pending_local_hold_for_rollback(
    state: &CallState,
    pending_local_hold: &mut Option<bool>,
) -> Option<bool> {
    let rejected_target_hold = pending_local_hold.take()?;
    (*state != CallState::Disconnected).then_some(rejected_target_hold)
}

fn rollback_pending_local_hold(call: &mut SipCall) -> Option<&'static str> {
    let rejected_target_hold =
        take_pending_local_hold_for_rollback(&call.state, &mut call.pending_local_hold)?;
    let restore_local_hold = !rejected_target_hold;
    if let Some(rtp) = &call.rtp_session {
        rtp.set_held(restore_local_hold);
    }
    call.local_hold = restore_local_hold;
    call.state = established_call_state(call.local_hold, call.remote_hold);
    Some(established_state_name(call.local_hold, call.remote_hold))
}

fn restore_committed_remote_media(call: &SipCall) {
    let Some(rtp) = &call.rtp_session else { return };
    rtp.set_media_permissions(false, false);
    if let Some(remote_addr) = call.negotiated_remote_rtp_addr {
        rtp.set_remote_addr(remote_addr);
    }
    rtp.set_codec(call.negotiated_codec);
    let Some(permissions) =
        local_media_permissions_for_remote_direction(call.remote_media_direction)
    else {
        return;
    };
    rtp.set_media_permissions(
        !call.local_hold && permissions.tx_enabled,
        !call.local_hold && permissions.rx_enabled,
    );
}

fn rollback_rejected_local_invite(call: &mut SipCall) -> Option<&'static str> {
    if call.state == CallState::Disconnected {
        call.pending_local_hold.take();
        return None;
    }
    restore_committed_remote_media(call);
    rollback_pending_local_hold(call)
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct InviteAuthRetryContract {
    pub(super) request_uri: String,
    pub(super) to_header: String,
    pub(super) direction: &'static str,
}

pub(super) fn invite_auth_retry_contract(
    frozen_request_uri: &str,
    remote_uri: &str,
    remote_tag: &str,
    established: bool,
    pending_local_hold: Option<bool>,
    local_hold: bool,
) -> InviteAuthRetryContract {
    let to_header = if established && !remote_tag.is_empty() {
        format!("<{remote_uri}>;tag={remote_tag}")
    } else {
        format!("<{remote_uri}>")
    };
    let direction = local_offer_direction(pending_local_hold.unwrap_or(local_hold));
    InviteAuthRetryContract {
        request_uri: frozen_request_uri.to_string(),
        to_header,
        direction,
    }
}

fn usable_contact(header: &str) -> bool {
    if super::transfer::split_sip_header_list(header).len() != 1
        || header.trim().starts_with(',')
        || header.trim().ends_with(',')
        || header.matches('<').count() != header.matches('>').count()
        || header.matches('<').count() > 1
    {
        return false;
    }
    extract_uri_from_contact(header).is_some_and(|uri| {
        super::transfer::validate_sip_uri(&uri).is_ok()
            && !uri.contains(['<', '>'])
            && uri[4..].split([';', '?']).next().is_some_and(|addr| {
                !addr.is_empty() && !addr.ends_with('@') && !addr.starts_with('@')
            })
    })
}

fn provisional_permissions(established: bool, tx: bool, rx: bool) -> (bool, bool) {
    // Initial ringback cannot authorize a microphone.
    (established && tx, rx)
}

struct FinishHoldResponse<'a> {
    engine: &'a SipEngine,
    call_id: u32,
    status: u16,
}
impl Drop for FinishHoldResponse<'_> {
    fn drop(&mut self) {
        if self.status >= 200 {
            self.engine.finish_hold_response(self.call_id, self.status);
        }
    }
}

impl SipEngine {
    // ---------- INVITE Response ----------

    pub(super) fn handle_invite_response(&self, msg: &str, status: u16, src: SocketAddr) {
        // A malformed response must not silence Timer A or drive a challenge.
        let Some((_, body)) = msg.split_once("\r\n\r\n") else {
            return;
        };
        let Some(to) = extract_single_header(msg, "To").filter(|to| !to.is_empty()) else {
            return;
        };
        let Ok(to_tag) = validated_tag(to) else {
            return;
        };
        let success = (200..300).contains(&status);
        // A response with another MIME type still completes its transaction.
        // Only a typed SDP body may negotiate or authorize media.
        let sdp = extract_single_header(msg, "Content-Type")
            .and_then(|value| value.split(';').next())
            .filter(|mime| mime.trim().eq_ignore_ascii_case("application/sdp"))
            .map(|_| body)
            .filter(|body| !body.trim().is_empty());
        if !(100..700).contains(&status)
            || (status != 100 && to_tag.is_none())
            || (success && !extract_single_header(msg, "Contact").is_some_and(usable_contact))
            || (extract_header(msg, "Content-Length").is_some()
                && extract_single_header(msg, "Content-Length")
                    .and_then(|n| n.parse::<usize>().ok())
                    != Some(body.len()))
        {
            return;
        }
        let (Some(call_id_h), Some(from)) = (
            extract_single_header(msg, "Call-ID"),
            extract_single_header(msg, "From"),
        ) else {
            return;
        };
        let from_tag = extract_tag_from_to(from);
        let response_invite_cseq = extract_single_header(msg, "CSeq").and_then(|header| {
            let mut parts = header.split_whitespace();
            let cseq = parts.next()?.parse::<u32>().ok()?;
            (parts.next()?.eq_ignore_ascii_case("INVITE") && parts.next().is_none()).then_some(cseq)
        });
        let Some(response_invite_cseq) = response_invite_cseq else {
            warn!("[SIP] Ignoring INVITE response with malformed CSeq");
            return;
        };
        let Some(response_branch) = extract_single_header(msg, "Via")
            .filter(|via| {
                via.split_whitespace().next().is_some_and(|v| {
                    v.eq_ignore_ascii_case(if super::wire::is_tls(src) {
                        "SIP/2.0/TLS"
                    } else {
                        "SIP/2.0/UDP"
                    })
                })
            })
            .and_then(|via| extract_param(via, "branch"))
        else {
            debug!("[SIP] Dropped INVITE response without a Via branch");
            return;
        };

        let response_key = InviteResponseKey {
            cseq: response_invite_cseq,
            via_branch: response_branch.to_string(),
        };
        let our_call_id = {
            let calls = self.calls.read();
            calls
                .iter()
                .find(|(_, call)| {
                    call.call_id_header == call_id_h
                        && call.local_tag == from_tag
                        && (call.connected_at.is_none()
                            || (status == 100 && to_tag.is_none())
                            || to_tag.as_deref() == Some(call.remote_tag.as_str()))
                        && !call.completed_acks.handled(response_invite_cseq)
                        && invite_response_matches(call, &response_key, src)
                })
                .map(|(id, _)| *id)
        };

        let Some(call_id) = our_call_id else {
            self.replay_completed_ack(
                msg,
                status,
                src,
                response_invite_cseq,
                &response_key.via_branch,
            );
            debug!("[SIP] Dropped unmatched INVITE response");
            return;
        };

        let _finish = FinishHoldResponse {
            engine: self,
            call_id,
            status,
        };
        {
            let mut calls = self.calls.write();
            let Some(call) = calls
                .get_mut(&call_id)
                .filter(|call| invite_response_matches(call, &response_key, src))
            else {
                return;
            };
            let Some(operation) = call.local_invite.as_mut() else {
                return;
            };
            // The first correlated response ends Calling, including 100
            // Trying and provisional responses without SDP. The overall
            // setup deadline still bounds Proceeding.
            operation.calling = None;
            if status < 200 && operation.attempt.final_response_status.is_none() {
                call.invite_provisional_received = true;
                if call.state != CallState::Disconnected
                    && operation.purpose == LocalInvitePurpose::Initial
                {
                    call.report.mark_stage(CallProgressStage::Proceeding);
                }
                if let Some(hold) = call.hold_transaction.as_mut() {
                    hold.provisional_received = true;
                }
                if let (Some(socket), Some(transaction)) = (&self.socket, call.termination.as_mut())
                {
                    transaction.start_after_provisional(socket, std::time::Instant::now());
                }
            } else if status >= 200
                && call
                    .termination
                    .as_ref()
                    .is_some_and(|tx| tx.method == "CANCEL")
            {
                call.termination = None;
            }
        }
        match status {
            100 => {
                debug!("[SIP] Call {call_id}: 100 Trying");
            }
            180 => {
                let mut state_to_emit = None;
                {
                    let mut calls = self.calls.write();
                    if let Some(call) = calls.get_mut(&call_id) {
                        if claim_invite_response(call, &response_key, src, status)
                            != InviteResponseClaim::Current
                        {
                            debug!("[SIP] Call {call_id}: ignoring stale 180 Ringing");
                            return;
                        }
                        if is_late_invite_response_for_disconnected_call(&call.state, status) {
                            debug!(
                                "[SIP] Call {call_id}: ignoring late 180 Ringing for disconnected call"
                            );
                            return;
                        }

                        if call.connected_at.is_some() {
                            call.state = established_call_state(call.local_hold, call.remote_hold);
                            state_to_emit =
                                Some(established_state_name(call.local_hold, call.remote_hold));
                        } else {
                            call.state = CallState::Ringing;
                            call.report.mark_stage(CallProgressStage::Ringing);
                            state_to_emit = Some("ringing");
                        }
                        if let Some(to) = extract_header(msg, "To") {
                            let tag = extract_tag_from_to(to);
                            if !tag.is_empty() {
                                call.remote_tag = tag;
                            }
                        }
                    }
                }
                if let Some(state) = state_to_emit {
                    self.emit_call_state(call_id, state);
                    info!("[SIP] Call {call_id}: 180 Ringing");
                }
            }
            183 => {
                let mut has_early_media = false;
                let mut state_to_emit = None;
                {
                    let mut calls = self.calls.write();
                    if let Some(call) = calls.get_mut(&call_id) {
                        if claim_invite_response(call, &response_key, src, status)
                            != InviteResponseClaim::Current
                        {
                            debug!("[SIP] Call {call_id}: ignoring stale 183 Session Progress");
                            return;
                        }
                        if is_late_invite_response_for_disconnected_call(&call.state, status) {
                            debug!(
                                "[SIP] Call {call_id}: ignoring late 183 Session Progress for disconnected call"
                            );
                            return;
                        }
                        let was_established = call.connected_at.is_some();

                        if let Some(to) = extract_header(msg, "To") {
                            let tag = extract_tag_from_to(to);
                            if !tag.is_empty() {
                                call.remote_tag = tag;
                            }
                        }
                        // SRTP opens only on a validated final answer. Never
                        // install provisional keys or reset the replay window.
                        if let Some(sdp) = sdp.filter(|body| {
                            !call.audio_security.required()
                                && call.audio_security.remote_sdp(body, true).is_some()
                        }) {
                            let remote_offered_video = sdp_has_active_video_media(sdp);
                            let remote_video_media = parse_sdp_video_media_with_preferences(sdp);
                            call.remote_offered_video = remote_offered_video;
                            let current_settings = self.get_current_settings().unwrap_or_default();
                            call.negotiated_video_codec =
                                if call.local_video_enabled && remote_offered_video {
                                    parse_sdp_video_codec_with_preferences(sdp)
                                } else {
                                    None
                                };
                            call.video_negotiated = call.negotiated_video_codec.is_some();
                            self.ensure_video_session(
                                call,
                                &current_settings,
                                remote_video_media.map(|(addr, _)| addr),
                            );
                            let offered_codecs = call
                                .local_invite
                                .as_ref()
                                .map(|operation| operation.offered_codecs.clone())
                                .unwrap_or_default();
                            if let Some((addr, codec)) = parse_sdp_media_with_preferences(
                                sdp,
                                &extract_sdp_connection(sdp),
                                &offered_codecs,
                                false,
                            ) {
                                let remote_direction =
                                    parse_sdp_direction(sdp).unwrap_or("sendrecv");
                                let offer_direction = local_offer_direction(
                                    call.pending_local_hold.unwrap_or(call.local_hold),
                                );
                                if answer_direction_is_compatible(offer_direction, remote_direction)
                                {
                                    let permissions = local_media_permissions_for_remote_direction(
                                        remote_direction,
                                    )
                                    .expect("parsed SDP direction is an RFC3264 token");
                                    info!("[SIP] Early media negotiated, codec={}", codec.name());
                                    if let Some(rtp) = &call.rtp_session {
                                        rtp.set_media_permissions(false, false);
                                        rtp.set_remote_addr(addr);
                                        rtp.set_codec(codec);
                                        let (tx, rx) = provisional_permissions(
                                            was_established,
                                            permissions.tx_enabled,
                                            permissions.rx_enabled,
                                        );
                                        rtp.set_media_permissions(tx, rx);
                                    }
                                    // Provisional SDP may temporarily gate an
                                    // established stream. Commit direction and
                                    // remote hold only for initial early media;
                                    // a failed re-INVITE must restore the last
                                    // successful dialog negotiation.
                                    if !was_established {
                                        call.negotiated_codec = codec;
                                        call.negotiated_remote_rtp_addr = Some(addr);
                                        call.remote_media_direction = remote_direction;
                                        call.remote_hold = permissions.remote_places_call_on_hold;
                                    }
                                    has_early_media = true;
                                } else {
                                    warn!(
                                            "[SIP] Call {call_id}: ignoring 183 with incompatible answer direction {remote_direction} for {offer_direction} offer"
                                        );
                                }
                            }
                        }

                        if was_established {
                            call.state = established_call_state(call.local_hold, call.remote_hold);
                            state_to_emit =
                                Some(established_state_name(call.local_hold, call.remote_hold));
                        } else {
                            call.state = if has_early_media {
                                call.report.mark_stage(CallProgressStage::EarlyMedia);
                                CallState::Early
                            } else {
                                CallState::Ringing
                            };
                            state_to_emit = Some(if has_early_media { "early" } else { "ringing" });
                        }
                    }
                }
                if let Some(state) = state_to_emit {
                    self.emit_call_state(call_id, state);
                    info!(
                        "[SIP] Call {call_id}: 183 Session Progress (early_media={has_early_media})"
                    );
                }
            }
            200..=299 => {
                let state = {
                    let mut calls = self.calls.write();
                    let Some(call) = calls.get_mut(&call_id) else {
                        return;
                    };

                    let response_claim = claim_invite_response(call, &response_key, src, status);
                    if response_claim == InviteResponseClaim::Unmatched {
                        debug!("[SIP] Call {call_id}: ignored superseded 2xx response");
                        return;
                    }

                    if is_late_invite_response_for_disconnected_call(&call.state, status) {
                        if let Some(to) = extract_header(msg, "To") {
                            let tag = extract_tag_from_to(to);
                            if !tag.is_empty() {
                                call.remote_tag = tag;
                            }
                        }
                        if let Some(contact) = extract_header(msg, "Contact") {
                            call.remote_contact = Some(contact.to_string());
                        }
                        call.remote_addr = Some(src);
                        if call.connected_at.is_none() {
                            call.route_set = super::transfer::dialog_route_set_from_response(msg);
                        }
                        self.send_invite_ack(call, msg, status, src, response_invite_cseq);
                        if call.direction == CallDirection::Outgoing && call.connected_at.is_none()
                        {
                            self.send_bye_for_confirmed_dialog(call, src);
                            debug!(
                                "[SIP] Call {call_id}: sent BYE after late 2xx response for canceled INVITE"
                            );
                        }
                        debug!(
                            "[SIP] Call {call_id}: keeping disconnected state after late 2xx response"
                        );
                        return;
                    }

                    match response_claim {
                        InviteResponseClaim::Current => {}
                        InviteResponseClaim::DuplicateFinal => {
                            self.send_invite_ack(call, msg, status, src, response_invite_cseq);
                            debug!(
                                "[SIP] Call {call_id}: ACKed duplicate 2xx response without reapplying media/state"
                            );
                            return;
                        }
                        InviteResponseClaim::Unmatched => unreachable!(
                            "unmatched INVITE responses return before dialog lifecycle handling"
                        ),
                    }

                    let was_established = call.connected_at.is_some();

                    if !was_established {
                        call.report.record_answer(CallActionSource::RemotePeer);
                    }
                    call.remote_addr = Some(src);

                    if let Some(to) = extract_header(msg, "To") {
                        let tag = extract_tag_from_to(to);
                        if !tag.is_empty() {
                            call.remote_tag = tag;
                        }
                    }
                    if let Some(contact) = extract_header(msg, "Contact") {
                        call.remote_contact = Some(contact.to_string());
                    }
                    if !was_established {
                        call.route_set = super::transfer::dialog_route_set_from_response(msg);
                    }

                    let remote_direction =
                        sdp.map(|body| parse_sdp_direction(body).unwrap_or("sendrecv"));
                    debug!(
                        "[SIP] Call {call_id}: Remote SDP direction={}",
                        remote_direction.unwrap_or("(not specified)")
                    );

                    let current_settings = self.get_current_settings().unwrap_or_default();
                    let offered_codecs = call
                        .local_invite
                        .as_ref()
                        .map(|operation| operation.offered_codecs.clone())
                        .unwrap_or_default();
                    let offer_direction =
                        local_offer_direction(call.pending_local_hold.unwrap_or(call.local_hold));
                    let negotiated_audio = sdp.and_then(|body| {
                        let checked = call.audio_security.remote_sdp(body, true)?;
                        let body = checked.codec_sdp.as_str();
                        let remote_direction = parse_sdp_direction(body).unwrap_or("sendrecv");
                        if !answer_direction_is_compatible(offer_direction, remote_direction) {
                            warn!(
                                "[SIP] Call {call_id}: incompatible 2xx answer direction {remote_direction} for {offer_direction} offer"
                            );
                            return None;
                        }
                        let permissions =
                            local_media_permissions_for_remote_direction(remote_direction)?;
                        let (addr, codec) = parse_sdp_media_with_preferences(
                            body,
                            &extract_sdp_connection(body),
                            &offered_codecs,
                            false,
                        )?;
                        call.audio_security.accept_answer(checked, call.rtp_session.as_deref())?;
                        Some((addr, codec, remote_direction, permissions))
                    });
                    let media_decision =
                        decide_invite_success_media(was_established, negotiated_audio.is_some());

                    if media_decision == InviteSuccessMediaDecision::TerminateInitialDialog {
                        // `connected_at` is the existing durable dialog marker. `Early`
                        // only proves that a 183 supplied usable media; it does not prove
                        // that an invalid final 2xx response completed the same offer/answer. Fail
                        // closed until that relationship is represented explicitly.
                        warn!(
                            "[SIP] Call {call_id}: initial 2xx response has no acceptable G.711 SDP; terminating confirmed dialog"
                        );
                        call.pending_local_hold = None;
                        self.send_invite_ack(call, msg, status, src, response_invite_cseq);
                        self.send_bye_for_confirmed_dialog(call, src);
                        if call.audio_security.required() {
                            call.media_error =
                                Some(crate::models::CallMediaError::SecureAudioNegotiationFailed);
                        }
                        call.disconnect(CallEndReason::MediaFailure, Some(status));
                        "disconnected"
                    } else {
                        if media_decision == InviteSuccessMediaDecision::RetainEstablishedMedia {
                            let _ = rollback_rejected_local_invite(call);
                        } else if let Some(target_hold) = call.pending_local_hold.take() {
                            call.local_hold = target_hold;
                            // set_held() already ran when the user pressed hold/resume.
                            // Repeating it here would reset the jitter buffer twice.
                        }

                        if media_decision == InviteSuccessMediaDecision::ApplyNegotiatedMedia {
                            if let (Some(sdp), Some((addr, codec, remote_direction, permissions))) =
                                (sdp, negotiated_audio)
                            {
                                let apply_media = |rtp: &crate::rtp::session::RtpSession| {
                                    // New endpoints must not inherit the old
                                    // offer's transmit or receive permissions.
                                    rtp.set_media_permissions(false, false);
                                    rtp.set_remote_addr(addr);
                                    rtp.set_codec(codec);
                                    rtp.set_media_permissions(
                                        permissions.tx_enabled,
                                        permissions.rx_enabled,
                                    );
                                };
                                if !was_established {
                                    call.mark_connected(permissions, apply_media);
                                } else if let Some(rtp) = &call.rtp_session {
                                    apply_media(rtp);
                                }
                                info!("[SIP] Remote media negotiated, codec: {}", codec.name());
                                call.negotiated_codec = codec;
                                call.negotiated_remote_rtp_addr = Some(addr);
                                call.remote_media_direction = remote_direction;
                                call.remote_hold = permissions.remote_places_call_on_hold;

                                // Video is applied only after audio offer/answer succeeds.
                                // An established hold re-INVITE with a legacy null connection
                                // therefore retains all existing media endpoints.
                                let remote_offered_video = sdp_has_active_video_media(sdp);
                                let remote_video_media =
                                    parse_sdp_video_media_with_preferences(sdp);
                                call.remote_offered_video = remote_offered_video;
                                call.negotiated_video_codec =
                                    if call.local_video_enabled && remote_offered_video {
                                        parse_sdp_video_codec_with_preferences(sdp)
                                    } else {
                                        None
                                    };
                                call.video_negotiated = call.negotiated_video_codec.is_some();
                                self.ensure_video_session(
                                    call,
                                    &current_settings,
                                    remote_video_media.map(|(addr, _)| addr),
                                );
                            }
                        } else if media_decision
                            == InviteSuccessMediaDecision::RetainEstablishedMedia
                        {
                            debug!(
                                "[SIP] Call {call_id}: established re-INVITE has no usable media endpoint; retaining current media"
                            );
                        }

                        call.state = established_call_state(call.local_hold, call.remote_hold);

                        self.send_invite_ack(call, msg, status, src, response_invite_cseq);
                        info!("[SIP] Call {call_id}: 2xx response - dialog established");

                        established_state_name(call.local_hold, call.remote_hold)
                    }
                };
                self.emit_call_state(call_id, state);
            }
            401 | 407 => {
                info!("[SIP] Call {call_id}: INVITE auth challenge {status}");
                let www_auth = extract_single_header(
                    msg,
                    if status == 407 {
                        "Proxy-Authenticate"
                    } else {
                        "WWW-Authenticate"
                    },
                );

                // Send ACK for the 401/407 first
                let current_transaction = {
                    let mut calls = self.calls.write();
                    if let Some(call) = calls.get_mut(&call_id) {
                        self.send_invite_ack(call, msg, status, src, response_invite_cseq);
                        invite_response_matches(call, &response_key, src)
                    } else {
                        false
                    }
                };
                if !current_transaction {
                    debug!("[SIP] Call {call_id}: ignored stale {status} auth challenge after ACK");
                    return;
                }

                if let Some(auth_header) = www_auth {
                    self.handle_invite_auth_challenge(
                        call_id,
                        &response_key,
                        status,
                        auth_header,
                        src,
                    );
                } else {
                    let mut calls = self.calls.write();
                    let state = calls.get_mut(&call_id).and_then(|call| {
                        if claim_invite_response(call, &response_key, src, status)
                            != InviteResponseClaim::Current
                        {
                            return None;
                        }
                        if call.connected_at.is_some() {
                            rollback_rejected_local_invite(call)
                        } else {
                            call.disconnect(CallEndReason::SipFailure, Some(status));
                            Some("disconnected")
                        }
                    });
                    drop(calls);
                    if let Some(state) = state {
                        self.emit_call_state(call_id, state);
                    }
                }
            }
            486 | 600 | 603 | 480 | 487 => {
                let state_to_emit = {
                    let mut calls = self.calls.write();
                    calls.get_mut(&call_id).and_then(|call| {
                        self.send_invite_ack(call, msg, status, src, response_invite_cseq);
                        if claim_invite_response(call, &response_key, src, status)
                            != InviteResponseClaim::Current
                        {
                            debug!("[SIP] Call {call_id}: ignored stale {status} response");
                            return None;
                        }
                        if call.connected_at.is_some() {
                            rollback_rejected_local_invite(call)
                        } else if call.state != CallState::Disconnected {
                            call.disconnect(CallEndReason::SipFailure, Some(status));
                            Some("disconnected")
                        } else {
                            None
                        }
                    })
                };
                if let Some(state) = state_to_emit {
                    self.emit_call_state(call_id, state);
                    info!("[SIP] Call {call_id}: {status} INVITE transaction failed");
                } else {
                    debug!("[SIP] Call {call_id}: no state change for retransmitted {status}");
                }
            }
            _ if status >= 300 => {
                warn!(
                    call_id,
                    sip_status = status,
                    "[SIP] INVITE transaction failed"
                );
                let state_to_emit = {
                    let mut calls = self.calls.write();
                    calls.get_mut(&call_id).and_then(|call| {
                        self.send_invite_ack(call, msg, status, src, response_invite_cseq);
                        if claim_invite_response(call, &response_key, src, status)
                            != InviteResponseClaim::Current
                        {
                            debug!("[SIP] Call {call_id}: ignored stale {status} response");
                            return None;
                        }
                        if call.connected_at.is_some() {
                            rollback_rejected_local_invite(call)
                        } else if call.state != CallState::Disconnected {
                            if status == 488 && call.audio_security.required() {
                                call.media_error = Some(
                                    crate::models::CallMediaError::SecureAudioNegotiationFailed,
                                );
                            }
                            call.disconnect(CallEndReason::SipFailure, Some(status));
                            Some("disconnected")
                        } else {
                            None
                        }
                    })
                };
                if let Some(state) = state_to_emit {
                    self.emit_call_state(call_id, state);
                }
            }
            _ => {
                debug!("[SIP] Call {call_id}: unhandled status {status}");
            }
        }
    }

    fn handle_invite_auth_challenge(
        &self,
        call_id: u32,
        response_key: &InviteResponseKey,
        response_status: u16,
        www_auth: &str,
        src: SocketAddr,
    ) {
        let Some(socket) = &self.socket else { return };
        let current_settings = self.get_current_settings().unwrap_or_default();
        let rport = self.via_rport_param();
        let advertise_telephone_event = should_advertise_telephone_event(&current_settings);

        let mut calls = self.calls.write();
        let Some(call) = calls.get_mut(&call_id) else {
            return;
        };
        match claim_invite_response(call, response_key, src, response_status) {
            InviteResponseClaim::Current => {}
            InviteResponseClaim::DuplicateFinal => {
                debug!("[SIP] Ignoring duplicate INVITE auth challenge");
                return;
            }
            InviteResponseClaim::Unmatched => {
                debug!("[SIP] Ignoring superseded INVITE auth challenge");
                return;
            }
        }

        if call.state == CallState::Disconnected {
            debug!("[SIP] Ignoring INVITE auth challenge for disconnected call {call_id}");
            return;
        }
        let Some(operation) = call.local_invite.as_mut() else {
            return;
        };
        if operation.auth_attempts >= 2 {
            warn!("[SIP] INVITE authentication retry limit reached for call {call_id}");
            let established = call.connected_at.is_some();
            let state = if established {
                rollback_rejected_local_invite(call)
            } else {
                call.report.record_end_source(CallActionSource::Application);
                call.disconnect(CallEndReason::SipFailure, Some(response_status));
                Some("disconnected")
            };
            drop(calls);
            if let Some(state) = state {
                self.emit_call_state(call_id, state);
            }
            return;
        }
        operation.auth_attempts += 1;
        let challenged_request_uri = operation.attempt.identity.request_uri.clone();
        let challenged_destination = operation.attempt.identity.destination;
        let route_headers = operation.attempt.identity.route_headers.clone();
        let offer_codecs = if operation.offered_codecs.is_empty() {
            effective_offer_codecs(&current_settings)
        } else {
            operation.offered_codecs.clone()
        };
        let previous_local_invite = call.local_invite.clone();

        let established = call.connected_at.is_some();
        let registrations = self.registered_accounts.read();
        let account = registrations
            .get(&call.account_id)
            .filter(|ctx| ctx.authorizes_dialog(&call.registration_id, challenged_destination))
            .filter(|_| {
                !call.audio_security.required() || super::wire::is_tls(challenged_destination)
            })
            .map(|ctx| &ctx.account);
        let Some(account) = account else {
            drop(registrations);
            let state = if established {
                rollback_rejected_local_invite(call)
            } else {
                call.report.record_end_source(CallActionSource::Application);
                call.disconnect(CallEndReason::SipFailure, Some(response_status));
                Some("disconnected")
            };
            drop(calls);
            if let Some(state) = state {
                self.emit_call_state(call_id, state);
            }
            return;
        };

        let auth_user = if account.auth_id.is_empty() {
            &account.username
        } else {
            &account.auth_id
        };
        if established {
            // A provisional answer may have temporarily changed negotiated
            // permissions. Authentication restarts the INVITE transaction
            // from the last committed dialog media state.
            restore_committed_remote_media(call);
        } else {
            if let Some(rtp) = &call.rtp_session {
                rtp.set_media_permissions(false, false);
            }
            call.negotiated_remote_rtp_addr = None;
            call.remote_tag.clear();
            call.remote_hold = false;
            call.remote_media_direction = "sendrecv";
            call.state = CallState::Dialing;
        }
        let retry_contract = invite_auth_retry_contract(
            &challenged_request_uri,
            &call.remote_uri,
            &call.remote_tag,
            established,
            call.pending_local_hold,
            call.local_hold,
        );

        let auth_response = compute_digest_auth(
            www_auth,
            auth_user,
            &account.password,
            "INVITE",
            &retry_contract.request_uri,
        );
        let Some(auth_line) = auth_response else {
            drop(registrations);
            let state = if established {
                rollback_rejected_local_invite(call)
            } else {
                call.report.record_end_source(CallActionSource::Application);
                call.disconnect(CallEndReason::SipFailure, Some(response_status));
                Some("disconnected")
            };
            drop(calls);
            if let Some(state) = state {
                self.emit_call_state(call_id, state);
            }
            return;
        };

        call.local_cseq += 1;
        let cseq = call.local_cseq;
        let branch = generate_branch();

        let (ip, port) = self.signaling_contact(challenged_destination);
        let rtp_port = call
            .rtp_session
            .as_ref()
            .map(|r| r.local_port())
            .unwrap_or(0);

        // Authentication retries carry the same SDP offer, so the origin
        // session version remains unchanged.
        let session_id = call.sdp_session_id;
        let session_ver = call.sdp_session_ver;
        let video_mline = if call.local_video_enabled {
            if let Some(video) = &call.video_rtp_session {
                Some(build_active_video_mline(
                    &current_settings,
                    video.local_port(),
                    retry_contract.direction,
                ))
            } else {
                build_rejected_video_mline(&current_settings)
            }
        } else {
            None
        };

        let sdp = build_sdp_ex(
            &call.audio_security,
            &ip,
            rtp_port,
            &offer_codecs,
            retry_contract.direction,
            session_id,
            session_ver,
            advertise_telephone_event,
            video_mline.as_deref(),
        );
        let sdp = sdp.as_str();

        let request_uri = retry_contract.request_uri;
        let to_header = retry_contract.to_header;
        let local_tag = call.local_tag.clone();
        let call_id_hdr = call.call_id_header.clone();
        let local_user = call.local_user.clone();
        let local_domain = call.local_domain.clone();
        let display = account.display_name.clone();
        let dest = challenged_destination;
        let operation = call
            .local_invite
            .as_mut()
            .expect("validated local INVITE operation");
        operation.offered_codecs = offer_codecs;
        operation.replace_attempt(
            cseq,
            branch.clone(),
            request_uri.clone(),
            challenged_destination,
        );
        call.invite_provisional_received = false;

        let authorization_header = if response_status == 407 {
            "Proxy-Authorization"
        } else {
            "Authorization"
        };
        let mut msg = format!(
            "INVITE {request_uri} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
             Max-Forwards: 70\r\n\
             {route_headers}\
             From: \"{display}\" <sip:{local_user}@{local_domain}>;tag={local_tag}\r\n\
             To: {to_header}\r\n\
             Call-ID: {call_id_hdr}\r\n\
             CSeq: {cseq} INVITE\r\n\
             Contact: <sip:{local_user}@{ip}:{port}>\r\n\
             {authorization_header}: {auth_line}\r\n\
             Allow: INVITE, ACK, CANCEL, BYE, MESSAGE, OPTIONS\r\n\
             Content-Type: application/sdp\r\n\
             User-Agent: Calltrix/0.1.0\r\n\
             Content-Length: {sdp_len}\r\n\r\n{sdp}",
            sdp_len = sdp.len(),
        );

        // Keep this nonblocking send and the attempt replacement under the
        // same lock. A racing CANCEL must never target an unsent attempt.
        let now = std::time::Instant::now();
        let send_result = if operation.purpose == LocalInvitePurpose::Initial {
            operation.send_initial(socket, msg, now)
        } else {
            let result =
                ensure_complete_datagram_send(socket.try_send_to(msg.as_bytes(), dest), msg.len());
            if let (Ok(_), Some(transaction)) = (&result, call.hold_transaction.as_mut()) {
                transaction.restart(msg, dest, now);
            } else {
                zeroize::Zeroize::zeroize(&mut msg);
            }
            result
        };
        drop(registrations);
        if let Err(error) = send_result {
            warn!("[SIP] Failed to send authenticated INVITE for call {call_id}: {error}");
            call.local_invite = previous_local_invite;
            let mut media = None;
            let state = if established {
                rollback_rejected_local_invite(call)
            } else {
                call.setup_deadline = None;
                media = Some(call.detach_ended_media(CallEndReason::TransportFailure, None));
                Some("disconnected")
            };
            drop(calls);
            if let Some(state) = state {
                self.emit_call_state(call_id, state);
            }
            if let Some(media) = media {
                media.stop();
            }
            return;
        }
        drop(calls);
        info!("[SIP] Re-sending INVITE with auth for call {call_id} (session_ver={session_ver})");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        claim_invite_operation_response, take_pending_local_hold_for_rollback, InviteResponseClaim,
        InviteResponseKey,
    };
    use crate::models::CallState;
    use crate::rtp::codec::CodecType;
    use crate::sip::types::{LocalInviteOperation, LocalInvitePurpose};

    #[test]
    fn accepts_one_contact_with_a_quoted_display_name() {
        assert!(super::usable_contact(
            "\"Doe, Jane\" <sip:jane@example.invalid>"
        ));
        assert!(!super::usable_contact(
            "<sip:alice@example.invalid>, <sip:bob@example.invalid>"
        ));
        assert!(!super::usable_contact("sip:"));
        assert!(!super::usable_contact("*"));
    }

    #[test]
    fn provisional_audio_never_opens_an_initial_microphone() {
        for tx in [false, true] {
            for rx in [false, true] {
                assert_eq!(super::provisional_permissions(false, tx, rx), (false, rx));
                assert_eq!(super::provisional_permissions(true, tx, rx), (tx, rx));
            }
        }
    }

    #[test]
    fn non_200_success_is_claimed_once_and_stale_or_mixed_identity_is_rejected() {
        let mut operation = LocalInviteOperation::new(
            LocalInvitePurpose::Reinvite,
            vec![CodecType::PCMU],
            42,
            "z9hG4bK-reinvite".to_string(),
            "sip:callee@192.0.2.10:5060".to_string(),
            "192.0.2.10:5060".parse().unwrap(),
        );
        let key = InviteResponseKey {
            cseq: 42,
            via_branch: "z9hG4bK-reinvite".to_string(),
        };
        let stale_cseq = InviteResponseKey {
            cseq: 41,
            via_branch: "z9hG4bK-reinvite".to_string(),
        };
        let mixed_branch = InviteResponseKey {
            cseq: 42,
            via_branch: "z9hG4bK-superseded".to_string(),
        };
        let source = "192.0.2.10:5090".parse().unwrap();

        assert_eq!(
            claim_invite_operation_response(&mut operation, &stale_cseq, source, 202),
            InviteResponseClaim::Unmatched
        );
        assert_eq!(
            claim_invite_operation_response(&mut operation, &mixed_branch, source, 202),
            InviteResponseClaim::Unmatched
        );
        assert_eq!(operation.attempt.final_response_status, None);

        assert_eq!(
            claim_invite_operation_response(&mut operation, &key, source, 202),
            InviteResponseClaim::Current
        );
        assert!(!operation.is_pending_reinvite());
        assert_eq!(
            claim_invite_operation_response(&mut operation, &key, source, 202),
            InviteResponseClaim::DuplicateFinal
        );
        assert_eq!(operation.attempt.final_response_status, Some(202));
    }

    #[test]
    fn terminal_call_discards_stale_hold_rollback_without_restoring_state() {
        let mut terminal_pending = Some(true);
        assert_eq!(
            take_pending_local_hold_for_rollback(&CallState::Disconnected, &mut terminal_pending,),
            None
        );
        assert_eq!(terminal_pending, None);

        let mut active_pending = Some(false);
        assert_eq!(
            take_pending_local_hold_for_rollback(&CallState::Connected, &mut active_pending),
            Some(false)
        );
        assert_eq!(active_pending, None);
    }
}
