use std::net::SocketAddr;

use tracing::{debug, info};

use crate::models::{CallDirection, CallEndReason, CallState};

use super::parsing::{
    collect_via_headers, extract_header, extract_param, extract_single_header, extract_tag_from_to,
    extract_uri_from_contact,
};
use super::transaction::{build_stateless_response, generate_branch};
use super::types::{claim_confirmed_dialog_termination, SipCall};
use super::SipEngine;
use super::USER_AGENT;

#[derive(Debug)]
struct ParsedDialogRequest<'a> {
    call_id: &'a str,
    from: &'a str,
    to: &'a str,
    cseq: u32,
    cseq_header: &'a str,
    via_headers: String,
    via_branch: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DialogRequestError {
    BadRequest,
    TooManyHops,
}

impl DialogRequestError {
    fn response(self) -> (u16, &'static str) {
        match self {
            Self::BadRequest => (400, "Bad Request"),
            Self::TooManyHops => (483, "Too Many Hops"),
        }
    }
}

#[cfg(test)]
fn parse_dialog_request<'a>(
    msg: &'a str,
    expected_method: &str,
) -> Result<ParsedDialogRequest<'a>, DialogRequestError> {
    parse_dialog_request_on(msg, expected_method, "SIP/2.0/UDP")
}

fn parse_dialog_request_on<'a>(
    msg: &'a str,
    expected_method: &str,
    expected_via: &str,
) -> Result<ParsedDialogRequest<'a>, DialogRequestError> {
    let (headers, body) = msg
        .split_once("\r\n\r\n")
        .ok_or(DialogRequestError::BadRequest)?;
    let mut request_parts = headers
        .lines()
        .next()
        .ok_or(DialogRequestError::BadRequest)?
        .split_whitespace();
    let method = request_parts.next().ok_or(DialogRequestError::BadRequest)?;
    let request_uri = request_parts.next().ok_or(DialogRequestError::BadRequest)?;
    let version = request_parts.next().ok_or(DialogRequestError::BadRequest)?;
    let valid_uri = if expected_method == "ACK" {
        request_uri.split_once(':').is_some_and(|(scheme, _)| {
            scheme.eq_ignore_ascii_case("sip") || scheme.eq_ignore_ascii_case("sips")
        })
    } else {
        request_uri.starts_with("sip:") || request_uri.starts_with("sips:")
    };
    if request_parts.next().is_some()
        || method != expected_method
        || !valid_uri
        || version != "SIP/2.0"
    {
        return Err(DialogRequestError::BadRequest);
    }

    let call_id = extract_single_header(msg, "Call-ID").ok_or(DialogRequestError::BadRequest)?;
    let from = extract_single_header(msg, "From").ok_or(DialogRequestError::BadRequest)?;
    let to = extract_single_header(msg, "To").ok_or(DialogRequestError::BadRequest)?;
    let cseq_header = extract_single_header(msg, "CSeq").ok_or(DialogRequestError::BadRequest)?;
    let max_forwards = extract_single_header(msg, "Max-Forwards")
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or(DialogRequestError::BadRequest)?;
    if max_forwards == 0 {
        return Err(DialogRequestError::TooManyHops);
    }
    let content_length = match extract_single_header(msg, "Content-Length") {
        Some(value) => value
            .parse::<usize>()
            .map_err(|_| DialogRequestError::BadRequest)?,
        // A UDP datagram supplies its own boundary. An empty ACK may omit the
        // length, while duplicate (including compact) or malformed fields must fail.
        None if expected_via == "SIP/2.0/UDP"
            && expected_method == "ACK"
            && extract_header(msg, "Content-Length").is_none() =>
        {
            0
        }
        None => return Err(DialogRequestError::BadRequest),
    };
    if content_length != body.len() || content_length != 0 {
        return Err(DialogRequestError::BadRequest);
    }
    if call_id.is_empty() || call_id.len() > 256 || from.len() > 1024 || to.len() > 1024 {
        return Err(DialogRequestError::BadRequest);
    }

    let mut cseq_parts = cseq_header.split_whitespace();
    let cseq = cseq_parts
        .next()
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or(DialogRequestError::BadRequest)?;
    if cseq == 0 || cseq_parts.next() != Some(expected_method) || cseq_parts.next().is_some() {
        return Err(DialogRequestError::BadRequest);
    }

    let top_via = extract_header(msg, "Via").ok_or(DialogRequestError::BadRequest)?;
    if top_via.split_whitespace().next().map_or(true, |transport| {
        !transport.eq_ignore_ascii_case(expected_via)
    }) {
        return Err(DialogRequestError::BadRequest);
    }
    let via_branch = extract_param(top_via, "branch").ok_or(DialogRequestError::BadRequest)?;
    if !via_branch.starts_with("z9hG4bK") || via_branch.len() > 128 {
        return Err(DialogRequestError::BadRequest);
    }
    let via_headers = collect_via_headers(msg);
    if via_headers.is_empty() {
        return Err(DialogRequestError::BadRequest);
    }

    Ok(ParsedDialogRequest {
        call_id,
        from,
        to,
        cseq,
        cseq_header,
        via_headers,
        via_branch,
    })
}

impl SipEngine {
    pub(super) fn observe_invite_ack(&self, msg: &str, src: SocketAddr) {
        let Ok(request) = parse_dialog_request_on(msg, "ACK", super::wire::via_protocol(src))
        else {
            return;
        };
        let remote_tag = extract_tag_from_to(request.from);
        let local_tag = extract_tag_from_to(request.to);
        if remote_tag.is_empty() || local_tag.is_empty() {
            return;
        }
        if let Some(call) = self.calls.write().values_mut().find(|call| {
            call.call_id_header == request.call_id
                && call.remote_tag == remote_tag
                && call.local_tag == local_tag
                && call.pending_answer.as_ref().is_some_and(|answer| {
                    answer.cseq == request.cseq
                        && super::wire::matches_peer(answer.destination, src)
                        && (!answer.rejected
                            || call.incoming_invite_branch.as_ref() == Some(&request.via_branch))
                })
        }) {
            let Some(answer) = call.pending_answer.take() else {
                return;
            };
            if answer.rejected {
                return;
            }
            if call.direction == CallDirection::Incoming
                && call.incoming_invite_cseq == request.cseq
            {
                call.report.acknowledge(std::time::Instant::now());
            }
            if answer.bye_requested {
                call.last_incoming_invite_response = None;
                self.send_bye_for_confirmed_dialog(call, answer.destination);
            } else if super::wire::is_stream(answer.destination) {
                call.activate_tls_answer_on_ack();
            }
        }
    }

    fn is_known_dialog_peer(&self, source: SocketAddr) -> bool {
        self.is_trusted_signaling_peer(source)
            || self.calls.read().values().any(|call| {
                call.remote_addr
                    .is_some_and(|remote| super::wire::matches_peer(remote, source))
            })
    }

    pub(super) fn handle_incoming_bye(&self, msg: &str, src: SocketAddr) {
        let Some(socket) = &self.socket else { return };
        if !self.is_known_dialog_peer(src) {
            return;
        }
        let parsed = match parse_dialog_request_on(msg, "BYE", super::wire::via_protocol(src)) {
            Ok(parsed) => parsed,
            Err(error) => {
                let (status, reason) = error.response();
                if let Some(response) = build_stateless_response(msg, status, reason) {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
                return;
            }
        };
        let from_tag = extract_tag_from_to(parsed.from);
        let to_tag = extract_tag_from_to(parsed.to);
        if from_tag.is_empty() || to_tag.is_empty() {
            if let Some(response) = build_stateless_response(msg, 400, "Bad Request") {
                let _ = socket.try_send_to(response.as_bytes(), src);
            }
            return;
        }
        let ok_response = build_stateless_response(msg, 200, "OK");

        enum ByeOutcome {
            Terminated(u32, super::call_report::EndedCallMedia),
            Retransmission,
            NoDialog,
        }
        let outcome = {
            let mut calls = self.calls.write();
            let Some((call_id, call)) = calls.iter_mut().find(|(_, call)| {
                call.call_id_header == parsed.call_id
                    && call.remote_tag == from_tag
                    && call.local_tag == to_tag
                    && call
                        .remote_addr
                        .is_some_and(|remote| super::wire::matches_peer(remote, src))
            }) else {
                if let Some(response) = build_stateless_response(msg, 481, "Call Does Not Exist") {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
                return;
            };

            if call.state == CallState::Disconnected
                && parsed.cseq > call.remote_invite_cseq
                && call
                    .pending_answer
                    .as_ref()
                    .is_some_and(|answer| answer.bye_requested)
            {
                // A remote BYE crossed a local hangup while we were waiting
                // for ACK. Reply, but never send a second BYE or event.
                call.pending_answer = None;
                call.last_incoming_invite_response = None;
                call.last_remote_bye_cseq = Some(parsed.cseq);
                ByeOutcome::Retransmission
            } else if call.state == CallState::Disconnected
                && call.last_remote_bye_cseq == Some(parsed.cseq)
            {
                ByeOutcome::Retransmission
            } else if !matches!(call.state, CallState::Connected | CallState::OnHold)
                || parsed.cseq <= call.remote_invite_cseq
            {
                ByeOutcome::NoDialog
            } else {
                call.remote_invite_cseq = parsed.cseq;
                call.last_remote_bye_cseq = Some(parsed.cseq);
                call.setup_deadline = None;
                let media = call.detach_ended_media(CallEndReason::RemoteBye, None);
                call.terminal_retention_until =
                    Some(std::time::Instant::now() + std::time::Duration::from_secs(64));
                ByeOutcome::Terminated(*call_id, media)
            }
        };

        match outcome {
            ByeOutcome::Terminated(call_id, media) => {
                if let Some(response) = ok_response {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
                self.emit_call_state(call_id, "disconnected");
                media.stop();
                info!("[SIP] Call {call_id} ended by remote BYE");
            }
            ByeOutcome::Retransmission => {
                if let Some(response) = ok_response {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
            ByeOutcome::NoDialog => {
                if let Some(response) = build_stateless_response(msg, 481, "Call Does Not Exist") {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
        }
    }

    pub(super) fn handle_incoming_cancel(&self, msg: &str, src: SocketAddr) {
        let Some(socket) = &self.socket else { return };
        if !self.is_known_dialog_peer(src) {
            return;
        }
        let parsed = match parse_dialog_request_on(msg, "CANCEL", super::wire::via_protocol(src)) {
            Ok(parsed) => parsed,
            Err(error) => {
                let (status, reason) = error.response();
                if let Some(response) = build_stateless_response(msg, status, reason) {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
                return;
            }
        };
        let from_tag = extract_tag_from_to(parsed.from);
        if from_tag.is_empty() || !matches!(super::parsing::validated_tag(parsed.to), Ok(None)) {
            if let Some(response) = build_stateless_response(msg, 400, "Bad Request") {
                let _ = socket.try_send_to(response.as_bytes(), src);
            }
            return;
        }

        enum CancelResult {
            Terminated {
                call_id: u32,
                cancel_ok: String,
                invite_487: String,
                invite_destination: SocketAddr,
            },
            FinalAlreadySent {
                cancel_ok: String,
            },
            NoTransaction,
        }

        let result = {
            let mut calls = self.calls.write();
            match calls.iter_mut().find(|(_, call)| {
                call.direction == crate::models::CallDirection::Incoming
                    && call.call_id_header == parsed.call_id
                    && call.incoming_invite_cseq == parsed.cseq
                    && call.incoming_invite_branch.as_deref() == Some(&parsed.via_branch)
                    && call.remote_tag == from_tag
                    && call
                        .remote_addr
                        .is_some_and(|remote| super::wire::matches_peer(remote, src))
            }) {
                None => CancelResult::NoTransaction,
                Some((call_id, call)) => {
                    let cancel_to = format!("{};tag={}", parsed.to, call.local_tag);
                    let cancel_ok = format!(
                        "SIP/2.0 200 OK\r\n{via_headers}From: {from}\r\nTo: {cancel_to}\r\nCall-ID: {call_id_h}\r\nCSeq: {cancel_cseq}\r\nUser-Agent: {USER_AGENT}\r\nContent-Length: 0\r\n\r\n",
                        via_headers = parsed.via_headers,
                        from = parsed.from,
                        call_id_h = parsed.call_id,
                        cancel_cseq = parsed.cseq_header,
                    );
                    if !matches!(call.state, CallState::Ringing | CallState::Connecting) {
                        CancelResult::FinalAlreadySent { cancel_ok }
                    } else {
                        let invite_via =
                            call.incoming_via.as_deref().unwrap_or(&parsed.via_headers);
                        let invite_from = call.incoming_from.as_deref().unwrap_or(parsed.from);
                        let invite_to = call.incoming_to.as_deref().unwrap_or(parsed.to);
                        let invite_487 = format!(
                            "SIP/2.0 487 Request Terminated\r\n\
                             {invite_via}\
                             From: {invite_from}\r\n\
                             To: {invite_to};tag={local_tag}\r\n\
                             Call-ID: {call_id_h}\r\n\
                             CSeq: {invite_cseq} INVITE\r\n\
                             User-Agent: {USER_AGENT}\r\n\
                             Content-Length: 0\r\n\r\n",
                            local_tag = call.local_tag,
                            call_id_h = call.call_id_header,
                            invite_cseq = call.incoming_invite_cseq,
                        );
                        let invite_destination = call.remote_addr.unwrap_or(src);

                        call.setup_deadline = None;
                        call.disconnect(CallEndReason::RemoteCancel, None);
                        call.terminal_retention_until =
                            Some(std::time::Instant::now() + std::time::Duration::from_secs(64));
                        call.cache_initial_rejection(
                            invite_487.clone(),
                            invite_destination,
                            std::time::Instant::now(),
                        );
                        CancelResult::Terminated {
                            call_id: *call_id,
                            cancel_ok,
                            invite_487,
                            invite_destination,
                        }
                    }
                }
            }
        };

        match result {
            CancelResult::Terminated {
                call_id,
                cancel_ok,
                invite_487,
                invite_destination,
            } => {
                let _ = socket.try_send_to(cancel_ok.as_bytes(), src);
                let _ = socket.try_send_to(invite_487.as_bytes(), invite_destination);
                self.emit_call_state(call_id, "disconnected");
                info!("[SIP] Call {call_id} cancelled by remote");
            }
            CancelResult::FinalAlreadySent { cancel_ok } => {
                let _ = socket.try_send_to(cancel_ok.as_bytes(), src);
            }
            CancelResult::NoTransaction => {
                if let Some(response) = build_stateless_response(msg, 481, "Call Does Not Exist") {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
        }
    }

    // ---------- ACK ----------

    pub(super) fn send_bye_for_confirmed_dialog(&self, call: &mut SipCall, dest: SocketAddr) {
        let Some(socket) = &self.socket else { return };
        if let Some(answer) = &mut call.pending_answer {
            // RFC 3261 section 15. A callee cannot send BYE before the
            // initial ACK arrives or the server transaction times out.
            if call.direction == CallDirection::Incoming && answer.cseq == call.incoming_invite_cseq
            {
                answer.bye_requested = true;
                return;
            }
        }
        let request_uri = call
            .remote_contact
            .as_deref()
            .and_then(extract_uri_from_contact)
            .unwrap_or_else(|| call.remote_uri.clone());
        let Ok(routing) = super::transfer::dialog_request_routing(&request_uri, &call.route_set)
        else {
            return;
        };
        if !claim_confirmed_dialog_termination(&mut call.confirmed_dialog_termination_sent) {
            return;
        }
        let ip = self.contact_ip();
        let port = self.local_port();
        let branch = generate_branch();

        let Some(cseq) = call.local_cseq.checked_add(1) else {
            return;
        };
        call.local_cseq = cseq;

        let request_uri = routing.request_uri;
        let route_headers = routing.route_headers;

        let to_tag = if call.remote_tag.is_empty() {
            String::new()
        } else {
            format!(";tag={}", call.remote_tag)
        };

        let bye = format!(
            "BYE {request_uri} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
             Max-Forwards: 70\r\n\
             {route_headers}\
             From: <sip:{user}@{domain}>;tag={local_tag}\r\n\
             To: <{remote_uri}>{to_tag}\r\n\
             Call-ID: {call_id_h}\r\n\
             CSeq: {cseq} BYE\r\n\
             User-Agent: {USER_AGENT}\r\n\
             Content-Length: 0\r\n\r\n",
            user = call.local_user.as_str(),
            domain = call.local_domain.as_str(),
            local_tag = call.local_tag.as_str(),
            remote_uri = call.remote_uri.as_str(),
            call_id_h = call.call_id_header.as_str(),
            rport = self.via_rport_param(),
        );

        let transaction = super::transaction::NonInviteTransaction::new(
            bye,
            dest,
            "BYE",
            cseq,
            branch,
            std::time::Instant::now(),
            false,
        );
        transaction.send(socket);
        call.termination = Some(transaction);
        call.terminal_retention_until =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(64));
        debug!("[SIP] Sent BYE for confirmed dialog");
    }

    pub(super) fn build_dialog_ack(&self, call: &SipCall, invite_cseq: u32) -> Option<String> {
        let ip = self.contact_ip();
        let port = self.local_port();
        let branch = generate_branch();

        let request_uri = call
            .remote_contact
            .as_deref()
            .and_then(extract_uri_from_contact)
            .unwrap_or_else(|| call.remote_uri.clone());
        let routing =
            super::transfer::dialog_request_routing(&request_uri, &call.route_set).ok()?;
        let request_uri = routing.request_uri;
        let route_headers = routing.route_headers;

        let to_tag = if call.remote_tag.is_empty() {
            String::new()
        } else {
            format!(";tag={}", call.remote_tag)
        };

        let ack = format!(
            "ACK {request_uri} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
             Max-Forwards: 70\r\n\
             {route_headers}\
             From: <sip:{user}@{domain}>;tag={local_tag}\r\n\
             To: <{remote_uri}>{to_tag}\r\n\
             Call-ID: {call_id_h}\r\n\
             CSeq: {invite_cseq} ACK\r\n\
             User-Agent: {USER_AGENT}\r\n\
             Content-Length: 0\r\n\r\n",
            user = call.local_user,
            domain = call.local_domain,
            local_tag = call.local_tag,
            remote_uri = call.remote_uri,
            call_id_h = call.call_id_header,
            rport = self.via_rport_param(),
        );

        Some(ack)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::{hold, inbound};
    use super::*;
    use crate::models::{CallDirection, DtmfPayload};
    use std::sync::Arc;
    use std::time::Instant;
    use tokio::net::UdpSocket;

    pub(in crate::sip) async fn offline_dialog(state: CallState) -> (Arc<SipEngine>, UdpSocket) {
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut engine = SipEngine::without_transport_for_test();
        engine.socket = Some(Arc::new(
            UdpSocket::bind("127.0.0.1:0").await.unwrap().into(),
        ));
        engine.socket.as_ref().unwrap().writable().await.unwrap();
        let (mut call, _completion) = hold::tests::pending_call(Instant::now());
        call.state = state;
        call.account_id = "account-1".into();
        call.direction = CallDirection::Incoming;
        call.call_id_header = "dialog-call-id".into();
        call.remote_tag = "remote-tag".into();
        call.local_tag = "local-tag".into();
        call.incoming_invite_cseq = 42;
        call.remote_invite_cseq = 41;
        call.incoming_invite_branch = Some("z9hG4bK-dialog-1".into());
        call.remote_addr = Some(peer.local_addr().unwrap());
        call.hold_transaction = None;
        call.local_invite = None;
        call.pending_local_hold = None;
        engine.calls.write().insert(call.call_id, call);
        let mut context = inbound::tests::context("alice", "example.com", "127.0.0.1", true, false);
        context.server_addr = Some(peer.local_addr().unwrap());
        engine
            .registered_accounts
            .write()
            .insert("account-1".into(), context);
        (Arc::new(engine), peer)
    }

    #[tokio::test]
    async fn uppercase_dialog_target_from_response_routes_ack_info_and_bye() {
        use crate::rtp::codec::CodecType;

        let (engine, peer) = offline_dialog(CallState::Dialing).await;
        let dest = peer.local_addr().unwrap();
        let sdp = "v=0\r\no=peer 1 1 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 40000 RTP/AVP 0\r\na=rtpmap:0 PCMU/8000\r\na=sendrecv\r\n";
        let response = format!(
            "SIP/2.0 200 OK\r\nVia: SIP/2.0/UDP 127.0.0.1:5060;branch=z9hG4bK-uppercase\r\nFrom: <sip:local@example.invalid>;tag=local-tag\r\nTo: <sip:peer@example.invalid>;tag=remote-tag\r\nCall-ID: dialog-call-id\r\nCSeq: 42 INVITE\r\nContact: <SIP:peer@127.0.0.1:{}>\r\nRecord-Route: <SIP:127.0.0.1:{};lr>\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{sdp}",
            dest.port(),
            dest.port(),
            sdp.len()
        );
        {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            call.direction = CallDirection::Outgoing;
            call.connected_at = None;
            call.pending_local_hold = None;
            call.local_cseq = 42;
            call.local_invite = Some(super::super::types::LocalInviteOperation::new(
                super::super::types::LocalInvitePurpose::Initial,
                vec![CodecType::PCMU],
                42,
                "z9hG4bK-uppercase".into(),
                "sip:peer@example.invalid".into(),
                dest,
            ));
        }
        engine.handle_invite_response(&response, 200, dest);
        {
            let calls = engine.calls.read();
            let call = calls.get(&1).unwrap();
            assert_eq!(call.state, CallState::Connected);
            let target = extract_uri_from_contact(call.remote_contact.as_deref().unwrap()).unwrap();
            // Hold/re-INVITE uses this same routing step before preparing SDP.
            let routing =
                super::super::transfer::dialog_request_routing(&target, &call.route_set).unwrap();
            assert_eq!(
                routing.request_uri,
                format!("SIP:peer@127.0.0.1:{}", dest.port())
            );
            assert_eq!(
                routing.next_hop_uri,
                format!("SIP:127.0.0.1:{};lr", dest.port())
            );
            assert!(routing.route_headers.contains("Route: <SIP:127.0.0.1:"));
        }

        let mut datagram = [0u8; 2048];
        let (length, _) = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            peer.recv_from(&mut datagram),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(std::str::from_utf8(&datagram[..length])
            .unwrap()
            .starts_with("ACK SIP:peer@"));

        engine
            .send_dtmf(&DtmfPayload {
                call_id: 1,
                digits: "5".into(),
            })
            .unwrap();
        let (length, _) = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            peer.recv_from(&mut datagram),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(std::str::from_utf8(&datagram[..length])
            .unwrap()
            .starts_with("INFO SIP:peer@"));

        {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            engine.send_bye_for_confirmed_dialog(call, dest);
            assert!(call.confirmed_dialog_termination_sent);
        }
        let (length, _) = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            peer.recv_from(&mut datagram),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(std::str::from_utf8(&datagram[..length])
            .unwrap()
            .starts_with("BYE SIP:peer@"));
    }

    #[tokio::test]
    async fn late_uppercase_contact_after_cancel_still_gets_ack_and_bye() {
        use crate::rtp::codec::CodecType;

        let (engine, peer) = offline_dialog(CallState::Disconnected).await;
        let dest = peer.local_addr().unwrap();
        let response = format!(
            "SIP/2.0 200 OK\r\nVia: SIP/2.0/UDP 127.0.0.1:5060;branch=z9hG4bK-late\r\nFrom: <sip:local@example.invalid>;tag=local-tag\r\nTo: <sip:peer@example.invalid>;tag=remote-tag\r\nCall-ID: dialog-call-id\r\nCSeq: 42 INVITE\r\nContact: <SIP:peer@127.0.0.1:{}>\r\nContent-Length: 0\r\n\r\n",
            dest.port()
        );
        {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            call.direction = CallDirection::Outgoing;
            call.connected_at = None;
            call.local_invite = Some(super::super::types::LocalInviteOperation::new(
                super::super::types::LocalInvitePurpose::Initial,
                vec![CodecType::PCMU],
                42,
                "z9hG4bK-late".into(),
                "sip:peer@example.invalid".into(),
                dest,
            ));
            call.termination = Some(super::super::transaction::NonInviteTransaction::new(
                "synthetic CANCEL".into(),
                dest,
                "CANCEL",
                42,
                "z9hG4bK-cancel".into(),
                Instant::now(),
                false,
            ));
        }

        engine.handle_invite_response(&response, 200, dest);
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
        assert!(engine.calls.read()[&1].confirmed_dialog_termination_sent);

        let mut datagram = [0u8; 2048];
        for method in ["ACK SIP:peer@", "BYE SIP:peer@"] {
            let (length, _) = tokio::time::timeout(
                std::time::Duration::from_secs(1),
                peer.recv_from(&mut datagram),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(std::str::from_utf8(&datagram[..length])
                .unwrap()
                .starts_with(method));
        }
    }

    #[tokio::test]
    async fn call_report_keeps_only_the_initial_answer_ack_from_the_matching_dialog_peer() {
        use crate::models::AnswerAckStatus;
        let ack = request("ACK", "", "");
        let no_length = ack
            .replace("ACK sip:", "ACK SIP:")
            .replace("Content-Length: 0\r\n", "");
        for valid_ack in [None, Some(ack.as_str()), Some(no_length.as_str())] {
            let (engine, peer) = offline_dialog(CallState::OnHold).await;
            let peer_addr = peer.local_addr().unwrap();
            {
                let mut calls = engine.calls.write();
                let call = calls.get_mut(&1).unwrap();
                let sent = Instant::now();
                call.report.initial_answer_sent(sent);
                call.pending_answer =
                    Some(crate::sip::answer::PendingAnswer::new(sent, 42, peer_addr));
            }
            for invalid in [
                ack.replace("dialog-call-id", "another-call"),
                ack.replace("tag=local-tag", "tag=wrong"),
                ack.replace("tag=remote-tag", "tag=wrong"),
                ack.replace("CSeq: 42 ACK", "CSeq: 43 ACK"),
                ack.replace("Content-Length: 0", "Content-Length: 1"),
                ack.replace("Content-Length: 0", "Content-Length: 0\r\nl: 0"),
                ack.replace("Content-Length: 0", "l: invalid"),
                format!("{no_length}x"),
            ] {
                engine.observe_invite_ack(&invalid, peer_addr);
            }
            engine.observe_invite_ack(&ack, "192.0.2.99:5060".parse().unwrap());
            if let Some(valid) = valid_ack {
                engine.observe_invite_ack(valid, peer_addr);
                engine.observe_invite_ack(valid, peer_addr);
            }
            assert!(engine.get_completed_call_history(1).is_none());
            engine.hangup_call(1).unwrap();
            let (_, evidence, staged) = engine.get_completed_call_history(1).unwrap();
            assert_eq!(evidence.end_reason, CallEndReason::LocalHangup);
            assert_eq!(
                evidence.answer_ack,
                if valid_ack.is_some() {
                    AnswerAckStatus::Received
                } else {
                    AnswerAckStatus::Unconfirmed
                }
            );
            engine.observe_invite_ack(&ack, peer_addr);
            engine.handle_incoming_bye(&request("BYE", "", ""), peer_addr);
            assert_eq!(engine.get_completed_call_history(1).unwrap().1, evidence);
            // The event owns its snapshot even if a new call reclaims this dialog.
            assert_eq!(engine.unstaged_completed_call_ids(), [1]);
            let event = engine.event_rx().lock().await.try_recv().unwrap();
            let crate::sip::SipEvent::CallState {
                completed_history: Some(history),
                ..
            } = event
            else {
                panic!("missing terminal call history")
            };
            assert_eq!(history.1, evidence);
            assert!(Arc::ptr_eq(&history.2, &staged));
            engine.mark_call_history_recorded(1);
            assert!(engine.unstaged_completed_call_ids().is_empty());
            engine.calls.write().remove(&1);
            assert!(!history.2.is_staged());
        }
    }

    #[tokio::test]
    async fn call_report_distinguishes_a_local_302_from_a_confirmed_transfer() {
        let (engine, peer) = offline_dialog(CallState::Ringing).await;
        {
            let mut calls = engine.calls.write();
            let call = calls.get_mut(&1).unwrap();
            call.connected_at = None;
            call.incoming_via = Some(collect_via_headers(&request("INVITE", "", "")));
        }
        engine
            .redirect_incoming_call(
                &crate::models::IncomingRedirectPayload {
                    call_id: 1,
                    target_number: "1002".into(),
                },
                crate::models::CallActionSource::IncomingWindow,
            )
            .unwrap();
        let mut packet = [0u8; 2048];
        let (bytes, _) = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            peer.recv_from(&mut packet),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(packet[..bytes].starts_with(b"SIP/2.0 302 "));
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.end_reason, CallEndReason::LocalRedirect);
        assert_eq!(
            evidence.end_source,
            Some(crate::models::CallActionSource::IncomingWindow)
        );
        assert_eq!(evidence.sip_status, None);
    }

    #[tokio::test]
    async fn offline_dialog_bye_survives_unregister_and_duplicate() {
        for state in [CallState::Connected, CallState::OnHold] {
            for remove_registration in [false, true] {
                let (engine, peer) = offline_dialog(state.clone()).await;
                engine.unregister_account("account-1");
                if remove_registration {
                    engine.registered_accounts.write().clear();
                }
                assert!(!engine.is_trusted_signaling_peer(peer.local_addr().unwrap()));
                engine.handle_incoming_bye(&request("BYE", "", ""), peer.local_addr().unwrap());
                assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
                assert_eq!(engine.calls.read()[&1].last_remote_bye_cseq, Some(42));
                let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
                assert_eq!(evidence.end_reason, CallEndReason::RemoteBye);
                let emitted = engine.pending_events.read().len();
                engine.handle_incoming_bye(&request("BYE", "", ""), peer.local_addr().unwrap());
                assert_eq!(engine.pending_events.read().len(), emitted);
            }
        }
    }

    #[tokio::test]
    async fn offline_dialog_rejects_wrong_identity_stale_cseq_and_peer() {
        let (engine, peer) = offline_dialog(CallState::Connected).await;
        engine.registered_accounts.write().clear();
        let valid = request("BYE", "", "");
        for invalid in [
            valid.replace("dialog-call-id", "other-call-id"),
            valid.replace("tag=remote-tag", "tag=other-remote"),
            valid.replace("tag=local-tag", "tag=other-local"),
            valid.replace("CSeq: 42 BYE", "CSeq: 41 BYE"),
            valid.replace("CSeq: 42 BYE", "CSeq: 42 CANCEL"),
        ] {
            engine.handle_incoming_bye(&invalid, peer.local_addr().unwrap());
            assert_eq!(engine.calls.read()[&1].state, CallState::Connected);
        }
        engine.handle_incoming_bye(&valid, "192.0.2.99:5060".parse().unwrap());
        assert_eq!(engine.calls.read()[&1].state, CallState::Connected);
        assert_eq!(engine.calls.read()[&1].last_remote_bye_cseq, None);
        engine.handle_incoming_bye(&valid, peer.local_addr().unwrap());
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
    }

    #[tokio::test]
    async fn offline_dialog_cancel_finishes_existing_ringing_transaction() {
        let (engine, peer) = offline_dialog(CallState::Ringing).await;
        engine.calls.write().get_mut(&1).unwrap().connected_at = None;
        engine.unregister_account("account-1");
        engine.registered_accounts.write().clear();
        let cancel = request("CANCEL", "", "").replace(";tag=local-tag\r\nCall-ID", "\r\nCall-ID");
        engine.handle_incoming_cancel(
            &cancel.replace("z9hG4bK-dialog-1", "z9hG4bK-other"),
            peer.local_addr().unwrap(),
        );
        assert_eq!(engine.calls.read()[&1].state, CallState::Ringing);
        engine.handle_incoming_cancel(&cancel, peer.local_addr().unwrap());
        assert_eq!(engine.calls.read()[&1].state, CallState::Disconnected);
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.end_reason, CallEndReason::RemoteCancel);
        assert_eq!(evidence.connected_at, None);
        assert!(evidence.media.is_empty());
        assert!(engine.calls.read()[&1]
            .last_incoming_invite_response
            .as_ref()
            .unwrap()
            .response
            .starts_with("SIP/2.0 487"));
        let emitted = engine.pending_events.read().len();
        engine.handle_incoming_cancel(&cancel, peer.local_addr().unwrap());
        assert_eq!(engine.pending_events.read().len(), emitted);
    }

    pub(in crate::sip) fn request(method: &str, headers: &str, body: &str) -> String {
        format!(
            "{method} sip:alice@example.com SIP/2.0\r\n\
             Via: SIP/2.0/UDP 192.0.2.10:5060;branch=z9hG4bK-dialog-1;rport\r\n\
             Max-Forwards: 70\r\n\
             From: <sip:bob@example.net>;tag=remote-tag\r\n\
             To: <sip:alice@example.com>;tag=local-tag\r\n\
             Call-ID: dialog-call-id\r\n\
             CSeq: 42 {method}\r\n\
             Content-Length: {}\r\n\
             {headers}\r\n\
             {body}",
            body.len()
        )
    }

    #[test]
    fn stream_dialog_requests_require_their_own_via_and_content_length() {
        for method in ["ACK", "BYE", "CANCEL"] {
            let udp = request(method, "", "");
            for via in ["SIP/2.0/TCP", "SIP/2.0/TLS"] {
                let packet = udp.replace("SIP/2.0/UDP", via);
                assert!(parse_dialog_request_on(&packet, method, via).is_ok());
                assert!(parse_dialog_request_on(&udp, method, via).is_err());
                assert!(parse_dialog_request_on(
                    &packet.replace("Content-Length: 0\r\n", ""),
                    method,
                    via
                )
                .is_err());
            }
        }
    }

    #[test]
    fn accepts_well_formed_bye() {
        let message = request("BYE", "", "");
        let parsed = parse_dialog_request(&message, "BYE").expect("valid BYE");

        assert_eq!(parsed.call_id, "dialog-call-id");
        assert_eq!(parsed.cseq, 42);
        assert_eq!(parsed.via_branch, "z9hG4bK-dialog-1");
    }

    #[test]
    fn accepts_cancel_without_to_tag() {
        let message = request("CANCEL", "", "").replace(";tag=local-tag\r\nCall-ID", "\r\nCall-ID");
        let parsed = parse_dialog_request(&message, "CANCEL").expect("valid CANCEL");

        assert_eq!(parsed.cseq_header, "42 CANCEL");
    }

    #[test]
    fn rejects_method_and_cseq_mismatch() {
        let message = request("BYE", "", "").replace("CSeq: 42 BYE", "CSeq: 42 CANCEL");

        assert_eq!(
            parse_dialog_request(&message, "BYE").unwrap_err(),
            DialogRequestError::BadRequest
        );
    }

    #[test]
    fn rejects_duplicate_singleton_header() {
        let message = request("BYE", "Call-ID: second-call-id\r\n", "");

        assert_eq!(
            parse_dialog_request(&message, "BYE").unwrap_err(),
            DialogRequestError::BadRequest
        );
    }

    #[test]
    fn rejects_exhausted_max_forwards() {
        let message = request("BYE", "", "").replace("Max-Forwards: 70", "Max-Forwards: 0");

        assert_eq!(
            parse_dialog_request(&message, "BYE").unwrap_err(),
            DialogRequestError::TooManyHops
        );
    }

    #[test]
    fn rejects_non_empty_or_mismatched_body() {
        let non_empty = request("BYE", "", "x");
        assert_eq!(
            parse_dialog_request(&non_empty, "BYE").unwrap_err(),
            DialogRequestError::BadRequest
        );

        let mismatched = request("BYE", "", "").replace("Content-Length: 0", "Content-Length: 1");
        assert_eq!(
            parse_dialog_request(&mismatched, "BYE").unwrap_err(),
            DialogRequestError::BadRequest
        );
    }

    #[test]
    fn rejects_non_udp_or_malformed_magic_branch() {
        let tcp = request("BYE", "", "").replace("SIP/2.0/UDP", "SIP/2.0/TCP");
        assert_eq!(
            parse_dialog_request(&tcp, "BYE").unwrap_err(),
            DialogRequestError::BadRequest
        );

        let no_magic_cookie =
            request("BYE", "", "").replace("branch=z9hG4bK-dialog-1", "branch=dialog-1");
        assert_eq!(
            parse_dialog_request(&no_magic_cookie, "BYE").unwrap_err(),
            DialogRequestError::BadRequest
        );
    }

    #[test]
    fn does_not_treat_similar_parameter_name_as_branch() {
        let message =
            request("BYE", "", "").replace("branch=z9hG4bK-dialog-1", "notbranch=z9hG4bK-fake");

        assert_eq!(
            parse_dialog_request(&message, "BYE").unwrap_err(),
            DialogRequestError::BadRequest
        );
    }
}
