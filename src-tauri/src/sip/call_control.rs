use std::io;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tracing::{debug, error, info, warn};

use crate::models::{
    Account, AnswerAudioPreferences, AppSettings, CallActionSource, CallDirection, CallEndReason,
    CallProgressStage, CallState, CallStateEvent,
};
use crate::rtp::codec::CodecType;
use crate::rtp::session::{RtpSession, RtpSessionConfig};
use crate::rtp::video_session::{VideoRtpSession, VideoRtpSessionConfig};

use super::logging::mask_phone;
use super::parsing::{extract_sdp_connection, extract_uri_from_contact};
use super::sdp::{
    build_active_video_mline, build_rejected_video_mline, build_sdp_ex, effective_offer_codecs,
    local_offer_direction, negotiate_incoming_audio_offer, parse_sdp_video_codec_with_preferences,
    parse_sdp_video_media_with_preferences, preferred_audio_codecs, sdp_has_active_video_media,
    should_advertise_telephone_event,
};
use super::state::{push_bounded_call_event, try_send_sip_event};
use super::transaction::{build_invite_not_acceptable_response, generate_branch, generate_tag};
use super::transfer::apply_pickup_feature_code;
use super::types::{
    claim_ringing_state, complete_connecting_state, established_call_state, established_state_name,
    CachedInviteResponse, LocalInviteOperation, LocalInvitePurpose, SipCall, TlsAnswerMedia,
};
use super::validation::{normalize_dial_target, validate_account};
use super::USER_AGENT;
use super::{SipEngine, SipEvent};

const OUTGOING_CALL_SETUP_TIMEOUT: Duration = Duration::from_secs(64);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EndCallRequest {
    Decline(CallActionSource),
    Hangup(CallActionSource),
}

pub(super) fn ensure_complete_datagram_send(
    result: io::Result<usize>,
    expected_len: usize,
) -> io::Result<()> {
    match result {
        Ok(sent) if sent == expected_len => Ok(()),
        Ok(sent) => Err(io::Error::new(
            io::ErrorKind::WriteZero,
            format!("short UDP datagram send: {sent} of {expected_len} bytes"),
        )),
        Err(error) => Err(error),
    }
}

fn complete_answer_transaction_after_send(
    state: &mut CallState,
    connected_state: CallState,
    send_result: io::Result<usize>,
    expected_len: usize,
) -> io::Result<()> {
    match ensure_complete_datagram_send(send_result, expected_len) {
        Ok(()) => {
            if complete_connecting_state(state, connected_state) {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "incoming answer transaction is no longer connecting",
                ))
            }
        }
        Err(error) => {
            let restored = complete_connecting_state(state, CallState::Ringing);
            debug_assert!(restored, "call state changed while answer lock was held");
            Err(error)
        }
    }
}

impl SipCall {
    // Initial requests have no To tag. Preserve both received addresses and
    // their parameters even if the PBX routed a DID to a registered Contact.
    fn incoming_response_identity(&self) -> (String, String) {
        let from = self.incoming_from.clone().unwrap_or_else(|| {
            if self.remote_tag.is_empty() {
                format!("<{}>", self.remote_uri)
            } else {
                format!("<{}>;tag={}", self.remote_uri, self.remote_tag)
            }
        });
        let to = self
            .incoming_to
            .clone()
            .unwrap_or_else(|| format!("<sip:{}@{}>", self.local_user, self.local_domain));
        (from, to)
    }

    /// Called under the dialog lock after the ACK has matched and removed
    /// pending_answer. A duplicate or late ACK must never reopen media.
    pub(super) fn activate_tls_answer_on_ack(&mut self) {
        if self.pending_answer.is_some()
            || !self.remote_addr.is_some_and(super::wire::is_stream)
            || !matches!(self.state, CallState::Connected | CallState::OnHold)
        {
            return;
        }
        let Some(media) = self.tls_answer_media.take() else {
            return;
        };
        let Some(rtp) = &self.rtp_session else { return };
        match media {
            TlsAnswerMedia::Initial(permissions) => {
                rtp.activate_incoming_media(permissions.tx_enabled, permissions.rx_enabled);
            }
            TlsAnswerMedia::Reinvite(offer) => {
                // Both directions have been closed since we queued the 2xx.
                // The negotiated destination must be in place before opening
                // either path. An answer sent while locally held was inactive.
                rtp.set_remote_addr(offer.remote_addr);
                rtp.set_codec(offer.codec);
                rtp.set_media_permissions(
                    !self.local_hold && offer.local_media_permissions.tx_enabled,
                    !self.local_hold && offer.local_media_permissions.rx_enabled,
                );
            }
        }
    }

    fn incoming_answer_completed(&self) -> Result<bool, String> {
        if self.direction != CallDirection::Incoming {
            return Err(format!("Call {} is not incoming", self.call_id));
        }
        match self.state {
            CallState::Connected | CallState::OnHold => Ok(true),
            CallState::Ringing => Ok(false),
            CallState::Connecting => Err(format!(
                "Call {} answer is already in progress",
                self.call_id
            )),
            _ => Err(format!("Call {} is not ringing", self.call_id)),
        }
    }
}

fn emit_call_state_for_locked_call(engine: &SipEngine, call: &SipCall, state: &str) {
    debug!(
        "[SIP] EMIT ordered call-state: call_id={}, state={state}",
        call.call_id
    );
    let event = CallStateEvent {
        call_id: call.call_id,
        state: state.to_string(),
        media_security: call.media_security(),
        media_error: call.media_error,
        local_video_enabled: Some(call.local_video_enabled),
        remote_offered_video: Some(call.remote_offered_video),
        video_negotiated: Some(call.video_negotiated),
    };
    push_bounded_call_event(&engine.pending_events, event);
    try_send_sip_event(
        &engine.event_tx,
        SipEvent::CallState {
            call_id: call.call_id,
            state: state.to_string(),
            media_security: call.media_security(),
            media_error: call.media_error,
            completed_history: call.completed_history().map(Box::new),
            local_video_enabled: Some(call.local_video_enabled),
            remote_offered_video: Some(call.remote_offered_video),
            video_negotiated: Some(call.video_negotiated),
        },
    );
}

// Cancellation at the device-open await must release the answer claim.
// A concurrent CANCEL or local hangup already ended the call and wins.
struct AnswerClaim<'a> {
    engine: &'a SipEngine,
    call_id: u32,
    armed: bool,
}

impl Drop for AnswerClaim<'_> {
    fn drop(&mut self) {
        if self.armed {
            if let Some(call) = self.engine.calls.write().get_mut(&self.call_id) {
                if complete_connecting_state(&mut call.state, CallState::Ringing) {
                    call.answer_cancel = None;
                    emit_call_state_for_locked_call(self.engine, call, "ringing");
                }
            }
        }
    }
}

impl SipEngine {
    // ---------- Outgoing Call ----------

    pub async fn make_call(
        &self,
        number: &str,
        account: &Account,
        settings: &AppSettings,
        enable_video: bool,
    ) -> Result<u32, String> {
        // The settings object may have been edited after the last successful
        // REGISTER. Authorize the call against the exact runtime binding
        // snapshot before allocating call capacity, RTP, or any other media.
        let (registration_id, resolved) =
            self.ensure_account_registered_with_current_configuration(account)?;
        self.ensure_call_capacity()?;
        let _media_setup_guard = self.begin_call_media_setup()?;
        if settings.single_call_mode && self.has_call_media_ownership() {
            return Err("Single-call mode does not allow another active call".to_string());
        }
        validate_account(account)?;
        let audio_security =
            super::sdes::AudioSecurity::outgoing(&account.srtp, super::wire::is_tls(resolved))
                .ok_or("Cannot establish secure media on this SIP transport")?;
        if audio_security.required() && enable_video {
            return Err("SRTP is currently available for audio only".into());
        }
        let number = normalize_dial_target(number)?;
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };

        let call_id = self.next_call_id.fetch_add(1, Ordering::SeqCst);
        let call_id_header = format!("{}@{}", uuid::Uuid::new_v4(), self.local_ip);
        let local_tag = generate_tag();
        let branch = generate_branch();

        let domain = if account.domain.is_empty() {
            &account.server
        } else {
            &account.domain
        };
        let offered_codecs = effective_offer_codecs(settings);
        let selected_codec = offered_codecs.first().copied().unwrap_or(CodecType::PCMU);
        let mut local_video_enabled = enable_video;

        // RTP session
        let (ip, port) = self.signaling_contact(resolved);
        let rtp_config = RtpSessionConfig {
            require_srtp: audio_security.required(),
            answer_audio: None,
            on_remote_media_started: Some({
                let events = self.event_tx.clone();
                Arc::new(move || {
                    let _ = events.try_send(super::SipEvent::RemoteMediaStarted { call_id });
                })
            }),
            local_ip: ip.clone(),
            remote_addr: None,
            codec: selected_codec,
            call_id,
            volume_output: settings.volume_output,
            volume_input: settings.volume_input,
            mic_amplification: settings.mic_amplification,
            input_device_id: if settings.audio_input_device.is_empty() {
                None
            } else {
                Some(settings.audio_input_device.clone())
            },
            output_device_id: if settings.audio_output_device.is_empty() {
                None
            } else {
                Some(settings.audio_output_device.clone())
            },
            port_min: settings.rtp_port_min,
            port_max: settings.rtp_port_max,
        };

        self.notify_media_claimed();
        let rtp_session = RtpSession::start(rtp_config)
            .await
            .map_err(|e| format!("RTP start failed: {e}"))?;
        let rtp_port = rtp_session.local_port();

        info!(
            "[SIP] Making call {call_id} to {}, RTP port {rtp_port}",
            mask_phone(&number)
        );

        let dialed_number = normalize_dial_target(&apply_pickup_feature_code(&number, settings))?;

        let remote_uri = format!("sip:{dialed_number}@{domain}");

        // RFC 3264: session-id is constant, session-version increments on each SDP change
        let sdp_session_id = rand::random::<u32>();
        let sdp_session_ver: u32 = 1;

        // Build video m= line: active if video enabled, otherwise rejected
        let video_mline = if enable_video {
            // Start video session early so we know the port to advertise in SDP
            let video_cfg = VideoRtpSessionConfig {
                local_ip: ip.clone(),
                remote_addr: None,
                call_id,
                codec: None,
                bitrate_kbps: settings.video_bitrate,
                port_min: settings.rtp_port_min,
                port_max: settings.rtp_port_max,
            };
            match VideoRtpSession::start(video_cfg) {
                Ok(video_session) => {
                    let vport = video_session.local_port();
                    // We'll store the session later when inserting the SipCall
                    // For now just get the mline built.
                    // Store in a temp variable to move into the SipCall struct.
                    Some((
                        build_active_video_mline(settings, vport, "sendrecv"),
                        Some(video_session),
                    ))
                }
                Err(err) => {
                    warn!("[SIP] Could not start video RTP for call {call_id}: {err}");
                    local_video_enabled = false;
                    Some((
                        build_rejected_video_mline(settings).unwrap_or_default(),
                        None,
                    ))
                }
            }
        } else {
            None
        };

        let video_mline_sdp = video_mline.as_ref().map(|(mline, _)| mline.clone());
        let early_video_session = video_mline.and_then(|(_, session)| session);

        let build_invite = |ip: &str, port: u16| {
            let sdp = build_sdp_ex(
                &audio_security,
                ip,
                rtp_port,
                &offered_codecs,
                "sendrecv",
                sdp_session_id,
                sdp_session_ver,
                should_advertise_telephone_event(settings),
                video_mline_sdp.as_deref(),
            );
            let sdp = sdp.as_str();

            format!(
                "INVITE {remote_uri} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
             Max-Forwards: 70\r\n\
             From: \"{display}\" <sip:{user}@{domain}>;tag={local_tag}\r\n\
             To: <{remote_uri}>\r\n\
             Call-ID: {call_id_header}\r\n\
             CSeq: 1 INVITE\r\n\
             Contact: <sip:{user}@{ip}:{port}>\r\n\
             Allow: INVITE, ACK, CANCEL, BYE, MESSAGE, OPTIONS\r\n\
             Content-Type: application/sdp\r\n\
             User-Agent: {USER_AGENT}\r\n\
             Content-Length: {sdp_len}\r\n\r\n{sdp}",
                display = account.display_name,
                user = account.username,
                sdp_len = sdp.len(),
                rport = self.via_rport_param(),
            )
        };

        let mut invite = build_invite(&ip, port);
        let registered = resolved;
        let resolved = self
            .initial_request_destination(account, &registration_id, registered, invite.len())
            .await?;
        if resolved != registered {
            // On a multihomed host the selected stream may use another
            // interface. Advertise it in SDP from the very first offer.
            let (stream_ip, stream_port) = self.signaling_contact(resolved);
            invite = build_invite(&stream_ip, stream_port);
        }
        let now = crate::timestamps::now();
        let local_invite = LocalInviteOperation::new(
            LocalInvitePurpose::Initial,
            offered_codecs.clone(),
            1,
            branch,
            remote_uri.clone(),
            resolved,
        );
        let sip_call = SipCall {
            call_id,
            report: super::call_report::CallReportTrace::new(Instant::now()),
            direction: CallDirection::Outgoing,
            remote_uri,
            remote_name: String::new(),
            remote_number: dialed_number.clone(),
            remote_tag: String::new(),
            local_tag,
            call_id_header,
            local_cseq: 1,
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
            pending_local_hold: None,
            local_invite: Some(local_invite),
            hold_transaction: None,
            termination: None,
            invite_provisional_received: false,
            terminal_retention_until: None,
            history_id: uuid::Uuid::new_v4().to_string(),
            confirmed_dialog_termination_sent: false,
            sdp_session_id,
            sdp_session_ver,
            state: CallState::Dialing,
            setup_deadline: Some(Instant::now() + OUTGOING_CALL_SETUP_TIMEOUT),
            setup_timeout_response: None,
            rtp_session: Some(rtp_session),
            video_rtp_session: early_video_session,
            recording: None,
            started_at: Some(now),
            connected_at: None,
            history_recorded: false,
            account_id: account.id.clone(),
            registration_id,
            incoming_invite_branch: None,
            local_user: account.username.clone(),
            local_domain: domain.to_string(),
            remote_contact: None,
            route_set: Vec::new(),
            pending_refer: None,
            refer_subscriptions_started: 0,
            last_remote_refer_notify_cseq: None,
            incoming_via: None,
            incoming_from: None,
            incoming_to: None,
            incoming_sdp: None,
            audio_security,
            media_error: None,
            remote_addr: Some(resolved),
            negotiated_remote_rtp_addr: None,
            negotiated_codec: selected_codec,
            local_video_enabled,
            remote_offered_video: false,
            video_negotiated: false,
            negotiated_video_codec: None,
        };

        // Publish dialing, send once and arm the timer as one operation.
        // A concurrent hangup cannot slip between publication and this send.
        let mut calls = self.calls.write();
        // Device startup yielded. Recheck the original binding under the
        // same lock order used for challenges and pin it through the send.
        let registrations = self.registered_accounts.read();
        if !registrations
            .get(&account.id)
            .is_some_and(|context| context.authorizes_dialog(&sip_call.registration_id, resolved))
        {
            zeroize::Zeroize::zeroize(&mut invite);
            drop(registrations);
            drop(calls);
            return Err(super::registration::CURRENT_ACCOUNT_NOT_REGISTERED_ERROR.to_string());
        }
        let call = calls.entry(call_id).insert_entry(sip_call).into_mut();
        emit_call_state_for_locked_call(self, call, "dialing");
        let operation = call.local_invite.as_mut().expect("new outgoing INVITE");
        let sent = operation.send_initial(socket, invite, Instant::now());
        drop(registrations);
        if let Err(e) = sent {
            call.setup_deadline = None;
            let media = call.detach_ended_media(CallEndReason::TransportFailure, None);
            emit_call_state_for_locked_call(self, call, "disconnected");
            drop(calls);
            media.stop();
            error!("[SIP] Failed to send INVITE: {e}");
            return Err(format!("Send INVITE failed: {e}"));
        }
        drop(calls);
        info!("[SIP] INVITE sent for call {call_id}");
        Ok(call_id)
    }

    /// Services initial call setup from the shared SIP receive loop. A single
    /// bounded sweeper avoids one sleeper task per call and keeps timeout,
    /// signaling, media cleanup, and terminal events in one lifecycle path.
    pub(super) fn service_call_setups(&self, now: Instant) {
        let ip = self.contact_ip();
        let port = self.local_port();
        let rport = self.via_rport_param();
        let mut packets = Vec::new();
        let mut ended_calls = Vec::new();

        {
            let mut calls = self.calls.write();
            for call in calls.values_mut() {
                call.completed_acks.expire(now);
                let Some(deadline) = call.setup_deadline else {
                    continue;
                };
                // Opening devices may outlive the original ring deadline. Keep
                // the claim intact, but let a rollback expire on the next pass.
                if call.direction == CallDirection::Incoming && call.state == CallState::Connecting
                {
                    continue;
                }

                let is_waiting = match call.direction {
                    CallDirection::Outgoing => {
                        matches!(
                            call.state,
                            CallState::Dialing | CallState::Ringing | CallState::Early
                        )
                    }
                    CallDirection::Incoming => call.state == CallState::Ringing,
                };
                if !is_waiting {
                    call.setup_deadline = None;
                    continue;
                }

                let reason = if now >= deadline {
                    CallEndReason::SetupTimeout
                } else if call.direction == CallDirection::Outgoing {
                    let Some(reason) = call.local_invite.as_mut().and_then(|operation| {
                        operation.service_initial_invite(self.socket.as_deref(), now)
                    }) else {
                        continue;
                    };
                    reason
                } else {
                    continue;
                };
                call.setup_deadline = None;
                match call.direction {
                    CallDirection::Outgoing => {
                        if let Some(attempt) = call
                            .local_invite
                            .as_ref()
                            .and_then(LocalInviteOperation::initial_cancel_attempt)
                        {
                            let cancel = format!(
                                "CANCEL {request_uri} SIP/2.0\r\n\
                                 Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
                                 Max-Forwards: 70\r\n\
                                 From: <sip:{user}@{domain}>;tag={local_tag}\r\n\
                                 To: <{remote_uri}>\r\n\
                                 Call-ID: {call_id_h}\r\n\
                                 CSeq: {cseq} CANCEL\r\n\
                                 User-Agent: {USER_AGENT}\r\n\
                                 Content-Length: 0\r\n\r\n",
                                request_uri = attempt.request_uri,
                                remote_uri = call.remote_uri,
                                branch = attempt.via_branch,
                                user = call.local_user,
                                domain = call.local_domain,
                                local_tag = call.local_tag,
                                call_id_h = call.call_id_header,
                                cseq = attempt.cseq,
                            );
                            let transaction = super::transaction::NonInviteTransaction::new(
                                cancel,
                                attempt.destination,
                                "CANCEL",
                                attempt.cseq,
                                attempt.via_branch.clone(),
                                now,
                                !call.invite_provisional_received,
                            );
                            if call.invite_provisional_received {
                                if let Some(socket) = &self.socket {
                                    transaction.send(socket);
                                }
                            }
                            call.termination = Some(transaction);
                        }
                    }
                    CallDirection::Incoming => {
                        if let Some(dest) = call.remote_addr {
                            if let Some(response) = call.setup_timeout_response.clone() {
                                call.cache_initial_rejection(response.clone(), dest, now);
                                packets.push((response, dest));
                            }
                        }
                    }
                }

                let media = call.detach_ended_media(reason, None);
                call.terminal_retention_until = Some(now + Duration::from_secs(64));
                ended_calls.push((call.call_id, media));
            }
        }

        if let Some(socket) = &self.socket {
            for (packet, destination) in packets {
                let _ = socket.try_send_to(packet.as_bytes(), destination);
            }
        }
        for (call_id, media) in ended_calls {
            self.emit_call_state(call_id, "disconnected");
            media.stop();
            info!("[SIP] Call setup ended");
        }
    }

    // ---------- Answer Incoming Call ----------

    /// A completed answer needs no changes to the application's audio owners.
    /// The answer itself rechecks the same state while claiming the INVITE.
    pub(crate) fn incoming_answer_completed(&self, call_id: u32) -> Result<bool, String> {
        self.calls
            .read()
            .get(&call_id)
            .ok_or_else(|| format!("Call {call_id} not found"))?
            .incoming_answer_completed()
    }

    pub async fn answer_call(
        &self,
        call_id: u32,
        settings: &AppSettings,
        enable_video: bool,
        source: CallActionSource,
        audio: AnswerAudioPreferences,
    ) -> Result<(), String> {
        // Claim the ringing transaction before opening audio devices. CANCEL,
        // forwarding, and a competing answer can now observe Connecting and
        // cannot send a second final response for the same INVITE.
        let (
            incoming_sdp,
            require_srtp,
            remote_addr,
            incoming_via,
            call_id_hdr,
            local_tag,
            local_user,
            (from_hdr, to_hdr),
            invite_cseq,
            local_video_enabled,
            socket,
            _media_setup_guard,
            cancelled,
        ) = {
            let mut calls = self.calls.write();
            let other_call_owns_audio = settings.single_call_mode
                && calls
                    .values()
                    .any(|call| call.call_id != call_id && call.owns_call_media());
            let call = calls
                .get_mut(&call_id)
                .ok_or_else(|| format!("Call {call_id} not found"))?;
            if call.incoming_answer_completed()? {
                return Ok(());
            }
            if other_call_owns_audio {
                return Err("Single-call mode does not allow another active call".to_string());
            }
            let remote_addr = call.remote_addr.ok_or("No remote address")?;
            if call.audio_security.required() && !super::wire::is_tls(remote_addr) {
                return Err("Secure media requires SIP TLS".into());
            }
            let socket = self.socket.as_ref().ok_or("SIP socket not available")?;
            let media_setup_guard = self.begin_call_media_setup()?;
            let claimed = claim_ringing_state(&mut call.state);
            debug_assert!(claimed, "ringing state was validated under the call lock");
            let (cancel, cancelled) = tokio::sync::oneshot::channel();
            call.answer_cancel = Some(cancel);
            call.report.record_answer(source);
            let local_video_enabled =
                enable_video && call.remote_offered_video && !call.audio_security.required();
            emit_call_state_for_locked_call(self, call, "connecting");
            (
                call.incoming_sdp.clone().unwrap_or_default(),
                call.audio_security.required(),
                remote_addr,
                call.incoming_via.clone().unwrap_or_default(),
                call.call_id_header.clone(),
                call.local_tag.clone(),
                call.local_user.clone(),
                call.incoming_response_identity(),
                call.incoming_invite_cseq,
                local_video_enabled,
                socket,
                media_setup_guard,
                cancelled,
            )
        };

        let remote_offered_video = sdp_has_active_video_media(&incoming_sdp);
        let remote_video_media = parse_sdp_video_media_with_preferences(&incoming_sdp);
        let negotiated_video_codec = if local_video_enabled && remote_offered_video {
            parse_sdp_video_codec_with_preferences(&incoming_sdp)
        } else {
            None
        };

        let remote_ip = extract_sdp_connection(&incoming_sdp);
        let preferred_codecs = preferred_audio_codecs(settings);
        let remote_offer = negotiate_incoming_audio_offer(
            &incoming_sdp,
            &remote_ip,
            &preferred_codecs,
            settings.force_codec,
        );
        let Some(remote_offer) = remote_offer else {
            let response = build_invite_not_acceptable_response(
                &incoming_via,
                &from_hdr,
                &to_hdr,
                &local_tag,
                &call_id_hdr,
                invite_cseq,
            );
            let should_reject = {
                let mut calls = self.calls.write();
                match calls.get_mut(&call_id) {
                    Some(call) => {
                        if call.state == CallState::Connecting {
                            call.disconnect(CallEndReason::MediaFailure, None);
                            call.cache_initial_rejection(
                                response.clone(),
                                remote_addr,
                                Instant::now(),
                            );
                            emit_call_state_for_locked_call(self, call, "disconnected");
                            true
                        } else {
                            false
                        }
                    }
                    None => false,
                }
            };
            if !should_reject {
                return Err(format!("Call {call_id} is no longer awaiting answer"));
            }

            if let Err(error) = socket.try_send_to(response.as_bytes(), remote_addr) {
                error!("[SIP] Failed to send 488 for call {call_id}: {error}");
            }
            warn!("[SIP] Rejected call {call_id}: no acceptable G.711 audio media");
            return Err("Remote SDP has no acceptable G.711 audio media".to_string());
        };
        let remote_rtp_addr = remote_offer.remote_addr;
        let codec = remote_offer.codec;
        let media_permissions = remote_offer.local_media_permissions;
        let (ip, port) = self.signaling_contact(remote_addr);

        // Start RTP
        let rtp_config = RtpSessionConfig {
            require_srtp,
            answer_audio: Some(audio),
            on_remote_media_started: Some({
                let events = self.event_tx.clone();
                Arc::new(move || {
                    let _ = events.try_send(super::SipEvent::RemoteMediaStarted { call_id });
                })
            }),
            local_ip: ip.clone(),
            remote_addr: Some(remote_rtp_addr),
            codec,
            call_id,
            volume_output: settings.volume_output,
            volume_input: settings.volume_input,
            mic_amplification: settings.mic_amplification,
            input_device_id: if settings.audio_input_device.is_empty() {
                None
            } else {
                Some(settings.audio_input_device.clone())
            },
            output_device_id: if settings.audio_output_device.is_empty() {
                None
            } else {
                Some(settings.audio_output_device.clone())
            },
            port_min: settings.rtp_port_min,
            port_max: settings.rtp_port_max,
        };

        self.notify_media_claimed();
        let mut claim = AnswerClaim {
            engine: self,
            call_id,
            armed: true,
        };
        let rtp_session = tokio::select! {
            biased;
            _ = cancelled => return Err(format!("Call {call_id} is no longer awaiting answer")),
            result = RtpSession::start(rtp_config) => result
                .map_err(|error| format!("RTP start failed: {error}"))?,
        };
        let rtp_port = rtp_session.local_port();

        // Send and commit under one call lock. A CANCEL/hangup can win before
        // this block, but cannot interleave a different final response. Keep
        // the call Connecting until the complete 200 OK datagram is accepted
        // so transport failure can safely restore Ringing for a retry.
        let send_failure = {
            let mut calls = self.calls.write();
            let Some(call) = calls.get_mut(&call_id) else {
                drop(calls);
                rtp_session.stop();
                return Err(format!("Call {call_id} no longer exists"));
            };
            if call.state != CallState::Connecting {
                drop(calls);
                rtp_session.stop();
                return Err(format!("Call {call_id} is no longer awaiting answer"));
            }

            if let Err(error) = call.audio_security.install(&rtp_session) {
                drop(calls);
                rtp_session.stop();
                return Err(error);
            }
            claim.armed = false;
            call.answer_cancel = None;
            call.report.mark_stage(CallProgressStage::MediaReady);
            let previous_local_video_enabled = call.local_video_enabled;
            let previous_video_negotiated = call.video_negotiated;
            let previous_negotiated_video_codec = call.negotiated_video_codec.clone();
            let previous_video_session = call.video_rtp_session.clone();
            call.local_video_enabled = local_video_enabled;
            call.video_negotiated = negotiated_video_codec.is_some();
            call.negotiated_video_codec = negotiated_video_codec.clone();
            self.ensure_video_session(call, settings, remote_video_media.map(|(addr, _)| addr));
            let answer_sdp_session_ver = call.sdp_session_ver.saturating_add(1);
            let answer_video_port = call
                .video_rtp_session
                .as_ref()
                .map(|video| video.local_port())
                .unwrap_or(0);
            let video_mline = if call.video_negotiated && answer_video_port > 0 {
                Some(build_active_video_mline(
                    settings,
                    answer_video_port,
                    "sendrecv",
                ))
            } else if remote_offered_video {
                build_rejected_video_mline(settings)
            } else {
                None
            };
            let sdp = build_sdp_ex(
                &call.audio_security,
                &ip,
                rtp_port,
                &[codec],
                remote_offer.answer_direction,
                call.sdp_session_id,
                answer_sdp_session_ver,
                should_advertise_telephone_event(settings),
                video_mline.as_deref(),
            );
            let sdp = sdp.as_str();
            let mut response = format!(
                "SIP/2.0 200 OK\r\n\
                 {incoming_via}\
                 From: {from_hdr}\r\n\
                 To: {to_hdr};tag={local_tag}\r\n\
                 Call-ID: {call_id_hdr}\r\n\
                 CSeq: {invite_cseq} INVITE\r\n\
                 Contact: <sip:{local_user}@{ip}:{port}>\r\n\
                 Allow: INVITE, ACK, CANCEL, BYE, MESSAGE, OPTIONS\r\n\
                 Content-Type: application/sdp\r\n\
                 User-Agent: {USER_AGENT}\r\n\
                 Content-Length: {sdp_len}\r\n\r\n{sdp}",
                sdp_len = sdp.len(),
            );

            let connected_state =
                established_call_state(false, media_permissions.remote_places_call_on_hold);
            match complete_answer_transaction_after_send(
                &mut call.state,
                connected_state,
                socket.try_send_to(response.as_bytes(), remote_addr),
                response.len(),
            ) {
                Ok(()) => {
                    let sent_at = Instant::now();
                    call.report.initial_answer_sent(sent_at);
                    call.pending_answer = Some(super::answer::PendingAnswer::new(
                        sent_at,
                        invite_cseq,
                        remote_addr,
                    ));
                    call.local_hold = false;
                    call.remote_hold = media_permissions.remote_places_call_on_hold;
                    call.remote_media_direction = remote_offer.remote_direction;
                    call.negotiated_codec = codec;
                    call.negotiated_remote_rtp_addr = Some(remote_rtp_addr);
                    call.remote_offered_video = remote_offered_video;
                    call.sdp_session_ver = answer_sdp_session_ver;
                    call.rtp_session = Some(Arc::clone(&rtp_session));
                    if super::wire::is_stream(remote_addr) {
                        call.tls_answer_media = Some(TlsAnswerMedia::Initial(media_permissions));
                        call.mark_connected(media_permissions, |_| {});
                    } else {
                        call.mark_connected(media_permissions, |rtp| {
                            rtp.activate_incoming_media(
                                media_permissions.tx_enabled,
                                media_permissions.rx_enabled,
                            );
                        });
                    }
                    call.last_incoming_invite_response = Some(CachedInviteResponse {
                        cseq: invite_cseq,
                        response,
                    });
                    emit_call_state_for_locked_call(
                        self,
                        call,
                        established_state_name(false, media_permissions.remote_places_call_on_hold),
                    );
                    None
                }
                Err(error) => {
                    zeroize::Zeroize::zeroize(&mut response);
                    call.discard_answer_media(rtp_session.quality_snapshot());
                    call.local_video_enabled = previous_local_video_enabled;
                    call.video_negotiated = previous_video_negotiated;
                    call.negotiated_video_codec = previous_negotiated_video_codec;
                    let temporary_video_session = match (
                        call.video_rtp_session.as_ref(),
                        previous_video_session.as_ref(),
                    ) {
                        (Some(current), Some(previous)) if Arc::ptr_eq(current, previous) => None,
                        (Some(_), _) => call.video_rtp_session.take(),
                        _ => None,
                    };
                    call.video_rtp_session = previous_video_session;
                    emit_call_state_for_locked_call(self, call, "ringing");
                    Some((error, temporary_video_session))
                }
            }
        };

        if let Some((error, temporary_video_session)) = send_failure {
            if let Some(video_session) = temporary_video_session {
                video_session.stop();
            }
            rtp_session.stop();
            error!(error_kind = ?error.kind(), "[SIP] Failed to send 200 OK for call {call_id}");
            return Err(
                "Could not send the SIP answer. The incoming call is still ringing; try again."
                    .to_string(),
            );
        }

        info!("[SIP] Sent 200 OK for call {call_id} with SDP (RTP port {rtp_port})");
        Ok(())
    }

    // ---------- Hangup ----------

    pub fn hangup_call(&self, call_id: u32) -> Result<(), String> {
        self.hangup_call_from(call_id, CallActionSource::Application)
    }

    pub fn hangup_call_from(&self, call_id: u32, source: CallActionSource) -> Result<(), String> {
        self.end_call(call_id, EndCallRequest::Hangup(source))
    }

    pub(crate) fn end_call(&self, call_id: u32, request: EndCallRequest) -> Result<(), String> {
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };

        let mut calls = self.calls.write();
        let call = calls
            .get_mut(&call_id)
            .ok_or_else(|| format!("Call {call_id} not found"))?;

        if call.state == CallState::Disconnected {
            debug!("[SIP] Call {call_id} is already disconnected, ignoring hangup request");
            return Ok(());
        }

        // Serialize Decline with the answer claim and final 200. A stale
        // renderer must never turn a ringing-only 486 into a dialog BYE.
        let source = match request {
            EndCallRequest::Decline(_)
                if call.direction != CallDirection::Incoming
                    || call.state != CallState::Ringing =>
            {
                return Err("Incoming call is no longer ringing".into());
            }
            EndCallRequest::Decline(source) | EndCallRequest::Hangup(source) => source,
        };
        info!("[SIP] Hanging up call {call_id} (state: {:?})", call.state);

        let is_early = matches!(
            call.state,
            CallState::Dialing | CallState::Ringing | CallState::Early | CallState::Connecting
        );

        if call.remote_addr.is_some() {
            let ip = self.contact_ip();
            let port = self.local_port();

            // If call is not yet connected (dialing/ringing/early), send CANCEL instead of BYE
            if is_early && call.direction == CallDirection::Outgoing {
                let operation = call
                    .local_invite
                    .as_ref()
                    .ok_or_else(|| "Outgoing INVITE attempt is not available".to_string())?;
                let attempt = operation
                    .initial_cancel_attempt()
                    .ok_or_else(|| "Initial INVITE attempt is not available".to_string())?;
                let cancel = format!(
                    "CANCEL {request_uri} SIP/2.0\r\n\
                     Via: SIP/2.0/UDP {ip}:{port};branch={invite_branch}{rport}\r\n\
                     Max-Forwards: 70\r\n\
                     From: <sip:{user}@{domain}>;tag={local_tag}\r\n\
                     To: <{remote_uri}>\r\n\
                     Call-ID: {call_id_h}\r\n\
                     CSeq: {invite_cseq} CANCEL\r\n\
                     User-Agent: {USER_AGENT}\r\n\
                     Content-Length: 0\r\n\r\n",
                    request_uri = attempt.request_uri,
                    remote_uri = call.remote_uri,
                    invite_branch = attempt.via_branch,
                    invite_cseq = attempt.cseq,
                    user = call.local_user,
                    domain = call.local_domain,
                    local_tag = call.local_tag,
                    call_id_h = call.call_id_header,
                    rport = self.via_rport_param(),
                );
                let transaction = super::transaction::NonInviteTransaction::new(
                    cancel,
                    attempt.destination,
                    "CANCEL",
                    attempt.cseq,
                    attempt.via_branch.clone(),
                    std::time::Instant::now(),
                    !call.invite_provisional_received,
                );
                if call.invite_provisional_received {
                    transaction.send(socket);
                }
                call.termination = Some(transaction);
            } else if is_early && call.direction == CallDirection::Incoming {
                let dest = call.remote_addr.expect("checked remote address");
                // Decline incoming call that's still ringing: send 486 Busy Here
                let via = call.incoming_via.clone().unwrap_or_default();
                let (from_hdr, to_hdr) = call.incoming_response_identity();
                let response = format!(
                    "SIP/2.0 486 Busy Here\r\n\
                     {via}\
                     From: {from_hdr}\r\n\
                     To: {to_hdr};tag={local_tag}\r\n\
                     Call-ID: {call_id_h}\r\n\
                     CSeq: {invite_cseq} INVITE\r\n\
                     User-Agent: {USER_AGENT}\r\n\
                     Content-Length: 0\r\n\r\n",
                    local_tag = call.local_tag,
                    call_id_h = call.call_id_header,
                    invite_cseq = call.incoming_invite_cseq,
                );
                call.cache_initial_rejection(response.clone(), dest, Instant::now());
                let _ = socket.try_send_to(response.as_bytes(), dest);
                info!("[SIP] Sent 486 Busy Here for incoming call {call_id}");
            } else {
                self.send_bye_for_confirmed_dialog(
                    call,
                    call.remote_addr.expect("checked remote address"),
                );
            }
        }

        call.setup_deadline = None;
        call.terminal_retention_until =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(64));
        let reason = if is_early && call.direction == CallDirection::Incoming {
            CallEndReason::LocalDecline
        } else {
            CallEndReason::LocalHangup
        };
        call.report.record_end_source(source);
        let media = call.detach_ended_media(reason, None);
        call.hold_transaction.take();
        drop(calls);
        self.emit_call_state(call_id, "disconnected");
        media.stop();
        Ok(())
    }
    // ---------- Hold / Resume ----------

    pub(super) fn start_hold_call(
        &self,
        call_id: u32,
        hold: bool,
    ) -> Result<Option<tokio::sync::oneshot::Receiver<Result<(), String>>>, String> {
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };

        let current_settings = self.get_current_settings().unwrap_or_default();
        let offer_codecs = effective_offer_codecs(&current_settings);
        let advertise_telephone_event = should_advertise_telephone_event(&current_settings);

        let mut calls = self.calls.write();
        let call = calls
            .get_mut(&call_id)
            .ok_or_else(|| format!("Call {call_id} not found"))?;

        if !matches!(call.state, CallState::Connected | CallState::OnHold) {
            return Err(format!("Call {call_id} is not established"));
        }
        if call.pending_answer.is_some() {
            return Err("Waiting for the peer to acknowledge the SIP answer".to_string());
        }

        // Keep the operation owned until its RPC result is settled, including
        // the gap between committing the final answer and completing the waiter.
        if call.hold_transaction.is_some()
            || call
                .local_invite
                .as_ref()
                .is_some_and(LocalInviteOperation::is_pending_reinvite)
        {
            warn!(
                "[SIP] Call {call_id}: re-INVITE still pending, ignoring {} request",
                if hold { "hold" } else { "resume" }
            );
            return Err("Previous re-INVITE still pending".to_string());
        }
        if call.pending_refer.is_some() {
            return Err("Call transfer is still pending".to_string());
        }

        let (completion, result) = tokio::sync::oneshot::channel();
        let previous_local_hold = call.local_hold;
        if previous_local_hold == hold {
            return Ok(None);
        }
        let dest = call
            .remote_addr
            .ok_or_else(|| "Remote SIP address is not available".to_string())?;
        if call.audio_security.required() && !super::wire::is_tls(dest) {
            return Err("Secure media requires SIP TLS".into());
        }
        if call.rtp_session.is_none() {
            return Err("RTP session is not available".to_string());
        }
        let request_uri = call
            .remote_contact
            .as_deref()
            .and_then(extract_uri_from_contact)
            .unwrap_or_else(|| call.remote_uri.clone());
        let routing = super::transfer::dialog_request_routing(&request_uri, &call.route_set)?;
        let request_uri = routing.request_uri;
        let route_headers = routing.route_headers;
        let previous_local_invite = call.local_invite.clone();
        let previous_session_ver = call.sdp_session_ver;

        super::hold::begin_local_hold(call, hold);

        // Local hold gates both RTP directions, so advertise inactive. Resume
        // returns to sendrecv; the remote answer independently controls the
        // negotiated TX/RX permission layer.
        {
            let (ip, port) = self.signaling_contact(dest);
            let branch = generate_branch();
            call.local_cseq += 1;
            let cseq = call.local_cseq;

            let rtp_port = call
                .rtp_session
                .as_ref()
                .map(|r| r.local_port())
                .unwrap_or(0);

            // RFC 3264: session-version MUST increment on each SDP change
            call.sdp_session_ver += 1;
            let session_id = call.sdp_session_id;
            let session_ver = call.sdp_session_ver;

            let direction = local_offer_direction(hold);
            let video_mline = if call.local_video_enabled {
                if let Some(video) = &call.video_rtp_session {
                    Some(build_active_video_mline(
                        &current_settings,
                        video.local_port(),
                        direction,
                    ))
                } else {
                    build_rejected_video_mline(&current_settings)
                }
            } else if call.remote_offered_video {
                build_rejected_video_mline(&current_settings)
            } else {
                None
            };
            let sdp = build_sdp_ex(
                &call.audio_security,
                &ip,
                rtp_port,
                &offer_codecs,
                direction,
                session_id,
                session_ver,
                advertise_telephone_event,
                video_mline.as_deref(),
            );
            let sdp = sdp.as_str();

            debug!(
                "[SIP] Hold/Resume SDP prepared (session_id={}, ver={}, dir={}, bytes={})",
                session_id,
                session_ver,
                direction,
                sdp.len()
            );

            let mut local_invite = LocalInviteOperation::new(
                LocalInvitePurpose::Reinvite,
                offer_codecs.clone(),
                cseq,
                branch.clone(),
                request_uri.clone(),
                dest,
            );
            local_invite.attempt.identity.route_headers = route_headers.clone();
            let attempt_identity = local_invite.attempt.identity.clone();
            call.local_invite = Some(local_invite);

            let to_tag = if call.remote_tag.is_empty() {
                String::new()
            } else {
                format!(";tag={}", call.remote_tag)
            };

            let mut msg = format!(
                "INVITE {request_uri} SIP/2.0\r\n\
                 Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
                 Max-Forwards: 70\r\n\
                 {route_headers}\
                 From: <sip:{user}@{domain}>;tag={local_tag}\r\n\
                 To: <{remote_uri}>{to_tag}\r\n\
                 Call-ID: {call_id_h}\r\n\
                 CSeq: {cseq} INVITE\r\n\
                 Contact: <sip:{user}@{ip}:{port}>\r\n\
                 Content-Type: application/sdp\r\n\
                 User-Agent: {USER_AGENT}\r\n\
                 Content-Length: {sdp_len}\r\n\r\n{sdp}",
                user = call.local_user,
                domain = call.local_domain,
                local_tag = call.local_tag,
                remote_uri = call.remote_uri,
                call_id_h = call.call_id_header,
                sdp_len = sdp.len(),
                rport = self.via_rport_param(),
            );

            if let Err(error) =
                ensure_complete_datagram_send(socket.try_send_to(msg.as_bytes(), dest), msg.len())
            {
                zeroize::Zeroize::zeroize(&mut msg);
                if super::types::restore_local_invite_if_matches(
                    &mut call.local_invite,
                    &attempt_identity,
                    previous_local_invite,
                ) {
                    if let Some(rtp) = &call.rtp_session {
                        rtp.set_held(previous_local_hold);
                    }
                    call.local_hold = previous_local_hold;
                    call.state = established_call_state(call.local_hold, call.remote_hold);
                    call.pending_local_hold = None;
                    call.sdp_session_ver = previous_session_ver;
                }
                return Err(format!("Failed to send hold re-INVITE: {error}"));
            }
            call.hold_transaction = Some(super::hold::HoldTransaction::new(
                hold,
                msg,
                dest,
                completion,
                std::time::Instant::now(),
            ));
            info!(
                "[SIP] Sent re-INVITE for {} (call {call_id}, CSeq={cseq}, session_ver={})",
                if hold { "hold" } else { "resume" },
                session_ver
            );
        }

        Ok(Some(result))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};

    use super::{
        complete_answer_transaction_after_send, ensure_complete_datagram_send, EndCallRequest,
    };
    use crate::models::{
        AppSettings, CallActionSource, CallDirection, CallEndReason, CallProgressStage, CallState,
    };
    use crate::sip::dialog::tests::{offline_dialog, request};

    #[tokio::test]
    async fn tls_answer_activation_requires_the_matching_ack_and_blocks_local_hold() {
        use crate::rtp::codec::CodecType;
        use crate::sip::answer::PendingAnswer;
        use crate::sip::sdp::negotiate_incoming_audio_offer;
        use crate::sip::types::TlsAnswerMedia;

        let flow = "[fd43:5458::1]:5061".parse().unwrap();
        let other = "[fd43:5458::2]:5061".parse().unwrap();
        let offer = negotiate_incoming_audio_offer(
            "v=0\r\nc=IN IP4 192.0.2.10\r\nm=audio 4000 RTP/AVP 0\r\na=sendonly\r\n",
            "192.0.2.10",
            &[CodecType::PCMU],
            false,
        )
        .unwrap();
        for cseq in [42, 43] {
            let (engine, _peer) = offline_dialog(CallState::OnHold).await;
            {
                let mut calls = engine.calls.write();
                let call = calls.get_mut(&1).unwrap();
                call.remote_addr = Some(flow);
                call.pending_answer =
                    Some(PendingAnswer::new(std::time::Instant::now(), cseq, flow));
                call.tls_answer_media = Some(if cseq == 42 {
                    TlsAnswerMedia::Initial(offer.local_media_permissions)
                } else {
                    TlsAnswerMedia::Reinvite(offer)
                });
                call.activate_tls_answer_on_ack();
                assert!(call.tls_answer_media.is_some());
            }
            let ack = request("ACK", "", "")
                .replace("SIP/2.0/UDP", "SIP/2.0/TLS")
                .replace("42 ACK", &format!("{cseq} ACK"));
            engine.observe_invite_ack(&ack, other);
            engine.observe_invite_ack(&ack.replace(&format!("{cseq} ACK"), "9 ACK"), flow);
            assert!(engine.calls.read()[&1].tls_answer_media.is_some());
            assert!(engine
                .start_hold_call(1, true)
                .unwrap_err()
                .contains("acknowledge"));
            engine.observe_invite_ack(&ack, flow);
            let calls = engine.calls.read();
            assert!(calls[&1].pending_answer.is_none());
            assert!(calls[&1].tls_answer_media.is_none());
        }
    }

    #[test]
    fn transport_failure_discards_tls_answer_activation_before_a_late_ack() {
        let (mut call, _) = crate::sip::hold::tests::pending_call(std::time::Instant::now());
        let permissions =
            crate::sip::sdp::local_media_permissions_for_remote_direction("sendrecv").unwrap();
        call.remote_addr = Some("[fd43:5458::1]:5061".parse().unwrap());
        call.tls_answer_media = Some(super::TlsAnswerMedia::Initial(permissions));
        call.disconnect(CallEndReason::TransportFailure, None);
        assert!(call.tls_answer_media.is_none());
        call.activate_tls_answer_on_ack();
        assert_eq!(call.state, CallState::Disconnected);
    }

    #[tokio::test]
    async fn delayed_decline_never_ends_an_answer_or_an_outgoing_call() {
        for (direction, state) in [
            (CallDirection::Incoming, CallState::Connecting),
            (CallDirection::Incoming, CallState::Connected),
            (CallDirection::Incoming, CallState::OnHold),
            (CallDirection::Incoming, CallState::Transferring),
            (CallDirection::Outgoing, CallState::Ringing),
        ] {
            let (engine, peer) = offline_dialog(state.clone()).await;
            engine.calls.write().get_mut(&1).unwrap().direction = direction;
            for source in [
                CallActionSource::MainWindow,
                CallActionSource::IncomingWindow,
            ] {
                assert!(engine.end_call(1, EndCallRequest::Decline(source)).is_err());
            }
            assert_eq!(engine.calls.read()[&1].state, state);
            assert!(engine.get_completed_call_history(1).is_none());
            assert!(engine.pending_events.read().is_empty());
            assert_eq!(
                peer.try_recv_from(&mut [0; 2048]).unwrap_err().kind(),
                ErrorKind::WouldBlock
            );

            if state == CallState::Connected {
                engine
                    .hangup_call_from(1, CallActionSource::MainWindow)
                    .unwrap();
                let mut packet = [0; 2048];
                let (size, _) = tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    peer.recv_from(&mut packet),
                )
                .await
                .unwrap()
                .unwrap();
                assert!(packet[..size].starts_with(b"BYE "));
                let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
                assert_eq!(evidence.end_reason, CallEndReason::LocalHangup);
                assert_eq!(evidence.end_source, Some(CallActionSource::MainWindow));
            }
        }
    }

    #[tokio::test]
    async fn decline_after_answer_rollback_sends_one_486_and_retains_the_first_source() {
        let (engine, peer) = offline_dialog(CallState::Connecting).await;
        engine.calls.write().get_mut(&1).unwrap().connected_at = None;
        let decline = |source| engine.end_call(1, EndCallRequest::Decline(source));
        assert!(decline(CallActionSource::IncomingWindow).is_err());
        engine.calls.write().get_mut(&1).unwrap().state = CallState::Ringing;
        decline(CallActionSource::MainWindow).unwrap();
        decline(CallActionSource::IncomingWindow).unwrap();
        let mut packet = [0; 2048];
        let (size, _) = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            peer.recv_from(&mut packet),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(packet[..size].starts_with(b"SIP/2.0 486 "));
        assert_eq!(
            peer.try_recv_from(&mut packet).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        assert_eq!(engine.poll_events().len(), 1);
        let (row, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(row.call_type, crate::models::CallHistoryType::Declined);
        assert_eq!(evidence.connected_at, None);
        assert_eq!(evidence.end_reason, CallEndReason::LocalDecline);
        assert_eq!(evidence.end_source, Some(CallActionSource::MainWindow));
    }

    #[tokio::test]
    async fn late_decline_preserves_remote_cancel_while_answer_is_connecting() {
        let (engine, peer) = offline_dialog(CallState::Connecting).await;
        let (cancel_open, mut opening) = tokio::sync::oneshot::channel();
        engine.calls.write().get_mut(&1).unwrap().answer_cancel = Some(cancel_open);
        engine.calls.write().get_mut(&1).unwrap().connected_at = None;
        let cancel = request("CANCEL", "", "").replace(";tag=local-tag\r\nCall-ID", "\r\nCall-ID");
        engine.handle_incoming_cancel(&cancel, peer.local_addr().unwrap());
        assert_eq!(
            opening.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        );
        engine
            .end_call(1, EndCallRequest::Decline(CallActionSource::MainWindow))
            .unwrap();
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.end_reason, CallEndReason::RemoteCancel);
        assert_eq!(evidence.end_source, Some(CallActionSource::RemotePeer));
        assert_eq!(engine.poll_events().len(), 1);
    }

    #[tokio::test]
    async fn repeated_incoming_answer_preserves_the_original_source_and_sends_no_second_response() {
        for state in [CallState::Connected, CallState::OnHold] {
            let (engine, peer) = offline_dialog(state.clone()).await;
            {
                let mut calls = engine.calls.write();
                let call = calls.get_mut(&1).unwrap();
                call.connected_at = None;
                call.report.record_answer(CallActionSource::IncomingWindow);
                call.mark_connected(
                    crate::sip::sdp::local_media_permissions_for_remote_direction("sendrecv")
                        .unwrap(),
                    |_| {},
                );
            }
            let _busy = engine.begin_call_media_setup().unwrap();
            engine.set_media_claim_hook(std::sync::Arc::new(|| {
                panic!("repeated answer opened audio")
            }));
            assert!(engine.incoming_answer_completed(1).unwrap());
            engine
                .answer_call(
                    1,
                    &AppSettings::default(),
                    false,
                    CallActionSource::Hotkey,
                    Default::default(),
                )
                .await
                .unwrap();
            assert_eq!(engine.calls.read()[&1].state, state);
            assert!(engine.pending_events.read().is_empty());
            assert_eq!(
                peer.try_recv_from(&mut [0; 64]).unwrap_err().kind(),
                ErrorKind::WouldBlock
            );

            engine.handle_incoming_bye(&request("BYE", "", ""), peer.local_addr().unwrap());
            let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
            assert_eq!(
                evidence.answer_source,
                Some(CallActionSource::IncomingWindow)
            );
            assert_eq!(evidence.end_source, Some(CallActionSource::RemotePeer));
            assert_eq!(evidence.furthest_stage, Some(CallProgressStage::Connected));
            assert!(engine.incoming_answer_completed(1).is_err());
        }
    }

    #[tokio::test]
    async fn an_answer_in_progress_or_an_outgoing_call_is_checked_before_the_global_media_guard() {
        let (engine, _) = offline_dialog(CallState::Connecting).await;
        let _busy = engine.begin_call_media_setup().unwrap();
        let settings = AppSettings::default();
        let answer = || {
            engine.answer_call(
                1,
                &settings,
                false,
                CallActionSource::MainWindow,
                Default::default(),
            )
        };
        assert_eq!(
            answer().await.unwrap_err(),
            "Call 1 answer is already in progress"
        );

        {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            call.direction = CallDirection::Outgoing;
            call.state = CallState::Ringing;
        }
        assert_eq!(answer().await.unwrap_err(), "Call 1 is not incoming");
        engine.calls.write().get_mut(&1).unwrap().state = CallState::Connected;
        assert_eq!(answer().await.unwrap_err(), "Call 1 is not incoming");
        assert!(engine.pending_events.read().is_empty());
    }

    #[tokio::test]
    async fn failed_incoming_answer_records_the_claim_source_without_marking_connected() {
        let (engine, peer) = offline_dialog(CallState::Ringing).await;
        engine.calls.write().get_mut(&1).unwrap().connected_at = None;
        assert!(!engine.incoming_answer_completed(1).unwrap());
        let result = engine
            .answer_call(
                1,
                &AppSettings::default(),
                false,
                CallActionSource::Hotkey,
                Default::default(),
            )
            .await;
        assert_eq!(
            result.unwrap_err(),
            "Remote SDP has no acceptable G.711 audio media"
        );
        let mut packet = [0; 2048];
        let (size, _) = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            peer.recv_from(&mut packet),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(packet[..size].starts_with(b"SIP/2.0 488 "));
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.answer_source, Some(CallActionSource::Hotkey));
        assert_eq!(evidence.furthest_stage, Some(CallProgressStage::Answering));
        assert_eq!(evidence.end_reason, CallEndReason::MediaFailure);
        assert_eq!(evidence.connected_at, None);
    }

    #[tokio::test]
    async fn aborted_device_open_releases_only_live_answer_claims() {
        for (before, after) in [
            (CallState::Connecting, CallState::Ringing),
            (CallState::Disconnected, CallState::Disconnected),
        ] {
            let (engine, _peer) = offline_dialog(before).await;
            drop(super::AnswerClaim {
                engine: &engine,
                call_id: 1,
                armed: true,
            });
            assert_eq!(engine.calls.read()[&1].state, after);
        }
    }

    #[test]
    fn startup_deadline_survives_a_slow_answer_until_commit_or_rollback() {
        use std::time::Instant;
        let now = Instant::now();
        for succeeds in [true, false] {
            let engine = crate::sip::SipEngine::without_transport_for_test();
            let (mut call, _) = crate::sip::hold::tests::pending_call(now);
            call.direction = CallDirection::Incoming;
            call.connected_at = None;
            call.state = CallState::Connecting;
            call.setup_deadline = Some(now);
            engine.calls.write().insert(1, call);
            engine.service_call_setups(now);
            {
                let mut calls = engine.calls.write();
                let call = calls.get_mut(&1).unwrap();
                assert_eq!(call.setup_deadline, Some(now));
                let sent = complete_answer_transaction_after_send(
                    &mut call.state,
                    CallState::Connected,
                    Ok(if succeeds { 128 } else { 127 }),
                    128,
                );
                if succeeds {
                    sent.unwrap();
                    call.mark_connected(
                        crate::sip::sdp::local_media_permissions_for_remote_direction("sendrecv")
                            .unwrap(),
                        |_| {},
                    );
                } else {
                    assert!(sent.is_err());
                    assert_eq!(call.state, CallState::Ringing);
                }
            }
            engine.service_call_setups(now);
            engine.service_call_setups(now);
            assert!(engine.calls.read()[&1].setup_deadline.is_none());
            if succeeds {
                assert_eq!(engine.calls.read()[&1].state, CallState::Connected);
                assert!(engine.get_completed_call_history(1).is_none());
            } else {
                let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
                assert_eq!(evidence.end_reason, CallEndReason::SetupTimeout);
                assert!(evidence.rtp_startup.is_none());
                assert_eq!(engine.poll_events().len(), 1);
            }
        }
    }

    #[test]
    fn complete_answer_send_commits_established_state_only_for_full_datagram() {
        let mut state = CallState::Connecting;

        complete_answer_transaction_after_send(&mut state, CallState::Connected, Ok(128), 128)
            .unwrap();

        assert_eq!(state, CallState::Connected);
    }

    #[test]
    fn short_answer_send_restores_ringing_for_retry() {
        let mut state = CallState::Connecting;

        let error =
            complete_answer_transaction_after_send(&mut state, CallState::Connected, Ok(127), 128)
                .unwrap_err();

        assert_eq!(error.kind(), ErrorKind::WriteZero);
        assert_eq!(state, CallState::Ringing);
    }

    #[test]
    fn answer_socket_failure_stays_distinct_and_restores_ringing() {
        let mut state = CallState::Connecting;

        let error = complete_answer_transaction_after_send(
            &mut state,
            CallState::OnHold,
            Err(Error::new(ErrorKind::WouldBlock, "synthetic queue full")),
            128,
        )
        .unwrap_err();

        assert_eq!(error.kind(), ErrorKind::WouldBlock);
        assert_eq!(state, CallState::Ringing);
        assert!(ensure_complete_datagram_send(Ok(128), 128).is_ok());
    }
}
