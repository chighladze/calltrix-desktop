use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::RwLock;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::models::{
    AppSettings, CallActionSource, CallDirection, CallEndReason, CallState,
    IncomingRedirectPayload, TransferPayload,
};

use super::auth::compute_digest_auth;
use super::logging::mask_phone;
use super::parsing::{
    extract_header, extract_param, extract_single_header, extract_tag_from_to,
    extract_uri_from_header, header_section,
};
use super::transaction::{build_stateless_response, generate_branch, response_branch};
use super::types::{
    DialogResponse, LocalInviteOperation, PendingBye, PendingRefer, ReferEvent, SipCall,
};
use super::validation::normalize_transfer_target;
use super::SipEngine;
use super::USER_AGENT;

const REFER_T1: Duration = Duration::from_millis(500);
const REFER_T2: Duration = Duration::from_secs(4);
const REFER_TIMER_F: Duration = Duration::from_secs(32);
const REFER_SUBSCRIPTION_TIMEOUT: Duration = Duration::from_secs(64);
const REFER_CANCELLATION_POLL: Duration = Duration::from_millis(100);
const REFER_EVENT_CAPACITY: usize = 16;
const MAX_AUTH_RETRIES: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DialogRequestRouting {
    pub(super) request_uri: String,
    pub(super) route_headers: String,
    pub(super) next_hop_uri: String,
}

#[derive(Debug)]
struct ReferAttempt {
    request: String,
    destination: SocketAddr,
    cseq: u32,
    events: mpsc::Receiver<ReferEvent>,
}

#[derive(Debug)]
struct ReferAttemptResult {
    status: u16,
    challenge: Option<String>,
    terminal_notify: Option<ReferNotifyOutcome>,
    events: mpsc::Receiver<ReferEvent>,
}

struct ByeAttempt {
    request: String,
    request_uri: String,
    destination: SocketAddr,
    cseq: u32,
    responses: mpsc::Receiver<DialogResponse>,
}

#[derive(Debug, Clone, Copy)]
struct ReferNotifyOutcome {
    sipfrag_status: u16,
    subscription_terminated: bool,
}

#[derive(Clone, Copy)]
struct NonInviteTimers {
    t1: Duration,
    t2: Duration,
    timer_f: Duration,
    cancellation_poll: Duration,
}

impl NonInviteTimers {
    const SIP_DEFAULT: Self = Self {
        t1: REFER_T1,
        t2: REFER_T2,
        timer_f: REFER_TIMER_F,
        cancellation_poll: REFER_CANCELLATION_POLL,
    };
}

#[derive(Debug)]
enum NonInviteError {
    Transport(std::io::Error),
    Timeout,
    Cancelled,
    ResponseChannelClosed,
}

struct ReferRequestParts<'a> {
    request_uri: &'a str,
    route_headers: &'a str,
    ip: &'a str,
    port: u16,
    branch: &'a str,
    rport: &'a str,
    local_user: &'a str,
    local_domain: &'a str,
    local_tag: &'a str,
    remote_uri: &'a str,
    remote_tag: &'a str,
    call_id_header: &'a str,
    cseq: u32,
    target_uri: &'a str,
    auth_header: Option<(&'a str, &'a str)>,
}

struct ReferTransactionGuard {
    calls: Arc<RwLock<HashMap<u32, SipCall>>>,
    call_id: u32,
    cseq: u32,
}

impl Drop for ReferTransactionGuard {
    fn drop(&mut self) {
        let mut calls = self.calls.write();
        if calls
            .get(&self.call_id)
            .and_then(|call| call.pending_refer.as_ref())
            .is_some_and(|pending| pending.cseq == self.cseq)
        {
            if let Some(call) = calls.get_mut(&self.call_id) {
                call.pending_refer = None;
            }
        }
    }
}

impl SipEngine {
    pub async fn transfer_call(&self, payload: &TransferPayload) -> Result<(), String> {
        if payload.attended {
            return Err("Attended transfer is not supported".to_string());
        }
        let target_number = normalize_transfer_target(&payload.target_number)?;
        let mut auth_header: Option<(&'static str, String)> = None;
        let mut auth_retries = 0u8;

        loop {
            let attempt =
                self.prepare_refer_attempt(payload.call_id, &target_number, auth_header.as_ref())?;
            let guard = ReferTransactionGuard {
                calls: Arc::clone(&self.calls),
                call_id: payload.call_id,
                cseq: attempt.cseq,
            };
            let result = self
                .run_refer_client_transaction(payload.call_id, attempt)
                .await;

            let ReferAttemptResult {
                status,
                challenge,
                terminal_notify,
                mut events,
            } = match result {
                Ok(result) => result,
                Err(error) => {
                    drop(guard);
                    return Err(error);
                }
            };

            if matches!(status, 401 | 407) {
                drop(guard);
                if auth_retries >= MAX_AUTH_RETRIES {
                    return Err("SIP transfer authentication retry limit reached".to_string());
                }
                let challenge = challenge.ok_or_else(|| {
                    "SIP transfer authentication challenge was malformed".to_string()
                })?;
                auth_retries += 1;
                auth_header =
                    Some(self.build_refer_auth_header(payload.call_id, status, &challenge)?);
                continue;
            }

            if !(200..300).contains(&status) {
                drop(guard);
                return Err(format!("SIP transfer was rejected with status {status}"));
            }

            let final_notify = match terminal_notify {
                Some(outcome) => outcome,
                None => {
                    match self
                        .wait_for_refer_subscription(payload.call_id, guard.cseq, &mut events)
                        .await
                    {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            drop(guard);
                            return Err(error);
                        }
                    }
                }
            };

            if !final_notify.subscription_terminated {
                drop(guard);
                return Err("SIP transfer subscription ended without a final result".to_string());
            }
            if !(200..300).contains(&final_notify.sipfrag_status) {
                drop(guard);
                return Err(format!(
                    "Transferred call was not accepted by the target (status {})",
                    final_notify.sipfrag_status
                ));
            }

            self.complete_successful_blind_transfer(payload.call_id, guard.cseq)
                .await?;
            drop(guard);
            info!(
                "[SIP] Blind transfer completed for call {}",
                payload.call_id
            );
            return Ok(());
        }
    }

    fn prepare_refer_attempt(
        &self,
        call_id: u32,
        target_number: &str,
        auth_header: Option<&(&'static str, String)>,
    ) -> Result<ReferAttempt, String> {
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };
        let ip = self.contact_ip();
        let port = self.local_port();
        let mut calls = self.calls.write();
        let call = calls
            .get_mut(&call_id)
            .ok_or_else(|| format!("Call {call_id} not found"))?;

        if !matches!(call.state, CallState::Connected | CallState::OnHold)
            || call.connected_at.is_none()
        {
            return Err(format!("Call {call_id} is not established"));
        }
        if call.pending_answer.is_some()
            || call
                .local_invite
                .as_ref()
                .is_some_and(LocalInviteOperation::is_pending_reinvite)
        {
            return Err("Call renegotiation is still pending".to_string());
        }
        if call.pending_refer.is_some() {
            return Err("A transfer is already pending for this call".to_string());
        }
        if call.local_tag.is_empty() || call.remote_tag.is_empty() {
            return Err("SIP dialog identifiers are incomplete".to_string());
        }

        let remote_target = call
            .remote_contact
            .as_deref()
            .and_then(extract_uri_from_header)
            .ok_or_else(|| "Remote dialog target is unavailable".to_string())?;
        let routing = dialog_request_routing(&remote_target, &call.route_set)?;
        let established_peer = call
            .remote_addr
            .ok_or_else(|| "Remote SIP address is not available".to_string())?;
        let destination = verified_dialog_destination(&routing.next_hop_uri, established_peer)?;
        let target_uri = build_forward_uri(target_number, &call.local_domain);
        let branch = generate_branch();
        call.local_cseq = call
            .local_cseq
            .checked_add(1)
            .ok_or_else(|| "SIP dialog sequence is exhausted".to_string())?;
        let cseq = call.local_cseq;
        let request = build_refer_request(ReferRequestParts {
            request_uri: &routing.request_uri,
            route_headers: &routing.route_headers,
            ip: &ip,
            port,
            branch: &branch,
            rport: self.via_rport_param(),
            local_user: &call.local_user,
            local_domain: &call.local_domain,
            local_tag: &call.local_tag,
            remote_uri: &call.remote_uri,
            remote_tag: &call.remote_tag,
            call_id_header: &call.call_id_header,
            cseq,
            target_uri: &target_uri,
            auth_header: auth_header.map(|(name, value)| (*name, value.as_str())),
        });
        let (event_tx, events) = mpsc::channel(REFER_EVENT_CAPACITY);
        call.pending_refer = Some(PendingRefer {
            cseq,
            via_branch: branch,
            destination,
            final_response_status: None,
            last_notify_cseq: None,
            require_event_id: call.refer_subscriptions_started > 0,
            subscription_counted: false,
            event_tx,
            pending_bye: None,
        });

        // Keep socket availability checked before dialog state is committed.
        let _ = socket;
        Ok(ReferAttempt {
            request,
            destination,
            cseq,
            events,
        })
    }

    async fn run_refer_client_transaction(
        &self,
        call_id: u32,
        mut attempt: ReferAttempt,
    ) -> Result<ReferAttemptResult, String> {
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };
        if !self.call_can_continue_transfer(call_id, attempt.cseq) {
            return Err("SIP transfer was canceled because the call ended".to_string());
        }
        send_complete_request(socket, attempt.request.as_bytes(), attempt.destination)
            .await
            .map_err(|error| format!("SIP transport failed while sending transfer: {error}"))?;

        let deadline = tokio::time::Instant::now() + REFER_TIMER_F;
        let mut interval = REFER_T1;
        let mut next_retransmission = tokio::time::Instant::now() + interval;
        let mut terminal_notify = None;

        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    return Err("SIP transfer request timed out; the call remains connected".to_string());
                }
                _ = tokio::time::sleep_until(next_retransmission), if !super::wire::is_stream(attempt.destination) => {
                    if !self.call_can_continue_transfer(call_id, attempt.cseq) {
                        return Err("SIP transfer was canceled because the call ended".to_string());
                    }
                    send_complete_request(socket, attempt.request.as_bytes(), attempt.destination)
                        .await
                        .map_err(|error| {
                            format!("SIP transport failed while retransmitting transfer: {error}")
                        })?;
                    interval = next_refer_retransmit_interval(interval, false);
                    next_retransmission = tokio::time::Instant::now() + interval;
                }
                _ = tokio::time::sleep(REFER_CANCELLATION_POLL) => {
                    if !self.call_can_continue_transfer(call_id, attempt.cseq) {
                        return Err("SIP transfer was canceled because the call ended".to_string());
                    }
                }
                event = attempt.events.recv() => {
                    match event {
                        Some(ReferEvent::Response {
                            status,
                            challenge: _,
                        }) if status < 200 => {
                            interval = next_refer_retransmit_interval(interval, true);
                            next_retransmission = tokio::time::Instant::now() + interval;
                        }
                        Some(ReferEvent::Response { status, challenge }) => {
                            return Ok(ReferAttemptResult {
                                status,
                                challenge,
                                terminal_notify,
                                events: attempt.events,
                            });
                        }
                        Some(ReferEvent::Notify {
                            sipfrag_status,
                            subscription_terminated,
                        }) => {
                            if subscription_terminated {
                                terminal_notify = Some(ReferNotifyOutcome {
                                    sipfrag_status,
                                    subscription_terminated,
                                });
                            }
                        }
                        None => {
                            return Err("SIP transfer transaction was canceled".to_string());
                        }
                    }
                }
            }
        }
    }

    async fn wait_for_refer_subscription(
        &self,
        call_id: u32,
        cseq: u32,
        events: &mut mpsc::Receiver<ReferEvent>,
    ) -> Result<ReferNotifyOutcome, String> {
        let deadline = tokio::time::Instant::now() + REFER_SUBSCRIPTION_TIMEOUT;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    return Err(
                        "SIP transfer result timed out; the call remains connected".to_string(),
                    );
                }
                _ = tokio::time::sleep(REFER_CANCELLATION_POLL) => {
                    if !self.call_can_continue_transfer(call_id, cseq) {
                        return Err("SIP transfer was canceled because the call ended".to_string());
                    }
                }
                event = events.recv() => {
                    match event {
                        Some(ReferEvent::Notify {
                            sipfrag_status,
                            subscription_terminated: true,
                        }) => {
                            return Ok(ReferNotifyOutcome {
                                sipfrag_status,
                                subscription_terminated: true,
                            });
                        }
                        Some(ReferEvent::Notify { .. })
                        | Some(ReferEvent::Response { .. }) => {}
                        None => {
                            return Err("SIP transfer subscription was canceled".to_string());
                        }
                    }
                }
            }
        }
    }

    fn call_can_continue_transfer(&self, call_id: u32, cseq: u32) -> bool {
        self.calls.read().get(&call_id).is_some_and(|call| {
            matches!(call.state, CallState::Connected | CallState::OnHold)
                && call
                    .pending_refer
                    .as_ref()
                    .is_some_and(|pending| pending.cseq == cseq)
        })
    }

    fn build_refer_auth_header(
        &self,
        call_id: u32,
        status: u16,
        challenge: &str,
    ) -> Result<(&'static str, String), String> {
        let request_uri = {
            let calls = self.calls.read();
            let call = calls
                .get(&call_id)
                .ok_or_else(|| "Call ended during transfer authentication".to_string())?;
            let remote_target = call
                .remote_contact
                .as_deref()
                .and_then(extract_uri_from_header)
                .ok_or_else(|| "Remote dialog target is unavailable".to_string())?;
            let routing = dialog_request_routing(&remote_target, &call.route_set)?;
            routing.request_uri
        };
        self.build_dialog_auth_header(call_id, status, challenge, "REFER", &request_uri)
    }

    fn build_dialog_auth_header(
        &self,
        call_id: u32,
        status: u16,
        challenge: &str,
        method: &str,
        request_uri: &str,
    ) -> Result<(&'static str, String), String> {
        let calls = self.calls.read();
        let call = calls
            .get(&call_id)
            .ok_or_else(|| "Call ended during SIP authentication".to_string())?;
        let registrations = self.registered_accounts.read();
        let account = registrations
            .get(&call.account_id)
            .filter(|context| {
                call.remote_addr
                    .is_some_and(|peer| context.authorizes_dialog(&call.registration_id, peer))
            })
            .map(|context| &context.account)
            .ok_or_else(|| "SIP account is unavailable for transfer authentication".to_string())?;
        let auth_user = if account.auth_id.is_empty() {
            &account.username
        } else {
            &account.auth_id
        };
        let value =
            compute_digest_auth(challenge, auth_user, &account.password, method, request_uri)
                .ok_or_else(|| "Unsupported SIP authentication challenge".to_string())?;
        let name = if status == 407 {
            "Proxy-Authorization"
        } else {
            "Authorization"
        };
        Ok((name, value))
    }

    async fn complete_successful_blind_transfer(
        &self,
        call_id: u32,
        refer_cseq: u32,
    ) -> Result<(), String> {
        let mut auth_header: Option<(&'static str, String)> = None;
        let mut auth_retries = 0u8;

        loop {
            let mut attempt =
                self.prepare_transfer_bye_attempt(call_id, refer_cseq, auth_header.as_ref())?;
            let result = self
                .run_transfer_bye_transaction(
                    call_id,
                    refer_cseq,
                    &attempt.request,
                    attempt.destination,
                    attempt.cseq,
                    &mut attempt.responses,
                )
                .await;
            let response = match result {
                Ok(response) => response,
                Err(_error) if self.call_is_disconnected(call_id) => return Ok(()),
                Err(error) => return Err(error),
            };

            if matches!(response.status, 401 | 407) {
                if auth_retries >= MAX_AUTH_RETRIES {
                    return Err(
                        "SIP BYE authentication retry limit reached; the call remains connected"
                            .to_string(),
                    );
                }
                let challenge = response.challenge.ok_or_else(|| {
                    "SIP BYE authentication challenge was malformed; the call remains connected"
                        .to_string()
                })?;
                auth_retries += 1;
                auth_header = Some(self.build_dialog_auth_header(
                    call_id,
                    response.status,
                    &challenge,
                    "BYE",
                    &attempt.request_uri,
                )?);
                continue;
            }

            if !(200..300).contains(&response.status) && response.status != 481 {
                return Err(format!(
                    "SIP BYE after transfer failed with status {}; the call remains connected",
                    response.status
                ));
            }

            self.cleanup_confirmed_transfer_dialog(call_id, refer_cseq, attempt.cseq)?;
            return Ok(());
        }
    }

    fn prepare_transfer_bye_attempt(
        &self,
        call_id: u32,
        refer_cseq: u32,
        auth_header: Option<&(&'static str, String)>,
    ) -> Result<ByeAttempt, String> {
        if self.socket.is_none() {
            return Err("SIP socket not available".to_string());
        }
        let ip = self.contact_ip();
        let port = self.local_port();
        let mut calls = self.calls.write();
        let call = calls
            .get_mut(&call_id)
            .ok_or_else(|| "Call ended before transfer completion".to_string())?;
        if call.state == CallState::Disconnected {
            return Err("Call ended before transfer completion".to_string());
        }
        if !matches!(call.state, CallState::Connected | CallState::OnHold) {
            return Err("Call is no longer established".to_string());
        }
        if call
            .pending_refer
            .as_ref()
            .map_or(true, |pending| pending.cseq != refer_cseq)
        {
            return Err("SIP transfer subscription is no longer active".to_string());
        }

        let remote_target = call
            .remote_contact
            .as_deref()
            .and_then(extract_uri_from_header)
            .ok_or_else(|| "Remote dialog target is unavailable".to_string())?;
        let routing = dialog_request_routing(&remote_target, &call.route_set)?;
        let established_peer = call
            .remote_addr
            .ok_or_else(|| "Remote SIP address is not available".to_string())?;
        let destination = verified_dialog_destination(&routing.next_hop_uri, established_peer)?;
        call.local_cseq = call
            .local_cseq
            .checked_add(1)
            .ok_or_else(|| "SIP dialog sequence is exhausted".to_string())?;
        let cseq = call.local_cseq;
        let branch = generate_branch();
        let auth_line = auth_header
            .map(|(name, value)| format!("{name}: {value}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "BYE {request_uri} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
             Max-Forwards: 70\r\n\
             {route_headers}\
             From: <sip:{local_user}@{local_domain}>;tag={local_tag}\r\n\
             To: <{remote_uri}>;tag={remote_tag}\r\n\
             Call-ID: {call_id_header}\r\n\
             CSeq: {cseq} BYE\r\n\
             {auth_line}\
             User-Agent: {USER_AGENT}\r\n\
             Content-Length: 0\r\n\r\n",
            request_uri = routing.request_uri,
            route_headers = routing.route_headers,
            local_user = call.local_user,
            local_domain = call.local_domain,
            local_tag = call.local_tag,
            remote_uri = call.remote_uri,
            remote_tag = call.remote_tag,
            call_id_header = call.call_id_header,
            rport = self.via_rport_param(),
        );
        let (response_tx, responses) = mpsc::channel(4);
        call.pending_refer
            .as_mut()
            .expect("validated pending REFER")
            .pending_bye = Some(PendingBye {
            cseq,
            via_branch: branch,
            destination,
            final_response_status: None,
            response_tx,
        });
        Ok(ByeAttempt {
            request,
            request_uri: routing.request_uri,
            destination,
            cseq,
            responses,
        })
    }

    async fn run_transfer_bye_transaction(
        &self,
        call_id: u32,
        refer_cseq: u32,
        request: &str,
        destination: SocketAddr,
        bye_cseq: u32,
        responses: &mut mpsc::Receiver<DialogResponse>,
    ) -> Result<DialogResponse, String> {
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };
        run_bounded_non_invite(
            socket,
            request.as_bytes(),
            destination,
            responses,
            NonInviteTimers::SIP_DEFAULT,
            || self.call_can_continue_bye(call_id, refer_cseq, bye_cseq),
        )
        .await
        .map_err(|error| match error {
            NonInviteError::Transport(error) => {
                format!(
                    "SIP transport failed while ending transferred call: {error}; the call remains connected"
                )
            }
            NonInviteError::Timeout => {
                "SIP BYE timed out; the call remains connected".to_string()
            }
            NonInviteError::Cancelled | NonInviteError::ResponseChannelClosed => {
                "SIP BYE was canceled before confirmation".to_string()
            }
        })
    }

    fn call_can_continue_bye(&self, call_id: u32, refer_cseq: u32, bye_cseq: u32) -> bool {
        self.calls.read().get(&call_id).is_some_and(|call| {
            matches!(call.state, CallState::Connected | CallState::OnHold)
                && call.pending_refer.as_ref().is_some_and(|pending| {
                    pending.cseq == refer_cseq
                        && pending
                            .pending_bye
                            .as_ref()
                            .is_some_and(|bye| bye.cseq == bye_cseq)
                })
        })
    }

    fn call_is_disconnected(&self, call_id: u32) -> bool {
        self.calls
            .read()
            .get(&call_id)
            .map_or(true, |call| call.state == CallState::Disconnected)
    }

    fn cleanup_confirmed_transfer_dialog(
        &self,
        call_id: u32,
        refer_cseq: u32,
        bye_cseq: u32,
    ) -> Result<(), String> {
        let mut calls = self.calls.write();
        let Some(call) = calls.get_mut(&call_id) else {
            return Ok(());
        };
        if call.state == CallState::Disconnected {
            return Ok(());
        }
        let matched = call.pending_refer.as_ref().is_some_and(|pending| {
            pending.cseq == refer_cseq
                && pending
                    .pending_bye
                    .as_ref()
                    .is_some_and(|bye| bye.cseq == bye_cseq)
        });
        if !matched || call.local_cseq != bye_cseq {
            return Err("Call dialog changed before transfer cleanup".to_string());
        }
        call.confirmed_dialog_termination_sent = true;
        let media = call.detach_ended_media(CallEndReason::Transfer, None);
        drop(calls);
        self.emit_call_state(call_id, "disconnected");
        media.stop();
        Ok(())
    }

    pub(super) fn handle_refer_response(&self, msg: &str, status: u16, src: SocketAddr) {
        if !(100..=699).contains(&status) {
            return;
        }
        let Some(call_id_header) = extract_single_header(msg, "Call-ID") else {
            return;
        };
        let Some((cseq, method)) = parse_cseq(msg) else {
            return;
        };
        if method != "REFER" {
            return;
        }
        let Some(branch) = response_branch(msg, src) else {
            return;
        };

        let mut calls = self.calls.write();
        let Some(call) = calls.values_mut().find(|call| {
            call.call_id_header == call_id_header
                && call.pending_refer.as_ref().is_some_and(|pending| {
                    pending.cseq == cseq
                        && pending.via_branch == branch
                        && super::wire::matches_peer(pending.destination, src)
                })
        }) else {
            debug!("[SIP] Dropped unmatched REFER response");
            return;
        };
        let pending = call
            .pending_refer
            .as_mut()
            .expect("matched call has pending REFER");
        if status >= 200 {
            if pending.final_response_status.is_some() {
                return;
            }
            pending.final_response_status = Some(status);
            if (200..300).contains(&status) && !pending.subscription_counted {
                pending.subscription_counted = true;
                call.refer_subscriptions_started =
                    call.refer_subscriptions_started.saturating_add(1);
            }
        }
        let challenge = match status {
            401 => extract_header(msg, "WWW-Authenticate").map(str::to_string),
            407 => extract_header(msg, "Proxy-Authenticate").map(str::to_string),
            _ => None,
        };
        if let Err(error) = pending
            .event_tx
            .try_send(ReferEvent::Response { status, challenge })
        {
            if status >= 200 {
                pending.final_response_status = None;
            }
            match error {
                mpsc::error::TrySendError::Full(_) => {
                    warn!("[SIP] REFER response queue is temporarily full");
                }
                mpsc::error::TrySendError::Closed(_) => {
                    call.pending_refer = None;
                }
            }
        }
    }

    pub(super) fn handle_transfer_bye_response(&self, msg: &str, status: u16, src: SocketAddr) {
        if !(100..=699).contains(&status) {
            return;
        }
        let Some(call_id_header) = extract_single_header(msg, "Call-ID") else {
            return;
        };
        let Some((cseq, method)) = parse_cseq(msg) else {
            return;
        };
        if method != "BYE" {
            return;
        }
        let Some(branch) = response_branch(msg, src) else {
            return;
        };

        let mut calls = self.calls.write();
        let Some(call) = calls.values_mut().find(|call| {
            call.call_id_header == call_id_header
                && call.pending_refer.as_ref().is_some_and(|refer| {
                    refer.pending_bye.as_ref().is_some_and(|bye| {
                        bye.cseq == cseq
                            && bye.via_branch == branch
                            && super::wire::matches_peer(bye.destination, src)
                    })
                })
        }) else {
            debug!("[SIP] Unmatched BYE response {status}");
            return;
        };
        let bye = call
            .pending_refer
            .as_mut()
            .and_then(|refer| refer.pending_bye.as_mut())
            .expect("matched call has pending transfer BYE");
        if status >= 200 {
            if bye.final_response_status.is_some() {
                return;
            }
            bye.final_response_status = Some(status);
        }
        let challenge = match status {
            401 => extract_header(msg, "WWW-Authenticate").map(str::to_string),
            407 => extract_header(msg, "Proxy-Authenticate").map(str::to_string),
            _ => None,
        };
        if let Err(error) = bye
            .response_tx
            .try_send(DialogResponse { status, challenge })
        {
            if status >= 200 {
                bye.final_response_status = None;
            }
            match error {
                mpsc::error::TrySendError::Full(_) => {
                    warn!("[SIP] Transfer BYE response queue is temporarily full");
                }
                mpsc::error::TrySendError::Closed(_) => {
                    if let Some(refer) = call.pending_refer.as_mut() {
                        refer.pending_bye = None;
                    }
                }
            }
        }
    }

    pub(super) fn handle_refer_notify(&self, msg: &str, src: SocketAddr) {
        let Some(socket) = &self.socket else { return };
        if !self.is_trusted_signaling_peer(src) {
            return;
        }
        let parsed = match parse_refer_notify_on(msg, super::wire::via_protocol(src)) {
            Ok(parsed) => parsed,
            Err(ReferNotifyParseError::BadEvent) => {
                self.reject_incoming_notify(msg, src);
                return;
            }
            Err(ReferNotifyParseError::Malformed) => {
                if let Some(response) = build_stateless_response(msg, 400, "Bad Request") {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
                return;
            }
        };
        let ok_response = build_stateless_response(msg, 200, "OK");
        let from_tag = extract_tag_from_to(parsed.from);
        let to_tag = extract_tag_from_to(parsed.to);

        let disposition = {
            let mut calls = self.calls.write();
            let Some(call) = calls.values_mut().find(|call| {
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

            if let Some(pending) = call.pending_refer.as_mut() {
                enqueue_refer_notify(
                    pending,
                    &mut call.last_remote_refer_notify_cseq,
                    parsed.cseq,
                    parsed.event_id,
                    ReferEvent::Notify {
                        sipfrag_status: parsed.sipfrag_status,
                        subscription_terminated: parsed.subscription_terminated,
                    },
                )
            } else if call.last_remote_refer_notify_cseq == Some(parsed.cseq) {
                NotifyEnqueueDisposition::Retransmission
            } else {
                NotifyEnqueueDisposition::NoSubscription
            }
        };

        match disposition {
            NotifyEnqueueDisposition::Accepted => {
                if let Some(response) = ok_response {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
            NotifyEnqueueDisposition::Retransmission => {
                if let Some(response) = ok_response {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
            NotifyEnqueueDisposition::NoSubscription => {
                if let Some(response) = build_stateless_response(msg, 481, "No Subscription") {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
            NotifyEnqueueDisposition::OutOfOrder => {
                if let Some(response) = build_stateless_response(msg, 500, "Server Internal Error")
                {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
            NotifyEnqueueDisposition::QueueUnavailable => {
                if let Some(response) = build_stateless_response(msg, 503, "Service Unavailable") {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
            }
        }
    }

    pub fn redirect_incoming_call(
        &self,
        payload: &IncomingRedirectPayload,
        source: CallActionSource,
    ) -> Result<(), String> {
        let target_number = normalize_transfer_target(&payload.target_number)?;
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };

        let mut calls = self.calls.write();
        let call = calls.get_mut(&payload.call_id).ok_or("Call not found")?;
        if call.direction != CallDirection::Incoming {
            return Err("Call is not incoming".to_string());
        }
        if call.state != CallState::Ringing {
            return Err(format!("Call {} is not ringing", payload.call_id));
        }

        let dest = call.remote_addr.ok_or("No remote address")?;
        let incoming_via = call
            .incoming_via
            .clone()
            .ok_or_else(|| "Incoming Via headers are missing".to_string())?;
        let forward_uri = build_forward_uri(&target_number, &call.local_domain);
        let from_hdr = if call.remote_tag.is_empty() {
            format!("<{}>", call.remote_uri)
        } else {
            format!("<{}>;tag={}", call.remote_uri, call.remote_tag)
        };

        let response = build_incoming_redirect_response(IncomingRedirectResponseParts {
            incoming_via: &incoming_via,
            from_hdr: &from_hdr,
            local_user: &call.local_user,
            local_domain: &call.local_domain,
            local_tag: &call.local_tag,
            call_id_h: &call.call_id_header,
            invite_cseq: call.incoming_invite_cseq,
            forward_uri: &forward_uri,
        });

        super::call_control::ensure_complete_datagram_send(
            socket.try_send_to(response.as_bytes(), dest),
            response.len(),
        )
        .map_err(|e| format!("Failed to send incoming redirect: {e}"))?;
        call.report.record_end_source(source);
        call.disconnect(CallEndReason::LocalRedirect, None);
        call.cache_initial_rejection(response, dest, std::time::Instant::now());
        info!(
            "[SIP] Redirected incoming call {} to {}",
            payload.call_id,
            mask_phone(&target_number)
        );

        drop(calls);
        self.emit_call_state(payload.call_id, "disconnected");
        Ok(())
    }
}

fn build_refer_request(parts: ReferRequestParts<'_>) -> String {
    let auth_line = parts
        .auth_header
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .unwrap_or_default();
    format!(
        "REFER {request_uri} SIP/2.0\r\n\
         Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
         Max-Forwards: 70\r\n\
         {route_headers}\
         From: <sip:{local_user}@{local_domain}>;tag={local_tag}\r\n\
         To: <{remote_uri}>;tag={remote_tag}\r\n\
         Call-ID: {call_id_header}\r\n\
         CSeq: {cseq} REFER\r\n\
         Contact: <sip:{local_user}@{ip}:{port}>\r\n\
         Refer-To: <{target_uri}>\r\n\
         {auth_line}\
         Allow: INVITE, ACK, CANCEL, BYE, REFER, NOTIFY, MESSAGE, OPTIONS\r\n\
         User-Agent: {USER_AGENT}\r\n\
         Content-Length: 0\r\n\r\n",
        request_uri = parts.request_uri,
        route_headers = parts.route_headers,
        ip = parts.ip,
        port = parts.port,
        branch = parts.branch,
        rport = parts.rport,
        local_user = parts.local_user,
        local_domain = parts.local_domain,
        local_tag = parts.local_tag,
        remote_uri = parts.remote_uri,
        remote_tag = parts.remote_tag,
        call_id_header = parts.call_id_header,
        cseq = parts.cseq,
        target_uri = parts.target_uri,
    )
}

fn next_refer_retransmit_interval(current: Duration, provisional_received: bool) -> Duration {
    if provisional_received {
        REFER_T2
    } else {
        (current * 2).min(REFER_T2)
    }
}

async fn run_bounded_non_invite<F>(
    socket: &super::wire::SipSocket,
    request: &[u8],
    destination: SocketAddr,
    responses: &mut mpsc::Receiver<DialogResponse>,
    timers: NonInviteTimers,
    mut is_active: F,
) -> Result<DialogResponse, NonInviteError>
where
    F: FnMut() -> bool,
{
    if !is_active() {
        return Err(NonInviteError::Cancelled);
    }
    send_complete_request(socket, request, destination)
        .await
        .map_err(NonInviteError::Transport)?;

    let deadline = tokio::time::Instant::now() + timers.timer_f;
    let mut interval = timers.t1;
    let mut next_retransmission = tokio::time::Instant::now() + interval;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                return Err(NonInviteError::Timeout);
            }
            _ = tokio::time::sleep_until(next_retransmission), if !super::wire::is_stream(destination) => {
                if !is_active() {
                    return Err(NonInviteError::Cancelled);
                }
                send_complete_request(socket, request, destination)
                    .await
                    .map_err(NonInviteError::Transport)?;
                interval = (interval * 2).min(timers.t2);
                next_retransmission = tokio::time::Instant::now() + interval;
            }
            _ = tokio::time::sleep(timers.cancellation_poll) => {
                if !is_active() {
                    return Err(NonInviteError::Cancelled);
                }
            }
            response = responses.recv() => {
                match response {
                    Some(response) if response.status < 200 => {
                        interval = timers.t2;
                        next_retransmission = tokio::time::Instant::now() + interval;
                    }
                    Some(response) => return Ok(response),
                    None => return Err(NonInviteError::ResponseChannelClosed),
                }
            }
        }
    }
}

async fn send_complete_request(
    socket: &super::wire::SipSocket,
    bytes: &[u8],
    destination: SocketAddr,
) -> std::io::Result<()> {
    let sent = socket.send_to(bytes, destination).await?;
    if sent != bytes.len() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::WriteZero,
            "partial SIP request send",
        ));
    }
    Ok(())
}

fn parse_cseq(msg: &str) -> Option<(u32, &str)> {
    let mut parts = extract_single_header(msg, "CSeq")?.split_whitespace();
    let cseq = parts.next()?.parse::<u32>().ok()?;
    let method = parts.next()?;
    (cseq > 0 && parts.next().is_none()).then_some((cseq, method))
}

pub(super) fn dialog_route_set_from_request(msg: &str) -> Vec<String> {
    collect_record_route_values(msg)
}

pub(super) fn dialog_route_set_from_response(msg: &str) -> Vec<String> {
    let mut routes = collect_record_route_values(msg);
    routes.reverse();
    routes
}

fn collect_record_route_values(msg: &str) -> Vec<String> {
    header_section(msg)
        .lines()
        .filter_map(|line| {
            let (name, value) = line.trim().split_once(':')?;
            name.eq_ignore_ascii_case("Record-Route")
                .then_some(value.trim())
        })
        .flat_map(split_sip_header_list)
        .collect()
}

pub(super) fn split_sip_header_list(value: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut start = 0usize;
    let mut angle_depth = 0u32;
    let mut quoted = false;
    let mut escaped = false;

    for (index, ch) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if quoted && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            quoted = !quoted;
        } else if !quoted {
            match ch {
                '<' => angle_depth = angle_depth.saturating_add(1),
                '>' => angle_depth = angle_depth.saturating_sub(1),
                ',' if angle_depth == 0 => {
                    let part = value[start..index].trim();
                    if !part.is_empty() {
                        values.push(part.to_string());
                    }
                    start = index + ch.len_utf8();
                }
                _ => {}
            }
        }
    }
    let part = value[start..].trim();
    if !part.is_empty() {
        values.push(part.to_string());
    }
    values
}

pub(super) fn dialog_request_routing(
    remote_target: &str,
    route_set: &[String],
) -> Result<DialogRequestRouting, String> {
    validate_sip_uri(remote_target)?;
    if route_set.is_empty() {
        return Ok(DialogRequestRouting {
            request_uri: remote_target.to_string(),
            route_headers: String::new(),
            next_hop_uri: remote_target.to_string(),
        });
    }

    let first_route_uri = extract_uri_from_header(&route_set[0])
        .ok_or_else(|| "SIP dialog route set is malformed".to_string())?;
    validate_sip_uri(&first_route_uri)?;
    let loose_route = sip_uri_has_parameter(&first_route_uri, "lr");

    let (request_uri, routes) = if loose_route {
        (remote_target.to_string(), route_set.to_vec())
    } else {
        let mut strict_routes = route_set[1..].to_vec();
        strict_routes.push(format!("<{remote_target}>"));
        (first_route_uri.clone(), strict_routes)
    };
    for route in &routes {
        let uri = extract_uri_from_header(route)
            .ok_or_else(|| "SIP dialog route set is malformed".to_string())?;
        validate_sip_uri(&uri)?;
        if route.chars().any(char::is_control) {
            return Err("SIP dialog route set is malformed".to_string());
        }
    }
    let route_headers = if routes.is_empty() {
        String::new()
    } else {
        format!("Route: {}\r\n", routes.join(", "))
    };
    Ok(DialogRequestRouting {
        request_uri,
        route_headers,
        next_hop_uri: first_route_uri,
    })
}

fn verified_dialog_destination(
    next_hop_uri: &str,
    established_peer: SocketAddr,
) -> Result<SocketAddr, String> {
    let uri_body = sip_uri_body(next_hop_uri)
        .ok_or_else(|| "SIP dialog next hop is unsupported".to_string())?
        .split([';', '?'])
        .next()
        .unwrap_or_default();
    let authority = uri_body.rsplit_once('@').map_or(uri_body, |(_, host)| host);
    let candidate = if let Ok(socket) = authority.parse::<SocketAddr>() {
        socket
    } else {
        let ip = authority.parse::<std::net::Ipv4Addr>().map_err(|_| {
            "Blind transfer requires an explicit IPv4 dialog next hop in the Windows alpha"
                .to_string()
        })?;
        SocketAddr::new(
            ip.into(),
            if super::wire::is_tls(established_peer) {
                5061
            } else {
                5060
            },
        )
    };
    if candidate != super::wire::physical_peer(established_peer) {
        return Err(
            "Blind transfer dialog next hop differs from the established signaling peer"
                .to_string(),
        );
    }
    Ok(established_peer)
}

pub(super) fn validate_sip_uri(uri: &str) -> Result<(), String> {
    if sip_uri_body(uri).is_none()
        || uri.len() > 2048
        || uri
            .chars()
            .any(|ch| ch.is_control() || ch.is_ascii_whitespace())
    {
        return Err("SIP dialog target is unsupported".to_string());
    }
    Ok(())
}

fn sip_uri_body(uri: &str) -> Option<&str> {
    uri.get(..4)
        .filter(|scheme| scheme.eq_ignore_ascii_case("sip:"))
        .and_then(|_| uri.get(4..))
}

fn sip_uri_has_parameter(uri: &str, expected: &str) -> bool {
    let before_query = uri.split('?').next().unwrap_or(uri);
    before_query.split(';').skip(1).any(|parameter| {
        parameter
            .split('=')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(expected))
    })
}

#[derive(Debug)]
struct ParsedReferNotify<'a> {
    call_id: &'a str,
    from: &'a str,
    to: &'a str,
    cseq: u32,
    event_id: Option<u32>,
    subscription_terminated: bool,
    sipfrag_status: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReferNotifyParseError {
    Malformed,
    BadEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotifyCseqDisposition {
    New,
    Retransmission,
    OutOfOrder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotifyEnqueueDisposition {
    Accepted,
    Retransmission,
    NoSubscription,
    OutOfOrder,
    QueueUnavailable,
}

fn classify_notify_cseq(
    last_completed: Option<u32>,
    last_pending: Option<u32>,
    incoming: u32,
) -> NotifyCseqDisposition {
    if last_completed == Some(incoming) || last_pending == Some(incoming) {
        NotifyCseqDisposition::Retransmission
    } else if last_pending.is_some_and(|last| incoming < last) {
        NotifyCseqDisposition::OutOfOrder
    } else {
        NotifyCseqDisposition::New
    }
}

fn refer_event_id_matches(require_id: bool, event_id: Option<u32>, refer_cseq: u32) -> bool {
    if require_id {
        event_id == Some(refer_cseq)
    } else {
        event_id.map_or(true, |id| id == refer_cseq)
    }
}

fn enqueue_refer_notify(
    pending: &mut PendingRefer,
    last_completed_cseq: &mut Option<u32>,
    notify_cseq: u32,
    event_id: Option<u32>,
    event: ReferEvent,
) -> NotifyEnqueueDisposition {
    if !refer_event_id_matches(pending.require_event_id, event_id, pending.cseq) {
        return NotifyEnqueueDisposition::NoSubscription;
    }
    match classify_notify_cseq(*last_completed_cseq, pending.last_notify_cseq, notify_cseq) {
        NotifyCseqDisposition::Retransmission => NotifyEnqueueDisposition::Retransmission,
        NotifyCseqDisposition::OutOfOrder => NotifyEnqueueDisposition::OutOfOrder,
        NotifyCseqDisposition::New => match pending.event_tx.try_send(event) {
            Ok(()) => {
                pending.last_notify_cseq = Some(notify_cseq);
                *last_completed_cseq = Some(notify_cseq);
                NotifyEnqueueDisposition::Accepted
            }
            Err(mpsc::error::TrySendError::Full(_)) => NotifyEnqueueDisposition::QueueUnavailable,
            Err(mpsc::error::TrySendError::Closed(_)) => NotifyEnqueueDisposition::NoSubscription,
        },
    }
}

#[cfg(test)]
fn parse_refer_notify(msg: &str) -> Result<ParsedReferNotify<'_>, ReferNotifyParseError> {
    parse_refer_notify_on(msg, "SIP/2.0/UDP")
}

fn parse_refer_notify_on<'a>(
    msg: &'a str,
    expected_via: &str,
) -> Result<ParsedReferNotify<'a>, ReferNotifyParseError> {
    let (headers, body) = msg
        .split_once("\r\n\r\n")
        .ok_or(ReferNotifyParseError::Malformed)?;
    let mut request_line = headers
        .lines()
        .next()
        .ok_or(ReferNotifyParseError::Malformed)?
        .split_whitespace();
    if request_line.next() != Some("NOTIFY")
        || request_line
            .next()
            .map_or(true, |uri| !uri.starts_with("sip:"))
        || request_line.next() != Some("SIP/2.0")
        || request_line.next().is_some()
    {
        return Err(ReferNotifyParseError::Malformed);
    }
    let call_id = extract_single_header(msg, "Call-ID").ok_or(ReferNotifyParseError::Malformed)?;
    let from = extract_single_header(msg, "From").ok_or(ReferNotifyParseError::Malformed)?;
    let to = extract_single_header(msg, "To").ok_or(ReferNotifyParseError::Malformed)?;
    if call_id.is_empty()
        || call_id.len() > 256
        || from.len() > 1024
        || to.len() > 1024
        || extract_tag_from_to(from).is_empty()
        || extract_tag_from_to(to).is_empty()
    {
        return Err(ReferNotifyParseError::Malformed);
    }
    let top_via = extract_single_header(msg, "Via").ok_or(ReferNotifyParseError::Malformed)?;
    if top_via.split_whitespace().next().map_or(true, |transport| {
        !transport.eq_ignore_ascii_case(expected_via)
    }) || extract_param(top_via, "branch").map_or(true, |branch| {
        !branch.starts_with("z9hG4bK") || branch.len() > 128
    }) {
        return Err(ReferNotifyParseError::Malformed);
    }
    let (cseq, method) = parse_cseq(msg).ok_or(ReferNotifyParseError::Malformed)?;
    if method != "NOTIFY" {
        return Err(ReferNotifyParseError::Malformed);
    }
    let max_forwards = extract_single_header(msg, "Max-Forwards")
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or(ReferNotifyParseError::Malformed)?;
    if max_forwards == 0 {
        return Err(ReferNotifyParseError::Malformed);
    }
    let content_length = extract_single_header(msg, "Content-Length")
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or(ReferNotifyParseError::Malformed)?;
    if content_length != body.len() {
        return Err(ReferNotifyParseError::Malformed);
    }
    let event = extract_single_header(msg, "Event").ok_or(ReferNotifyParseError::BadEvent)?;
    if !event
        .split(';')
        .next()
        .is_some_and(|package| package.trim().eq_ignore_ascii_case("refer"))
    {
        return Err(ReferNotifyParseError::BadEvent);
    }
    let event_id = extract_param(event, "id")
        .map(|value| value.parse::<u32>())
        .transpose()
        .map_err(|_| ReferNotifyParseError::Malformed)?;
    let subscription_state =
        extract_single_header(msg, "Subscription-State").ok_or(ReferNotifyParseError::Malformed)?;
    let subscription_terminated = match subscription_state.split(';').next().map(str::trim) {
        Some(state) if state.eq_ignore_ascii_case("active") => false,
        Some(state) if state.eq_ignore_ascii_case("pending") => false,
        Some(state) if state.eq_ignore_ascii_case("terminated") => true,
        _ => return Err(ReferNotifyParseError::Malformed),
    };
    let content_type =
        extract_single_header(msg, "Content-Type").ok_or(ReferNotifyParseError::Malformed)?;
    if !content_type
        .split(';')
        .next()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("message/sipfrag"))
    {
        return Err(ReferNotifyParseError::Malformed);
    }
    let mut status_line = body.lines().next().unwrap_or_default().split_whitespace();
    if status_line.next() != Some("SIP/2.0") {
        return Err(ReferNotifyParseError::Malformed);
    }
    let sipfrag_status = status_line
        .next()
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|status| (100..=699).contains(status))
        .ok_or(ReferNotifyParseError::Malformed)?;

    Ok(ParsedReferNotify {
        call_id,
        from,
        to,
        cseq,
        event_id,
        subscription_terminated,
        sipfrag_status,
    })
}

pub(super) fn build_forward_uri(forwarding_number: &str, default_domain: &str) -> String {
    let target = forwarding_number.trim();
    if target.contains('@') {
        format!("sip:{}", target)
    } else {
        format!("sip:{}@{}", target, default_domain)
    }
}

pub(super) struct IncomingRedirectResponseParts<'a> {
    pub(super) incoming_via: &'a str,
    pub(super) from_hdr: &'a str,
    pub(super) local_user: &'a str,
    pub(super) local_domain: &'a str,
    pub(super) local_tag: &'a str,
    pub(super) call_id_h: &'a str,
    pub(super) invite_cseq: u32,
    pub(super) forward_uri: &'a str,
}

pub(super) fn build_incoming_redirect_response(parts: IncomingRedirectResponseParts<'_>) -> String {
    format!(
        "SIP/2.0 302 Moved Temporarily\r\n\
         {incoming_via}\
         From: {from_hdr}\r\n\
         To: <sip:{local_user}@{local_domain}>;tag={local_tag}\r\n\
         Call-ID: {call_id_h}\r\n\
         CSeq: {invite_cseq} INVITE\r\n\
         Contact: <{forward_uri}>\r\n\
         User-Agent: {USER_AGENT}\r\n\
         Content-Length: 0\r\n\r\n",
        incoming_via = parts.incoming_via,
        from_hdr = parts.from_hdr,
        local_user = parts.local_user,
        local_domain = parts.local_domain,
        local_tag = parts.local_tag,
        call_id_h = parts.call_id_h,
        invite_cseq = parts.invite_cseq,
        forward_uri = parts.forward_uri,
    )
}

pub(super) fn apply_pickup_feature_code(number: &str, settings: &AppSettings) -> String {
    if !settings.enable_feature_code_pickup {
        return number.to_string();
    }

    let code = settings.feature_code_pickup.trim();
    if code.is_empty() {
        return number.to_string();
    }

    if let Some(rest) = number.strip_prefix("pickup:") {
        return format!("{}{}", code, rest.trim());
    }

    number.to_string()
}

#[cfg(test)]
pub(super) fn transfer_feature_code_digits(
    target_number: &str,
    attended: bool,
    settings: &AppSettings,
) -> Option<String> {
    let target = target_number.trim();
    if target.is_empty() {
        return None;
    }

    let target_user = target
        .split_once('@')
        .map(|(user, _)| user.trim())
        .unwrap_or(target);

    let configured_code = if attended {
        settings
            .enable_feature_code_attended_transfer
            .then(|| settings.feature_code_attended_transfer.trim())
    } else {
        settings
            .enable_feature_code_blind_transfer
            .then(|| settings.feature_code_blind_transfer.trim())
    }
    .filter(|code| !code.is_empty());

    if let Some(code) = configured_code {
        if target_user.starts_with(code) {
            return Some(target_user.to_string());
        }
        return Some(format!("{code}{target_user}"));
    }

    if target_user.starts_with('#') || target_user.starts_with('*') {
        return Some(target_user.to_string());
    }

    None
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test]
    async fn dialog_auth_rejects_replacement_credentials_even_at_the_same_endpoint() {
        let (engine, _peer) = crate::sip::dialog::tests::offline_dialog(CallState::Connected).await;
        let auth = |method| {
            engine.build_dialog_auth_header(
                1,
                407,
                "Digest realm=\"example.invalid\", nonce=\"synthetic\"",
                method,
                "sip:peer@example.invalid",
            )
        };
        assert!(auth("REFER").is_ok());
        engine
            .registered_accounts
            .write()
            .get_mut("account-1")
            .unwrap()
            .call_id_header = "replacement".into();
        assert!(auth("REFER").is_err());
        assert!(auth("BYE").is_err());
    }

    fn refer_notify(
        event: &str,
        subscription_state: &str,
        content_type: &str,
        body: &str,
    ) -> String {
        format!(
            "NOTIFY sip:1001@192.0.2.20:5060 SIP/2.0\r\n\
             Via: SIP/2.0/UDP 192.0.2.10:5060;branch=z9hG4bK-notify\r\n\
             Max-Forwards: 70\r\n\
             From: <sip:1002@pbx.example>;tag=remote-tag\r\n\
             To: <sip:1001@pbx.example>;tag=local-tag\r\n\
             Call-ID: synthetic-dialog\r\n\
             CSeq: 43 NOTIFY\r\n\
             Event: {event}\r\n\
             Subscription-State: {subscription_state}\r\n\
             Content-Type: {content_type}\r\n\
             Content-Length: {length}\r\n\r\n{body}",
            length = body.len(),
        )
    }

    #[test]
    fn response_route_set_is_reversed_and_preserves_parameters() {
        let response = "SIP/2.0 200 OK\r\n\
                        Record-Route: <sip:edge.example;lr>, <sip:core.example;transport=udp;lr>\r\n\
                        Contact: <sip:1002@192.0.2.10:5060>\r\n\r\n";
        assert_eq!(
            dialog_route_set_from_response(response),
            vec![
                "<sip:core.example;transport=udp;lr>",
                "<sip:edge.example;lr>"
            ]
        );
    }

    #[test]
    fn loose_route_keeps_remote_target_as_request_uri() {
        let routes = vec![
            "<sip:core.example;lr>".to_string(),
            "<sip:edge.example;transport=udp;lr>".to_string(),
        ];
        let routing = dialog_request_routing("sip:1002@192.0.2.10:5060", &routes).unwrap();
        assert_eq!(routing.request_uri, "sip:1002@192.0.2.10:5060");
        assert_eq!(
            routing.route_headers,
            "Route: <sip:core.example;lr>, <sip:edge.example;transport=udp;lr>\r\n"
        );
    }

    #[test]
    fn strict_route_moves_remote_target_to_final_route() {
        let routes = vec![
            "<sip:strict.example>".to_string(),
            "<sip:edge.example;lr>".to_string(),
        ];
        let routing = dialog_request_routing("sip:1002@192.0.2.10:5060", &routes).unwrap();
        assert_eq!(routing.request_uri, "sip:strict.example");
        assert_eq!(
            routing.route_headers,
            "Route: <sip:edge.example;lr>, <sip:1002@192.0.2.10:5060>\r\n"
        );
    }

    #[test]
    fn uppercase_dialog_scheme_keeps_route_and_verified_peer() {
        let peer: SocketAddr = "192.0.2.10:5060".parse().unwrap();
        let routes = vec!["<SIP:192.0.2.10:5060;lr>".to_string()];
        let routing = dialog_request_routing("SIP:1002@192.0.2.10:5060", &routes).unwrap();
        assert_eq!(routing.request_uri, "SIP:1002@192.0.2.10:5060");
        assert_eq!(routing.route_headers, "Route: <SIP:192.0.2.10:5060;lr>\r\n");
        assert_eq!(
            verified_dialog_destination(&routing.next_hop_uri, peer),
            Ok(peer)
        );
        assert!(dialog_request_routing("SIPS:1002@192.0.2.10", &routes).is_err());
        assert!(dialog_request_routing("SIP:1002@192.0.2.10\r\nInjected: x", &routes).is_err());
    }

    #[test]
    fn refer_request_preserves_dialog_and_contains_one_safe_target() {
        let request = build_refer_request(ReferRequestParts {
            request_uri: "sip:1002@192.0.2.10:5060",
            route_headers: "Route: <sip:edge.example;lr>\r\n",
            ip: "192.0.2.20",
            port: 5060,
            branch: "z9hG4bK-synthetic",
            rport: ";rport",
            local_user: "1001",
            local_domain: "pbx.example",
            local_tag: "local-tag",
            remote_uri: "sip:1002@pbx.example",
            remote_tag: "remote-tag",
            call_id_header: "synthetic-dialog",
            cseq: 42,
            target_uri: "sip:1003@pbx.example",
            auth_header: None,
        });

        assert!(request.starts_with("REFER sip:1002@192.0.2.10:5060 SIP/2.0\r\n"));
        assert!(request.contains("Route: <sip:edge.example;lr>\r\n"));
        assert!(request.contains("From: <sip:1001@pbx.example>;tag=local-tag\r\n"));
        assert!(request.contains("To: <sip:1002@pbx.example>;tag=remote-tag\r\n"));
        assert!(request.contains("Call-ID: synthetic-dialog\r\n"));
        assert!(request.contains("CSeq: 42 REFER\r\n"));
        assert_eq!(request.matches("Refer-To:").count(), 1);
        assert!(request.contains("Refer-To: <sip:1003@pbx.example>\r\n"));
        assert!(request.ends_with("Content-Length: 0\r\n\r\n"));
    }

    #[test]
    fn refer_notify_requires_the_dialog_transport() {
        let packet = refer_notify("refer", "terminated", "message/sipfrag", "SIP/2.0 200 OK")
            .replace("SIP/2.0/UDP", "SIP/2.0/TCP");
        assert!(parse_refer_notify_on(&packet, "SIP/2.0/TCP").is_ok());
        assert!(parse_refer_notify_on(&packet, "SIP/2.0/TLS").is_err());
        assert!(parse_refer_notify_on(&packet, "SIP/2.0/UDP").is_err());
    }

    #[test]
    fn final_refer_notify_parses_only_sipfrag_status() {
        let message = refer_notify(
            "refer;id=42",
            "terminated;reason=noresource",
            "message/sipfrag;version=2.0",
            "SIP/2.0 200 OK",
        );
        let parsed = parse_refer_notify(&message).unwrap();
        assert_eq!(parsed.call_id, "synthetic-dialog");
        assert_eq!(parsed.cseq, 43);
        assert_eq!(parsed.event_id, Some(42));
        assert!(parsed.subscription_terminated);
        assert_eq!(parsed.sipfrag_status, 200);
    }

    #[test]
    fn failed_refer_notify_is_a_terminal_failure_not_dialog_success() {
        let message = refer_notify(
            "refer",
            "terminated;reason=noresource",
            "message/sipfrag",
            "SIP/2.0 486 Busy Here\r\nWarning: synthetic text is ignored",
        );
        let parsed = parse_refer_notify(&message).unwrap();
        assert!(parsed.subscription_terminated);
        assert_eq!(parsed.sipfrag_status, 486);
    }

    #[test]
    fn malformed_or_unrelated_notify_is_rejected() {
        let wrong_event = refer_notify(
            "presence",
            "active;expires=60",
            "message/sipfrag",
            "SIP/2.0 100 Trying",
        );
        assert_eq!(
            parse_refer_notify(&wrong_event).unwrap_err(),
            ReferNotifyParseError::BadEvent
        );

        let wrong_type = refer_notify("refer", "terminated", "text/plain", "SIP/2.0 200 OK");
        assert_eq!(
            parse_refer_notify(&wrong_type).unwrap_err(),
            ReferNotifyParseError::Malformed
        );

        let wrong_length = refer_notify("refer", "terminated", "message/sipfrag", "SIP/2.0 200 OK")
            .replace("Content-Length: 14", "Content-Length: 15");
        assert_eq!(
            parse_refer_notify(&wrong_length).unwrap_err(),
            ReferNotifyParseError::Malformed
        );
    }

    #[test]
    fn notify_cseq_distinguishes_new_duplicate_and_late_input() {
        assert_eq!(
            classify_notify_cseq(Some(43), None, 43),
            NotifyCseqDisposition::Retransmission
        );
        assert_eq!(
            classify_notify_cseq(None, Some(44), 44),
            NotifyCseqDisposition::Retransmission
        );
        assert_eq!(
            classify_notify_cseq(None, Some(44), 43),
            NotifyCseqDisposition::OutOfOrder
        );
        assert_eq!(
            classify_notify_cseq(Some(43), Some(44), 45),
            NotifyCseqDisposition::New
        );
    }

    #[test]
    fn refer_udp_retransmission_backoff_is_bounded_and_provisional_uses_t2() {
        let first = next_refer_retransmit_interval(REFER_T1, false);
        let second = next_refer_retransmit_interval(first, false);
        let third = next_refer_retransmit_interval(second, false);
        let capped = next_refer_retransmit_interval(third, false);

        assert_eq!(first, Duration::from_secs(1));
        assert_eq!(second, Duration::from_secs(2));
        assert_eq!(third, REFER_T2);
        assert_eq!(capped, REFER_T2);
        assert_eq!(next_refer_retransmit_interval(REFER_T1, true), REFER_T2);
        assert_eq!(REFER_TIMER_F, REFER_T1 * 64);
    }

    #[tokio::test]
    async fn dropped_first_bye_is_retransmitted_until_matched_final_response() {
        let client = super::super::wire::SipSocket::from(
            tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap(),
        );
        let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = peer.local_addr().unwrap();
        let (response_tx, mut responses) = mpsc::channel(2);
        let received = Arc::new(AtomicUsize::new(0));
        let received_by_peer = Arc::clone(&received);

        let peer_task = tokio::spawn(async move {
            let mut buffer = [0u8; 1024];
            let (first_len, _) = peer.recv_from(&mut buffer).await.unwrap();
            assert!(std::str::from_utf8(&buffer[..first_len])
                .unwrap()
                .starts_with("BYE "));
            received_by_peer.fetch_add(1, Ordering::SeqCst);

            let (second_len, _) = peer.recv_from(&mut buffer).await.unwrap();
            assert!(std::str::from_utf8(&buffer[..second_len])
                .unwrap()
                .starts_with("BYE "));
            received_by_peer.fetch_add(1, Ordering::SeqCst);
            response_tx
                .send(DialogResponse {
                    status: 200,
                    challenge: None,
                })
                .await
                .unwrap();
        });

        let response = run_bounded_non_invite(
            &client,
            b"BYE sip:1002@127.0.0.1 SIP/2.0\r\nContent-Length: 0\r\n\r\n",
            peer_addr,
            &mut responses,
            NonInviteTimers {
                t1: Duration::from_millis(10),
                t2: Duration::from_millis(20),
                timer_f: Duration::from_millis(250),
                cancellation_poll: Duration::from_millis(5),
            },
            || true,
        )
        .await
        .unwrap();

        peer_task.await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(received.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn full_notify_queue_does_not_acknowledge_or_commit_terminal_outcome() {
        let (event_tx, mut events) = mpsc::channel(1);
        event_tx
            .try_send(ReferEvent::Notify {
                sipfrag_status: 100,
                subscription_terminated: false,
            })
            .unwrap();
        let mut pending = PendingRefer {
            cseq: 42,
            via_branch: "z9hG4bK-refer".to_string(),
            destination: "192.0.2.10:5060".parse().unwrap(),
            final_response_status: Some(202),
            last_notify_cseq: Some(43),
            require_event_id: false,
            subscription_counted: true,
            event_tx,
            pending_bye: None,
        };
        let mut last_completed = Some(43);
        let terminal = ReferEvent::Notify {
            sipfrag_status: 200,
            subscription_terminated: true,
        };

        assert_eq!(
            enqueue_refer_notify(
                &mut pending,
                &mut last_completed,
                44,
                None,
                terminal.clone(),
            ),
            NotifyEnqueueDisposition::QueueUnavailable
        );
        assert_eq!(pending.last_notify_cseq, Some(43));
        assert_eq!(last_completed, Some(43));

        let _ = events.try_recv().unwrap();
        assert_eq!(
            enqueue_refer_notify(&mut pending, &mut last_completed, 44, None, terminal,),
            NotifyEnqueueDisposition::Accepted
        );
        assert_eq!(pending.last_notify_cseq, Some(44));
        assert_eq!(last_completed, Some(44));
        assert!(matches!(
            events.try_recv().unwrap(),
            ReferEvent::Notify {
                sipfrag_status: 200,
                subscription_terminated: true
            }
        ));
    }

    #[test]
    fn later_refer_subscriptions_require_matching_event_id() {
        assert!(refer_event_id_matches(false, None, 42));
        assert!(refer_event_id_matches(false, Some(42), 42));
        assert!(!refer_event_id_matches(false, Some(41), 42));
        assert!(!refer_event_id_matches(true, None, 42));
        assert!(!refer_event_id_matches(true, Some(41), 42));
        assert!(refer_event_id_matches(true, Some(42), 42));
    }

    #[test]
    fn alpha_dialog_next_hop_must_match_established_ipv4_peer() {
        let peer: SocketAddr = "192.0.2.10:5060".parse().unwrap();
        assert_eq!(
            verified_dialog_destination("sip:192.0.2.10:5060;lr", peer).unwrap(),
            peer
        );
        assert!(verified_dialog_destination("sip:192.0.2.11:5060;lr", peer).is_err());
        assert!(verified_dialog_destination("sip:edge.example;lr", peer).is_err());
        assert!(verified_dialog_destination("sip:192.0.2.10:5070;lr", peer).is_err());
    }
}
