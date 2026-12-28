use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tracing::{debug, error, info, warn};

use crate::capabilities::WINDOWS_ALPHA_UNATTENDED_AUTO_ANSWER;
use crate::models::{
    AutoAnswerMode, CallActionSource, CallDirection, CallProgressStage, CallState, DenyIncomingMode,
};

use super::engine::MAX_PENDING_INCOMING_CALLS_PER_ACCOUNT;
use super::inbound::InboundRequestDecision;
use super::logging::mask_phone;
use super::parsing::{
    collect_via_headers, extract_display_name, extract_header, extract_param,
    extract_sdp_connection, extract_single_header, extract_tag_from_to, extract_uri_from_header,
    extract_user_from_uri_str, validated_tag,
};
use super::sdp::{
    build_rejected_video_mline, build_sdp_ex, negotiate_incoming_audio_offer,
    negotiate_incoming_reinvite_audio_offer, parse_sdp_video_codec_with_preferences,
    preferred_audio_codecs, sdp_has_active_video_media, should_advertise_telephone_event,
};
use super::state::try_send_sip_event;
use super::transaction::{
    build_in_dialog_invite_error_response, build_invite_not_acceptable_response,
    build_stateless_response, generate_tag,
};
use super::types::{
    classify_incoming_invite, established_call_state, CachedInviteResponse,
    IncomingInviteDisposition, LocalInviteOperation, SipCall, SipEvent,
};
use super::SipEngine;
use super::USER_AGENT;

const INCOMING_RING_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InviteEnvelopeError {
    BadRequest,
    TooManyHops,
    UnsupportedMediaType,
}

impl InviteEnvelopeError {
    fn response(self) -> (u16, &'static str) {
        match self {
            Self::BadRequest => (400, "Bad Request"),
            Self::TooManyHops => (483, "Too Many Hops"),
            Self::UnsupportedMediaType => (415, "Unsupported Media Type"),
        }
    }
}

#[cfg_attr(test, derive(Debug))]
struct ParsedInviteEnvelope<'a> {
    call_id: &'a str,
    from: &'a str,
    to: &'a str,
    remote_tag: String,
    local_tag: Option<String>,
    via_branch: String,
    cseq: u32,
    body: &'a str,
}

fn parse_invite_envelope_for_transport<'a>(
    msg: &'a str,
    expected_via: &str,
) -> Result<ParsedInviteEnvelope<'a>, InviteEnvelopeError> {
    let mut request_line = msg
        .lines()
        .next()
        .ok_or(InviteEnvelopeError::BadRequest)?
        .split_whitespace();
    if request_line.next() != Some("INVITE")
        || !request_line.next().is_some_and(|uri| {
            uri.get(..4)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("sip:"))
        })
        || !request_line
            .next()
            .is_some_and(|version| version.eq_ignore_ascii_case("SIP/2.0"))
        || request_line.next().is_some()
    {
        return Err(InviteEnvelopeError::BadRequest);
    }

    let via = extract_header(msg, "Via").ok_or(InviteEnvelopeError::BadRequest)?;
    if !via
        .split_whitespace()
        .next()
        .is_some_and(|transport| transport.eq_ignore_ascii_case(expected_via))
    {
        return Err(InviteEnvelopeError::BadRequest);
    }
    let via_branch = extract_param(via, "branch")
        .filter(|branch| branch.starts_with("z9hG4bK") && branch.len() <= 128)
        .ok_or(InviteEnvelopeError::BadRequest)?;

    let from = extract_single_header(msg, "From").ok_or(InviteEnvelopeError::BadRequest)?;
    let to = extract_single_header(msg, "To").ok_or(InviteEnvelopeError::BadRequest)?;
    let remote_tag = validated_tag(from)
        .ok()
        .flatten()
        .ok_or(InviteEnvelopeError::BadRequest)?;
    let local_tag = validated_tag(to).map_err(|_| InviteEnvelopeError::BadRequest)?;
    let contact = extract_single_header(msg, "Contact").ok_or(InviteEnvelopeError::BadRequest)?;
    let contact_uri = extract_uri_from_header(contact).ok_or(InviteEnvelopeError::BadRequest)?;
    if !contact_uri
        .get(..4)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("sip:"))
        || !contact_uri.contains('@')
    {
        return Err(InviteEnvelopeError::BadRequest);
    }
    let call_id = extract_single_header(msg, "Call-ID").ok_or(InviteEnvelopeError::BadRequest)?;
    if call_id.is_empty()
        || call_id.len() > 256
        || from.len() > 1024
        || to.len() > 1024
        || from
            .chars()
            .chain(to.chars())
            .any(|ch| ch.is_control() && ch != '\t')
        || call_id.chars().any(char::is_whitespace)
    {
        return Err(InviteEnvelopeError::BadRequest);
    }

    let mut cseq_parts = extract_single_header(msg, "CSeq")
        .ok_or(InviteEnvelopeError::BadRequest)?
        .split_whitespace();
    let cseq = cseq_parts
        .next()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
        .ok_or(InviteEnvelopeError::BadRequest)?;
    if !cseq_parts
        .next()
        .is_some_and(|method| method.eq_ignore_ascii_case("INVITE"))
        || cseq_parts.next().is_some()
    {
        return Err(InviteEnvelopeError::BadRequest);
    }

    let max_forwards = extract_single_header(msg, "Max-Forwards")
        .and_then(|value| value.parse::<u8>().ok())
        .ok_or(InviteEnvelopeError::BadRequest)?;
    if max_forwards == 0 {
        return Err(InviteEnvelopeError::TooManyHops);
    }
    let declared_length = extract_single_header(msg, "Content-Length")
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or(InviteEnvelopeError::BadRequest)?;
    let body = if let Some(position) = msg.find("\r\n\r\n") {
        &msg[position + 4..]
    } else if let Some(position) = msg.find("\n\n") {
        &msg[position + 2..]
    } else {
        return Err(InviteEnvelopeError::BadRequest);
    };
    if body.len() != declared_length {
        return Err(InviteEnvelopeError::BadRequest);
    }
    if !body.is_empty() {
        let content_type = extract_single_header(msg, "Content-Type")
            .ok_or(InviteEnvelopeError::UnsupportedMediaType)?;
        if !content_type
            .split(';')
            .next()
            .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("application/sdp"))
        {
            return Err(InviteEnvelopeError::UnsupportedMediaType);
        }
    }

    Ok(ParsedInviteEnvelope {
        call_id,
        from,
        to,
        remote_tag,
        local_tag,
        via_branch,
        cseq,
        body,
    })
}

impl SipEngine {
    // ---------- Incoming Requests ----------

    pub(super) fn handle_incoming_invite_or_reinvite(self: &Arc<Self>, msg: &str, src: SocketAddr) {
        let envelope =
            match parse_invite_envelope_for_transport(msg, super::wire::via_protocol(src)) {
                Ok(envelope) => envelope,
                Err(error) => {
                    if self.is_trusted_signaling_peer(src) {
                        let (status, reason) = error.response();
                        if let (Some(socket), Some(response)) =
                            (&self.socket, build_stateless_response(msg, status, reason))
                        {
                            let _ = socket.try_send_to(response.as_bytes(), src);
                        }
                    }
                    return;
                }
            };
        let call_id_h = envelope.call_id;
        let from = envelope.from;
        let to = envelope.to;
        let request_local_tag = envelope.local_tag.as_deref().unwrap_or_default();
        let request_cseq = envelope.cseq;

        let existing = {
            let calls = self.calls.read();
            calls
                .iter()
                .find(|(_, c)| c.call_id_header == call_id_h)
                .map(|(id, call)| {
                    // A 491 can advance the peer sequence while the older
                    // transaction still needs its 200 and matching ACK.
                    let pending = call
                        .pending_answer
                        .as_ref()
                        .is_some_and(|answer| answer.cseq == request_cseq);
                    let disposition = classify_incoming_invite(
                        &call.remote_tag,
                        &call.local_tag,
                        call.incoming_invite_cseq,
                        if pending {
                            request_cseq
                        } else {
                            call.remote_invite_cseq
                        },
                        &envelope.remote_tag,
                        request_local_tag,
                        request_cseq,
                    );
                    let cached = call
                        .last_incoming_invite_response
                        .iter()
                        .chain(&call.last_rejected_invite_response)
                        .find(|cached| cached.cseq == request_cseq);
                    // Responses copy the request Via chain verbatim. Never
                    // replay a cached answer across transaction branches.
                    let cached_response = cached
                        .filter(|cached| {
                            extract_header(&cached.response, "Via")
                                .and_then(|via| extract_param(via, "branch"))
                                .as_deref()
                                == Some(envelope.via_branch.as_str())
                        })
                        .map(|cached| zeroize::Zeroizing::new(cached.response.clone()));
                    let source_trusted = call
                        .remote_addr
                        .is_some_and(|remote| super::wire::matches_peer(remote, src));
                    (*id, disposition, cached_response, source_trusted)
                })
        };

        match existing {
            Some((_, _, _, false)) => {
                debug!("[SIP] Dropped in-dialog INVITE from an untrusted source");
            }
            Some((_, IncomingInviteDisposition::Retransmission, Some(response), true)) => {
                if let Some(socket) = &self.socket {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
            Some((call_id, IncomingInviteDisposition::NewReinvite, _, true)) => {
                self.handle_re_invite(call_id, msg, src, request_cseq, envelope.body);
            }
            Some((_, IncomingInviteDisposition::Retransmission, None, true))
            | Some((_, IncomingInviteDisposition::InvalidDialog, _, true)) => {
                let response = build_in_dialog_invite_error_response(
                    481,
                    "Call/Transaction Does Not Exist",
                    &collect_via_headers(msg),
                    from,
                    to,
                    call_id_h,
                    request_cseq,
                );
                if let Some(socket) = &self.socket {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
            None if !request_local_tag.is_empty() && self.is_trusted_signaling_peer(src) => {
                let response = build_in_dialog_invite_error_response(
                    481,
                    "Call/Transaction Does Not Exist",
                    &collect_via_headers(msg),
                    from,
                    to,
                    call_id_h,
                    request_cseq,
                );
                if let Some(socket) = &self.socket {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
            None if !request_local_tag.is_empty() => {
                debug!("[SIP] Dropped unknown in-dialog INVITE from an untrusted source");
            }
            None if envelope.body.is_empty() => {
                if self.is_trusted_signaling_peer(src) {
                    if let (Some(socket), Some(response)) = (
                        &self.socket,
                        build_stateless_response(msg, 488, "Not Acceptable Here"),
                    ) {
                        let _ = socket.try_send_to(response.as_bytes(), src);
                    }
                }
            }
            None => self.handle_incoming_invite(msg, src, envelope.body),
        }
    }

    fn handle_incoming_invite(self: &Arc<Self>, msg: &str, src: SocketAddr, body: &str) {
        let Some(socket) = &self.socket else { return };

        let inbound_account = match self.classify_inbound_request(msg, src) {
            InboundRequestDecision::Accepted(account) => account,
            InboundRequestDecision::TrustedPeerUnknownTarget => {
                if let Some(response) = build_stateless_response(msg, 404, "Not Found") {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
                debug!("[SIP] Rejected INVITE for an unknown account target");
                return;
            }
            InboundRequestDecision::Malformed => {
                if let Some(response) = build_stateless_response(msg, 400, "Bad Request") {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
                debug!("[SIP] Rejected malformed INVITE from a trusted signaling peer");
                return;
            }
            InboundRequestDecision::UntrustedPeer => {
                debug!("[SIP] Dropped INVITE from an untrusted signaling peer");
                return;
            }
        };

        let pending_for_account = self
            .calls
            .read()
            .values()
            .filter(|call| {
                call.direction == CallDirection::Incoming
                    && call.account_id == inbound_account.account_id
                    && matches!(call.state, CallState::Ringing | CallState::Connecting)
            })
            .count();
        if pending_for_account >= MAX_PENDING_INCOMING_CALLS_PER_ACCOUNT {
            if let Some(response) = build_stateless_response(msg, 503, "Service Unavailable") {
                let _ = socket.try_send_to(response.as_bytes(), src);
            }
            warn!("[SIP] Rejected INVITE because the account ringing limit was reached");
            return;
        }

        if self.ensure_call_capacity().is_err() || self.event_tx.capacity() < 2 {
            if let Some(response) = build_stateless_response(msg, 503, "Service Unavailable") {
                let _ = socket.try_send_to(response.as_bytes(), src);
            }
            warn!("[SIP] Rejected INVITE because runtime capacity is exhausted");
            return;
        }

        let call_id_num = self.next_call_id.fetch_add(1, Ordering::SeqCst);
        let call_id_h = extract_header(msg, "Call-ID").unwrap_or_default();
        let from = extract_header(msg, "From").unwrap_or_default();
        let to = extract_header(msg, "To").unwrap_or_default();
        let remote_tag = extract_tag_from_to(from);
        let remote_uri = extract_uri_from_header(from).unwrap_or_default();
        let remote_number = extract_user_from_uri_str(&remote_uri);
        let remote_name = extract_display_name(from);
        let local_tag = generate_tag();
        let invite_cseq = extract_header(msg, "CSeq")
            .and_then(|s| s.split_whitespace().next())
            .and_then(|n| n.parse::<u32>().ok())
            .unwrap_or(1);

        // Collect Via headers for response routing
        let via_headers = collect_via_headers(msg);
        let incoming_via_branch = extract_header(msg, "Via")
            .and_then(|via| extract_param(via, "branch"))
            .unwrap_or_default();

        let account_id = inbound_account.account_id;
        let local_user = inbound_account.local_user;
        let local_domain = inbound_account.local_domain;

        info!(
            "[SIP] Incoming call {call_id_num} from {}",
            mask_phone(&remote_number)
        );

        // -- Call handling rules (DND, deny, call waiting) --
        if let Some(settings) = self.get_current_settings() {
            let has_active_calls =
                || self.is_call_media_setup_in_progress() || self.has_call_media_ownership();

            // Do Not Disturb  reject all incoming
            if settings.do_not_disturb {
                info!("[SIP] DND active  rejecting call {call_id_num}");
                let reject = format!(
                    "SIP/2.0 486 Busy Here\r\n\
                     {via_headers}\
                     From: {from}\r\n\
                     To: {to};tag={local_tag}\r\n\
                     Call-ID: {call_id_h}\r\n\
                     CSeq: {invite_cseq} INVITE\r\n\
                     User-Agent: {USER_AGENT}\r\n\
                     Content-Length: 0\r\n\r\n"
                );
                let _ = socket.try_send_to(reject.as_bytes(), src);
                return;
            }

            // Deny incoming calls
            if settings.deny_incoming == DenyIncomingMode::Always {
                info!("[SIP] Deny incoming active  rejecting call {call_id_num}");
                let reject = format!(
                    "SIP/2.0 603 Decline\r\n\
                     {via_headers}\
                     From: {from}\r\n\
                     To: {to};tag={local_tag}\r\n\
                     Call-ID: {call_id_h}\r\n\
                     CSeq: {invite_cseq} INVITE\r\n\
                     User-Agent: {USER_AGENT}\r\n\
                     Content-Length: 0\r\n\r\n"
                );
                let _ = socket.try_send_to(reject.as_bytes(), src);
                return;
            }

            // Call waiting  if disabled and there's already an active call, reject
            if !settings.call_waiting {
                let has_active = has_active_calls();
                if has_active {
                    info!("[SIP] Call waiting disabled  rejecting call {call_id_num}");
                    let reject = format!(
                        "SIP/2.0 486 Busy Here\r\n\
                         {via_headers}\
                         From: {from}\r\n\
                         To: {to};tag={local_tag}\r\n\
                         Call-ID: {call_id_h}\r\n\
                        CSeq: {invite_cseq} INVITE\r\n\
                         User-Agent: {USER_AGENT}\r\n\
                         Content-Length: 0\r\n\r\n"
                    );
                    let _ = socket.try_send_to(reject.as_bytes(), src);
                    return;
                }
            }

            // Single call mode  reject if there's already a call
            if settings.single_call_mode {
                let has_active = has_active_calls();
                if has_active {
                    info!("[SIP] Single call mode  rejecting call {call_id_num}");
                    let reject = format!(
                        "SIP/2.0 486 Busy Here\r\n\
                         {via_headers}\
                         From: {from}\r\n\
                         To: {to};tag={local_tag}\r\n\
                         Call-ID: {call_id_h}\r\n\
                        CSeq: {invite_cseq} INVITE\r\n\
                         User-Agent: {USER_AGENT}\r\n\
                         Content-Length: 0\r\n\r\n"
                    );
                    let _ = socket.try_send_to(reject.as_bytes(), src);
                    return;
                }
            }
        }

        // Validate the initial audio offer before alerting the user. The
        // answer paths repeat this check against fresh settings so a codec
        // preference change while ringing still fails closed.
        let negotiation_settings = self.get_current_settings().unwrap_or_default();
        let preferred_codecs = preferred_audio_codecs(&negotiation_settings);
        let Some((audio_security, incoming_sdp, initial_offer)) =
            super::sdes::AudioSecurity::incoming(
                &inbound_account.srtp,
                super::wire::is_tls(src),
                body,
            )
            .and_then(|(security, codec_sdp)| {
                let offer = negotiate_incoming_audio_offer(
                    &codec_sdp,
                    &extract_sdp_connection(&codec_sdp),
                    &preferred_codecs,
                    negotiation_settings.force_codec,
                )?;
                Some((security, codec_sdp, offer))
            })
        else {
            let response = build_invite_not_acceptable_response(
                &via_headers,
                from,
                to,
                &local_tag,
                call_id_h,
                invite_cseq,
            );
            if let Err(error) = socket.try_send_to(response.as_bytes(), src) {
                error!("[SIP] Failed to send early 488 for call {call_id_num}: {error}");
            }
            warn!("[SIP] Rejected incoming call {call_id_num}: unacceptable audio offer");
            return;
        };
        let initial_remote_rtp_addr = initial_offer.remote_addr;
        let initial_negotiated_codec = initial_offer.codec;
        let sdp = Some(incoming_sdp);

        let (ip, port) = self.signaling_contact(src);

        // Send 100 Trying
        let trying = format!(
            "SIP/2.0 100 Trying\r\n\
             {via_headers}\
             From: {from}\r\n\
             To: {to};tag={local_tag}\r\n\
             Call-ID: {call_id_h}\r\n\
               CSeq: {invite_cseq} INVITE\r\n\
             User-Agent: {USER_AGENT}\r\n\
             Content-Length: 0\r\n\r\n"
        );
        let _ = socket.try_send_to(trying.as_bytes(), src);

        // Send 180 Ringing
        let ringing = format!(
            "SIP/2.0 180 Ringing\r\n\
             {via_headers}\
             From: {from}\r\n\
             To: {to};tag={local_tag}\r\n\
             Call-ID: {call_id_h}\r\n\
               CSeq: {invite_cseq} INVITE\r\n\
             Contact: <sip:{local_user}@{ip}:{port}>\r\n\
             User-Agent: {USER_AGENT}\r\n\
             Content-Length: 0\r\n\r\n"
        );
        let _ = socket.try_send_to(ringing.as_bytes(), src);

        let now = crate::timestamps::now();
        let local_video_enabled = false;

        let remote_offered_video = sdp
            .as_deref()
            .map(sdp_has_active_video_media)
            .unwrap_or(false);

        let negotiated_video_codec = if local_video_enabled && remote_offered_video {
            sdp.as_deref()
                .and_then(parse_sdp_video_codec_with_preferences)
        } else {
            None
        };

        let timeout_response = format!(
            "SIP/2.0 480 Temporarily Unavailable\r\n\
             {via_headers}\
             From: {from}\r\n\
             To: {to};tag={local_tag}\r\n\
             Call-ID: {call_id_h}\r\n\
             CSeq: {invite_cseq} INVITE\r\n\
             User-Agent: {USER_AGENT}\r\n\
             Content-Length: 0\r\n\r\n"
        );

        let mut sip_call = SipCall {
            call_id: call_id_num,
            report: super::call_report::CallReportTrace::new(Instant::now()),
            direction: CallDirection::Incoming,
            remote_uri: remote_uri.clone(),
            remote_name: remote_name.clone(),
            remote_number: remote_number.clone(),
            remote_tag,
            local_tag: local_tag.clone(),
            call_id_header: call_id_h.to_string(),
            local_cseq: 1,
            incoming_invite_cseq: invite_cseq,
            remote_invite_cseq: invite_cseq,
            last_remote_bye_cseq: None,
            pending_answer: None,
            tls_answer_media: None,
            completed_acks: Default::default(),
            answer_cancel: None,
            last_rejected_invite_response: None,
            last_incoming_invite_response: Some(super::types::CachedInviteResponse {
                cseq: invite_cseq,
                response: ringing.clone(),
            }),
            local_hold: false,
            remote_hold: false,
            remote_media_direction: "sendrecv",
            pending_local_hold: None,
            local_invite: None,
            hold_transaction: None,
            termination: None,
            invite_provisional_received: false,
            terminal_retention_until: None,
            history_id: uuid::Uuid::new_v4().to_string(),
            confirmed_dialog_termination_sent: false,
            sdp_session_id: rand::random::<u32>(),
            sdp_session_ver: 1,
            state: CallState::Ringing,
            setup_deadline: Some(std::time::Instant::now() + INCOMING_RING_TIMEOUT),
            setup_timeout_response: Some(timeout_response),
            rtp_session: None,
            video_rtp_session: None,
            recording: None,
            started_at: Some(now),
            connected_at: None,
            history_recorded: false,
            account_id,
            registration_id: inbound_account.registration_id,
            incoming_invite_branch: Some(incoming_via_branch),
            local_user: local_user.clone(),
            local_domain: local_domain.clone(),
            remote_contact: extract_header(msg, "Contact").map(|s| s.to_string()),
            route_set: super::transfer::dialog_route_set_from_request(msg),
            pending_refer: None,
            refer_subscriptions_started: 0,
            last_remote_refer_notify_cseq: None,
            incoming_via: Some(via_headers.clone()),
            incoming_from: Some(from.to_string()),
            incoming_to: Some(to.to_string()),
            incoming_sdp: sdp,
            audio_security,
            media_error: None,
            remote_addr: Some(src),
            negotiated_remote_rtp_addr: Some(initial_remote_rtp_addr),
            negotiated_codec: initial_negotiated_codec,
            local_video_enabled,
            remote_offered_video,
            video_negotiated: negotiated_video_codec.is_some(),
            negotiated_video_codec,
        };

        sip_call.report.mark_stage(CallProgressStage::Ringing);
        self.calls.write().insert(call_id_num, sip_call);
        // Claim application audio ownership before an immediate auto-answer
        // can start RTP. This does not depend on frontend event timing.
        self.notify_media_claimed();
        self.emit_call_state(call_id_num, "ringing");

        try_send_sip_event(
            &self.event_tx,
            SipEvent::IncomingCall {
                call_id: call_id_num,
                remote_number,
                remote_name,
                remote_uri,
                remote_offered_video,
            },
        );

        // -- Auto-answer --
        if let Some(settings) = self.get_current_settings() {
            if WINDOWS_ALPHA_UNATTENDED_AUTO_ANSWER
                && settings.auto_answer == AutoAnswerMode::Always
            {
                let delay = settings.auto_answer_delay;
                let engine = Arc::downgrade(self);
                tokio::spawn(async move {
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_secs(delay as u64)).await;
                    }
                    if let Some(engine) = engine.upgrade() {
                        if let Some(settings) = engine.get_current_settings() {
                            let _ = engine
                                .answer_call(
                                    call_id_num,
                                    &settings,
                                    false,
                                    CallActionSource::AutoAnswer,
                                    Default::default(),
                                )
                                .await;
                        }
                    }
                });
            }
        }
    }

    fn handle_re_invite(
        &self,
        call_id: u32,
        msg: &str,
        src: SocketAddr,
        request_cseq: u32,
        body: &str,
    ) {
        let Some(socket) = &self.socket else { return };
        let via_headers = collect_via_headers(msg);
        let from = extract_header(msg, "From").unwrap_or_default();
        let to = extract_header(msg, "To").unwrap_or_default();
        let contact = extract_header(msg, "Contact").map(str::to_string);
        let call_id_h = extract_header(msg, "Call-ID").unwrap_or_default();
        let settings = self.get_current_settings().unwrap_or_default();
        let preferred_codecs = preferred_audio_codecs(&settings);
        let body = (!body.trim().is_empty()).then_some(body);

        let (existing_remote_rtp_addr, checked) = {
            let calls = self.calls.read();
            let Some(call) = calls.get(&call_id) else {
                return;
            };
            if call.audio_security.required()
                && (!super::wire::is_tls(src) || call.remote_addr != Some(src))
            {
                return;
            }
            (
                call.negotiated_remote_rtp_addr,
                body.and_then(|sdp| call.audio_security.remote_sdp(sdp, false)),
            )
        };
        let negotiation = checked.and_then(|checked| {
            let sdp = checked.codec_sdp.as_str();
            let remote_ip = extract_sdp_connection(sdp);
            if let Some(existing_remote_rtp_addr) = existing_remote_rtp_addr {
                negotiate_incoming_reinvite_audio_offer(
                    sdp,
                    &remote_ip,
                    existing_remote_rtp_addr,
                    &preferred_codecs,
                    settings.force_codec,
                )
            } else {
                negotiate_incoming_audio_offer(
                    sdp,
                    &remote_ip,
                    &preferred_codecs,
                    settings.force_codec,
                )
            }
        });

        let (ip, port) = self.signaling_contact(src);

        let (response_len, emitted_state) = {
            let mut calls = self.calls.write();
            let Some(call) = calls.get_mut(&call_id) else {
                return;
            };

            let established = call.connected_at.is_some()
                && !matches!(call.state, CallState::Idle | CallState::Disconnected);
            let (response, state_after) = if !established {
                (
                    build_in_dialog_invite_error_response(
                        481,
                        "Call/Transaction Does Not Exist",
                        &via_headers,
                        from,
                        to,
                        call_id_h,
                        request_cseq,
                    ),
                    None,
                )
            } else if call.pending_answer.is_some()
                || call.pending_refer.is_some()
                || call
                    .local_invite
                    .as_ref()
                    .is_some_and(LocalInviteOperation::is_pending_reinvite)
            {
                (
                    build_in_dialog_invite_error_response(
                        491,
                        "Request Pending",
                        &via_headers,
                        from,
                        to,
                        call_id_h,
                        request_cseq,
                    ),
                    None,
                )
            } else if let (Some(remote_offer), Some(rtp)) = (negotiation, call.rtp_session.clone())
            {
                let media_permissions = remote_offer.local_media_permissions;
                let answer_version = call.sdp_session_ver.saturating_add(1);
                let video_mline = body
                    .filter(|sdp| sdp_has_active_video_media(sdp))
                    .and_then(|_| build_rejected_video_mline(&settings));
                // Local hold remains an independent policy. If it is active,
                // advertise inactive while still applying the remote offer's
                // direction to the negotiated RTP permission layer.
                let answer_direction = if call.local_hold {
                    "inactive"
                } else {
                    remote_offer.answer_direction
                };
                let sdp = build_sdp_ex(
                    &call.audio_security,
                    &ip,
                    rtp.local_port(),
                    &[remote_offer.codec],
                    answer_direction,
                    call.sdp_session_id,
                    answer_version,
                    should_advertise_telephone_event(&settings),
                    video_mline.as_deref(),
                );
                let sdp = sdp.as_str();
                let mut response = format!(
                    "SIP/2.0 200 OK\r\n\
                     {via_headers}\
                     From: {from}\r\n\
                     To: {to}\r\n\
                     Call-ID: {call_id_h}\r\n\
                     CSeq: {request_cseq} INVITE\r\n\
                     Contact: <sip:{local_user}@{ip}:{port}>\r\n\
                     Content-Type: application/sdp\r\n\
                     User-Agent: {USER_AGENT}\r\n\
                     Content-Length: {sdp_len}\r\n\r\n{sdp}",
                    local_user = call.local_user.as_str(),
                    sdp_len = sdp.len(),
                );

                // Commit media only after the complete answer was accepted.
                // On send failure a repeated offer can be processed again.
                if !matches!(socket.try_send_to(response.as_bytes(), src), Ok(n) if n == response.len())
                {
                    zeroize::Zeroize::zeroize(&mut response);
                    warn!("[SIP] Re-INVITE answer send failed");
                    return;
                }
                call.sdp_session_ver = answer_version;
                call.pending_answer = Some(super::answer::PendingAnswer::new(
                    Instant::now(),
                    request_cseq,
                    src,
                ));
                rtp.set_media_permissions(false, false);
                if super::wire::is_stream(src) {
                    call.tls_answer_media =
                        Some(super::types::TlsAnswerMedia::Reinvite(remote_offer));
                } else {
                    rtp.set_remote_addr(remote_offer.remote_addr);
                    rtp.set_codec(remote_offer.codec);
                    rtp.set_media_permissions(
                        media_permissions.tx_enabled,
                        media_permissions.rx_enabled,
                    );
                }
                call.negotiated_remote_rtp_addr = Some(remote_offer.remote_addr);
                call.negotiated_codec = remote_offer.codec;
                call.remote_media_direction = remote_offer.remote_direction;
                call.remote_hold = media_permissions.remote_places_call_on_hold;
                call.remote_addr = Some(src);
                if let Some(contact) = &contact {
                    call.remote_contact = Some(contact.clone());
                }
                call.remote_offered_video = body.is_some_and(sdp_has_active_video_media);
                call.video_negotiated = false;
                call.negotiated_video_codec = None;
                Self::stop_video_session(call);
                let next_state = established_call_state(call.local_hold, call.remote_hold);
                call.state = next_state.clone();
                debug!(
                    "[SIP] Re-INVITE negotiated codec={} direction={}",
                    remote_offer.codec.name(),
                    remote_offer.remote_direction
                );
                (response, Some(next_state))
            } else {
                (
                    build_in_dialog_invite_error_response(
                        488,
                        "Not Acceptable Here",
                        &via_headers,
                        from,
                        to,
                        call_id_h,
                        request_cseq,
                    ),
                    None,
                )
            };

            call.remote_invite_cseq = request_cseq;
            let response_len = response.len();
            let cached = CachedInviteResponse {
                cseq: request_cseq,
                response,
            };
            if state_after.is_none() {
                let _ = socket.try_send_to(cached.response.as_bytes(), src);
                call.last_rejected_invite_response = Some(cached);
            } else {
                call.last_incoming_invite_response = Some(cached);
                call.last_rejected_invite_response = None;
            }
            (response_len, state_after)
        };

        match emitted_state {
            Some(CallState::OnHold) => self.emit_call_state(call_id, "onHold"),
            Some(CallState::Connected) => self.emit_call_state(call_id, "connected"),
            _ => {}
        }
        debug!(
            "[SIP] Sent re-INVITE response for call {call_id} ({} bytes)",
            response_len
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_invite_envelope_for_transport, InviteEnvelopeError, ParsedInviteEnvelope};

    fn parse_invite_envelope(msg: &str) -> Result<ParsedInviteEnvelope<'_>, InviteEnvelopeError> {
        parse_invite_envelope_for_transport(msg, "SIP/2.0/UDP")
    }
    use crate::sip::dialog::tests::request;
    use tokio::net::UdpSocket;

    fn invite(extra_headers: &str, body: &str) -> String {
        format!(
            "INVITE sip:1001@pbx.example SIP/2.0\r\n\
Via: SIP/2.0/UDP 192.0.2.10:5060;branch=z9hG4bK-invite\r\n\
Max-Forwards: 70\r\n\
From: <sip:1002@pbx.example>;tag=remote-tag\r\n\
To: <sip:1001@pbx.example>\r\n\
Call-ID: incoming-call\r\n\
CSeq: 1 INVITE\r\n\
Contact: <sip:1002@192.0.2.10:5060>\r\n\
Content-Type: application/sdp\r\n\
{extra_headers}Content-Length: {length}\r\n\r\n{body}",
            length = body.len(),
        )
    }

    async fn receive(peer: &UdpSocket) -> String {
        let mut bytes = [0; 2048];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), peer.recv(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        String::from_utf8(bytes[..n].to_vec()).unwrap()
    }

    #[tokio::test]
    async fn incoming_responses_keep_alias_display_names_and_header_parameters() {
        use crate::models::CallState;
        use crate::sip::dialog::tests::offline_dialog;
        use crate::sip::parsing::extract_single_header;
        let (engine, peer) = offline_dialog(CallState::Ringing).await;
        engine.calls.write().clear();
        let from = "\"Caller\" <sip:1002@pbx.example>;tag=remote-tag;custom=abc";
        let to = "\"Reception\" <sip:help@example.net>;custom=def";
        let body = "v=0\r\nc=IN IP4 127.0.0.1\r\nm=audio 4000 RTP/AVP 0\r\na=sendrecv\r\n";
        let packet = invite("", body)
            .replace(
                "INVITE sip:1001@pbx.example",
                "INVITE sip:alice@example.com",
            )
            .replace("<sip:1002@pbx.example>;tag=remote-tag", from)
            .replace("<sip:1001@pbx.example>", to);
        engine.handle_incoming_invite_or_reinvite(&packet, peer.local_addr().unwrap());
        let trying = receive(&peer).await;
        let ringing = receive(&peer).await;
        let id = engine.get_active_calls()[0].call_id;
        let tagged_to = format!("{to};tag={}", engine.calls.read()[&id].local_tag);
        engine.hangup_call(id).unwrap();
        let declined = receive(&peer).await;
        for (packet, code) in [(trying, 100), (ringing, 180), (declined, 486)] {
            assert!(packet.starts_with(&format!("SIP/2.0 {code} ")));
            assert_eq!(extract_single_header(&packet, "From"), Some(from));
            assert_eq!(
                extract_single_header(&packet, "To"),
                Some(tagged_to.as_str())
            );
        }
    }

    #[tokio::test]
    async fn initial_invite_retransmission_requires_the_original_top_branch() {
        use crate::models::CallState;
        use crate::sip::dialog::tests::offline_dialog;
        let (engine, peer) = offline_dialog(CallState::Ringing).await;
        engine.calls.write().clear();
        let src = peer.local_addr().unwrap();
        let body = "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 4000 RTP/AVP 0\r\na=sendrecv\r\n";
        let message = invite("", body).replace("1001@pbx.example", "alice@example.com");
        engine.handle_incoming_invite_or_reinvite(&message, src);
        assert!(receive(&peer).await.starts_with("SIP/2.0 100 "));
        let ringing = receive(&peer).await;
        assert!(ringing.starts_with("SIP/2.0 180 "));
        engine.handle_incoming_invite_or_reinvite(
            &message.replace("z9hG4bK-invite", "z9hG4bK-other"),
            src,
        );
        assert!(receive(&peer).await.starts_with("SIP/2.0 481 "));
        engine.handle_incoming_invite_or_reinvite(&message, src);
        assert_eq!(receive(&peer).await, ringing);
        assert_eq!(engine.get_active_calls().len(), 1);
        let call_id = engine.get_active_calls()[0].call_id;
        engine.hangup_call(call_id).unwrap();
        let declined = receive(&peer).await;
        assert!(declined.starts_with("SIP/2.0 486 "));
        engine.handle_incoming_invite_or_reinvite(&message, src);
        assert_eq!(receive(&peer).await, declined);
        assert!(engine.get_active_calls().is_empty());
    }

    #[tokio::test]
    async fn overlapping_reinvite_retains_the_pending_answer_and_its_own_rejection_after_ack() {
        use crate::models::CallState;
        use crate::sip::answer::PendingAnswer;
        use crate::sip::dialog::tests::offline_dialog;
        use crate::sip::types::CachedInviteResponse;
        let (engine, peer) = offline_dialog(CallState::Connected).await;
        let src = peer.local_addr().unwrap();
        let now = std::time::Instant::now();
        let response = "SIP/2.0 200 OK\r\nVia: SIP/2.0/UDP 192.0.2.10:5060;branch=z9hG4bK-dialog-1;rport\r\nCall-ID: dialog-call-id\r\nCSeq: 43 INVITE\r\nContent-Length: 0\r\n\r\n";
        {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            call.remote_invite_cseq = 43;
            call.last_incoming_invite_response = Some(CachedInviteResponse {
                cseq: 43,
                response: response.to_owned(),
            });
            call.pending_answer = Some(PendingAnswer::new(now, 43, src));
        }
        let original = request("INVITE", "Contact: <sip:bob@192.0.2.10>\r\n", "")
            .replace("42 INVITE", "43 INVITE");
        let overlap = original
            .replace("43 INVITE", "44 INVITE")
            .replace("z9hG4bK-dialog-1", "z9hG4bK-overlap");
        engine.handle_incoming_invite_or_reinvite(&overlap, src);
        let rejection = receive(&peer).await;
        assert!(rejection.starts_with("SIP/2.0 491 "));
        assert_eq!(engine.calls.read()[&1].remote_invite_cseq, 44);
        engine.handle_incoming_invite_or_reinvite(&original, src);
        assert_eq!(receive(&peer).await, response);
        engine.service_pending_answers(now + std::time::Duration::from_secs(1));
        assert_eq!(receive(&peer).await, response);
        let ack = request("ACK", "", "").replace("42 ACK", "43 ACK");
        engine.observe_invite_ack(&ack, src);
        assert!(engine.calls.read()[&1].pending_answer.is_none());
        engine.handle_incoming_invite_or_reinvite(&overlap, src);
        assert_eq!(receive(&peer).await, rejection);
        engine.handle_incoming_invite_or_reinvite(
            &overlap.replace("z9hG4bK-overlap", "z9hG4bK-other"),
            src,
        );
        assert!(receive(&peer).await.starts_with("SIP/2.0 481 "));
        assert_eq!(engine.calls.read()[&1].state, CallState::Connected);
        // A new transaction is no longer blocked on the earlier ACK. The
        // synthetic offer has no media, so normal negotiation rejects it.
        engine.handle_incoming_invite_or_reinvite(
            &overlap
                .replace("44 INVITE", "45 INVITE")
                .replace("z9hG4bK-overlap", "z9hG4bK-new"),
            src,
        );
        assert!(receive(&peer).await.starts_with("SIP/2.0 488 "));
        assert_eq!(engine.calls.read()[&1].remote_invite_cseq, 45);
    }

    #[tokio::test]
    async fn a_ringing_invite_declined_in_the_popup_keeps_its_first_end_source() {
        use crate::models::{
            CallActionSource, CallEndReason, CallHistoryType, CallProgressStage, CallState,
        };
        use crate::sip::dialog::tests::offline_dialog;
        let (engine, peer) = offline_dialog(CallState::Ringing).await;
        engine.calls.write().clear();
        let body = "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 4000 RTP/AVP 0\r\na=sendrecv\r\n";
        let message = invite("", body).replace("1001@pbx.example", "alice@example.com");
        engine.handle_incoming_invite_or_reinvite(&message, peer.local_addr().unwrap());
        let calls = engine.get_active_calls();
        assert_eq!(calls.len(), 1);
        let id = calls[0].call_id;
        assert_eq!(calls[0].state, CallState::Ringing);
        engine
            .hangup_call_from(id, CallActionSource::IncomingWindow)
            .unwrap();
        engine
            .hangup_call_from(id, CallActionSource::MainWindow)
            .unwrap();
        let (row, evidence, _) = engine.get_completed_call_history(id).unwrap();
        assert_eq!(row.call_type, CallHistoryType::Declined);
        assert_eq!(evidence.end_reason, CallEndReason::LocalDecline);
        assert_eq!(evidence.end_source, Some(CallActionSource::IncomingWindow));
        assert_eq!(evidence.answer_source, None);
        assert_eq!(evidence.furthest_stage, Some(CallProgressStage::Ringing));
    }

    #[test]
    fn via_transport_must_match_the_receiving_flow() {
        let udp = invite("", "v=0\r\n");
        for (via, flow) in [
            ("SIP/2.0/UDP", "192.0.2.1:5060"),
            ("SIP/2.0/TCP", "[fd43:5443::1]:5060"),
            ("SIP/2.0/TLS", "[fd43:5458::1]:5061"),
        ] {
            let expected = crate::sip::wire::via_protocol(flow.parse().unwrap());
            for protocol in ["SIP/2.0/UDP", "SIP/2.0/TCP", "SIP/2.0/TLS"] {
                let packet = udp.replace("SIP/2.0/UDP", protocol);
                assert_eq!(
                    parse_invite_envelope_for_transport(&packet, expected).is_ok(),
                    protocol == via
                );
            }
        }
    }

    #[test]
    fn strict_invite_envelope_accepts_a_complete_udp_sdp_offer() {
        let packet = invite("", "v=0\r\n");
        let parsed = parse_invite_envelope(&packet).unwrap();

        assert_eq!(parsed.call_id, "incoming-call");
        assert_eq!(parsed.cseq, 1);
        assert_eq!(parsed.body, "v=0\r\n");
    }

    #[test]
    fn strict_invite_envelope_rejects_header_smuggling_and_duplicates() {
        for suffix in [
            ";tag=",
            ";tag",
            ";tag missing",
            ";tag=one;TAG=two",
            ";tag=invalid tag",
        ] {
            let malformed = invite("", "v=0\r\n").replace(
                "To: <sip:1001@pbx.example>",
                &format!("To: <sip:1001@pbx.example>{suffix}"),
            );
            assert_eq!(
                parse_invite_envelope(&malformed).unwrap_err(),
                InviteEnvelopeError::BadRequest
            );
        }
        let ambiguous_via =
            invite("", "").replace("z9hG4bK-invite", "z9hG4bK-invite;BRANCH=z9hG4bK-two");
        assert_eq!(
            parse_invite_envelope(&ambiguous_via).unwrap_err(),
            InviteEnvelopeError::BadRequest
        );
        let body_header = invite("", "Call-ID: body-only\r\n");
        let missing_real_call_id = body_header.replacen("Call-ID: incoming-call\r\n", "", 1);
        assert_eq!(
            parse_invite_envelope(&missing_real_call_id).unwrap_err(),
            InviteEnvelopeError::BadRequest
        );

        let duplicate_to = invite("t: <sip:other@pbx.example>\r\n", "v=0\r\n");
        assert_eq!(
            parse_invite_envelope(&duplicate_to).unwrap_err(),
            InviteEnvelopeError::BadRequest
        );
    }

    #[test]
    fn strict_invite_envelope_rejects_bad_transport_hops_length_and_media_type() {
        let invalid_transport =
            invite("", "v=0\r\n").replacen("SIP/2.0/UDP ", "SIP/2.0/UDPevil ", 1);
        assert_eq!(
            parse_invite_envelope(&invalid_transport).unwrap_err(),
            InviteEnvelopeError::BadRequest
        );

        let no_hops = invite("", "v=0\r\n").replacen("Max-Forwards: 70", "Max-Forwards: 0", 1);
        assert_eq!(
            parse_invite_envelope(&no_hops).unwrap_err(),
            InviteEnvelopeError::TooManyHops
        );

        let bad_length =
            invite("", "v=0\r\n").replacen("Content-Length: 5", "Content-Length: 4", 1);
        assert_eq!(
            parse_invite_envelope(&bad_length).unwrap_err(),
            InviteEnvelopeError::BadRequest
        );

        let unsupported = invite("", "v=0\r\n").replacen(
            "Content-Type: application/sdp",
            "Content-Type: application/json",
            1,
        );
        assert_eq!(
            parse_invite_envelope(&unsupported).unwrap_err(),
            InviteEnvelopeError::UnsupportedMediaType
        );
    }
}
