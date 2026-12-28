use std::borrow::Cow;
use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use tokio::sync::watch;
use tracing::{debug, error, info, warn};

use crate::models::{
    Account, RegistrationError, RegistrationStatus, RegistrationStatusSimple, Transport,
};

use super::auth::compute_digest_auth;
use super::parsing::{extract_header, extract_param, extract_single_header, header_section};
use super::state::try_send_sip_event;
use super::transaction::{generate_branch, generate_tag};
use super::validation::{validate_account, MAX_REGISTER_EXPIRY_SECS, MIN_REGISTER_EXPIRY_SECS};
use super::USER_AGENT;
use super::{SipEngine, SipEvent};

const INITIAL_REGISTER_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const REGISTER_TRANSACTION_TIMEOUT: Duration = Duration::from_secs(32);
const REGISTER_T1: Duration = Duration::from_millis(500);
const REGISTER_T2: Duration = Duration::from_secs(4);
const REMOVAL_VERIFY_DELAY: Duration = Duration::from_millis(500);
const REGISTER_SEND_ERROR: &str = "Could not send SIP REGISTER datagram";
const PREVIOUS_ACCOUNT_NOT_OFFLINE: &str =
    "Previous SIP account disconnection was not confirmed. Check its status and try again.";
pub(crate) const CURRENT_ACCOUNT_NOT_REGISTERED_ERROR: &str =
    "SIP account is not registered with the current configuration";

#[derive(Clone)]
pub(super) struct RegistrationContext {
    pub(super) account: Account,
    pub(super) registered: bool,
    pub(super) cseq: u32,
    pub(super) call_id_header: String,
    pub(super) local_tag: String,
    pub(super) via_branch: String,
    pub(super) server_addr: Option<SocketAddr>,
    /// The one auxiliary flow for large requests from a UDP-bound mixed account.
    pub(super) mixed_tcp: Option<SocketAddr>,
    pub(super) pending_unregister: bool,
    /// The single read-only binding query following a still-listed removal.
    pub(super) querying_removal: bool,
    pub(super) unregister_failed: bool,
    /// A normal REGISTER failed locally but the registrar may still own a binding.
    pub(super) binding_uncertain: bool,
    // Only a correlated removal or readback confirming absence sets this to
    // true. Losing/replacing a context must not release a waiting handover.
    pub(super) unregister_confirmation: Option<watch::Sender<bool>>,
    pub(super) registration_started_at: Option<Instant>,
    pub(super) re_register_generation: u64,
    /// Binding lifetime requested for the current REGISTER transaction. A
    /// registrar may raise this through 423/Min-Expires without mutating the
    /// user-configured account snapshot used for call authorization.
    pub(super) requested_register_expiry_secs: u32,
    pub(super) tls_binding_until: Option<Instant>,
    pub(super) last_completed_cseq: Option<u32>,
    pub(super) last_provisional_cseq: Option<u32>,
    pub(super) transaction_notify: Arc<tokio::sync::Notify>,
    pub(super) refresh_timer_notify: Arc<tokio::sync::Notify>,
    pub(super) auth_attempts: u8,
    pub(super) last_keep_alive_at: Instant,
}

impl RegistrationContext {
    pub(super) fn owns_mixed_flow(&self, peer: SocketAddr) -> bool {
        self.account.transport == Transport::UdpTcp
            && super::wire::is_tcp(peer)
            && self.mixed_tcp == Some(peer)
            && self.server_addr == Some(super::wire::physical_peer(peer))
    }

    pub(super) fn authorizes_dialog(&self, registration_id: &str, peer: SocketAddr) -> bool {
        self.registered
            && !self.pending_unregister
            && self.call_id_header == registration_id
            && (self.server_addr == Some(peer) || self.owns_mixed_flow(peer))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RegisterTransactionKey {
    account_id: String,
    call_id: String,
    via_branch: String,
    cseq: u32,
}

#[derive(Clone, Copy)]
struct RegisterClientTransactionTimers {
    t1: Duration,
    t2: Duration,
    timer_f: Duration,
}

impl RegisterClientTransactionTimers {
    const SIP_DEFAULT: Self = Self {
        t1: REGISTER_T1,
        t2: REGISTER_T2,
        timer_f: REGISTER_TRANSACTION_TIMEOUT,
    };
}

fn next_register_retransmit_interval(
    current: Duration,
    timers: RegisterClientTransactionTimers,
) -> Duration {
    current.saturating_mul(2).min(timers.t2)
}

fn bounded_register_send_timeout(interval: Duration, remaining_timer_f: Duration) -> Duration {
    INITIAL_REGISTER_SEND_TIMEOUT
        .min(interval)
        .min(remaining_timer_f)
}

fn begin_next_register_transaction(context: &mut RegistrationContext) {
    // Wake the old transaction before replacing its correlation key so it can
    // observe cancellation immediately instead of lingering until T2.
    context.transaction_notify.notify_one();
    context.cseq = context.cseq.saturating_add(1);
    context.via_branch = generate_branch();
    context.last_completed_cseq = None;
    context.last_provisional_cseq = None;
    context.transaction_notify = Arc::new(tokio::sync::Notify::new());
    context.registration_started_at = Some(Instant::now());
}

fn mark_register_transaction_proceeding(context: &mut RegistrationContext, cseq: u32) -> bool {
    if context.last_provisional_cseq == Some(cseq) {
        return false;
    }
    context.last_provisional_cseq = Some(cseq);
    context.transaction_notify.notify_one();
    true
}

fn cancel_refresh_timer(context: &RegistrationContext) {
    context.refresh_timer_notify.notify_one();
}

fn replace_refresh_timer(context: &mut RegistrationContext) -> Arc<tokio::sync::Notify> {
    cancel_refresh_timer(context);
    context.refresh_timer_notify = Arc::new(tokio::sync::Notify::new());
    Arc::clone(&context.refresh_timer_notify)
}

fn registration_context_matches(
    context: &RegistrationContext,
    transaction: &RegisterTransactionKey,
) -> bool {
    context.call_id_header == transaction.call_id
        && context.via_branch == transaction.via_branch
        && context.cseq == transaction.cseq
}

/// Compare the immutable account snapshot that produced a successful binding
/// with the current settings snapshot. Runtime-only registration status is
/// deliberately excluded: it is a presentation field, not part of the SIP
/// identity or binding configuration.
fn registration_account_matches(registered: &Account, current: &Account) -> bool {
    registered.id == current.id
        && registered.label == current.label
        && registered.server == current.server
        && registered.port == current.port
        && registered.username == current.username
        && registered.domain == current.domain
        && registered.auth_id == current.auth_id
        && registered.password == current.password
        && registered.has_password == current.has_password
        && registered.display_name == current.display_name
        && registered.dialing_prefix == current.dialing_prefix
        && registered.proxy == current.proxy
        && registered.transport == current.transport
        && registered.srtp == current.srtp
        && registered.ice_enabled == current.ice_enabled
        && registered.stun_server == current.stun_server
        && registered.keep_alive == current.keep_alive
        && registered.register_refresh == current.register_refresh
        && registered.publish_presence == current.publish_presence
        && registered.enabled == current.enabled
}

fn remove_registration_transaction(
    registrations: &mut HashMap<String, RegistrationContext>,
    transaction: &RegisterTransactionKey,
) -> Option<RegistrationContext> {
    let matches = registrations
        .get(&transaction.account_id)
        .is_some_and(|context| registration_context_matches(context, transaction));
    let removed = matches
        .then(|| registrations.remove(&transaction.account_id))
        .flatten();
    if let Some(context) = removed.as_ref() {
        context.transaction_notify.notify_one();
        cancel_refresh_timer(context);
    }
    removed
}

/// An unanswered REGISTER may already have created a binding. A rejected
/// refresh also leaves the previous successful binding potentially alive.
/// Keep its identity for confirmed removal while closing local call admission.
fn fail_registration_transaction(
    registrations: &mut HashMap<String, RegistrationContext>,
    transaction: &RegisterTransactionKey,
) -> Option<RegistrationContext> {
    let context = registrations.get_mut(&transaction.account_id)?;
    if !registration_context_matches(context, transaction) {
        return None;
    }
    if context.pending_unregister || context.registered || context.binding_uncertain {
        context.binding_uncertain = true;
        context.registered = false;
        context.unregister_failed = context.pending_unregister;
        context.unregister_confirmation.take();
        context.last_completed_cseq = Some(context.cseq);
        context.registration_started_at = None;
        context.transaction_notify.notify_one();
        cancel_refresh_timer(context);
        Some(context.clone())
    } else {
        remove_registration_transaction(registrations, transaction)
    }
}

fn fail_unconfirmed_transaction(
    registrations: &mut HashMap<String, RegistrationContext>,
    transaction: &RegisterTransactionKey,
) -> Option<RegistrationContext> {
    let context = registrations.get_mut(&transaction.account_id)?;
    if !registration_context_matches(context, transaction) {
        return None;
    }
    context.binding_uncertain = true;
    if !context.pending_unregister && context.server_addr.is_some_and(super::wire::is_stream) {
        // A lost response can hide a successful refresh. Retain the later
        // expiry even if the stream closes after this timer was cleared.
        let until =
            Instant::now() + Duration::from_secs(context.requested_register_expiry_secs.into());
        context.tls_binding_until = Some(
            context
                .tls_binding_until
                .map_or(until, |old| old.max(until)),
        );
    }
    fail_registration_transaction(registrations, transaction)
}

fn register_transaction_is_pending(
    registrations: &HashMap<String, RegistrationContext>,
    transaction: &RegisterTransactionKey,
) -> bool {
    registrations
        .get(&transaction.account_id)
        .is_some_and(|context| {
            registration_context_matches(context, transaction)
                && context.last_completed_cseq != Some(transaction.cseq)
        })
}

fn register_transaction_received_provisional(
    registrations: &HashMap<String, RegistrationContext>,
    transaction: &RegisterTransactionKey,
) -> bool {
    registrations
        .get(&transaction.account_id)
        .is_some_and(|context| {
            registration_context_matches(context, transaction)
                && context.last_provisional_cseq == Some(transaction.cseq)
        })
}

async fn run_register_client_transaction(
    socket: Arc<super::wire::SipSocket>,
    registrations: Arc<parking_lot::RwLock<HashMap<String, RegistrationContext>>>,
    event_tx: tokio::sync::mpsc::Sender<SipEvent>,
    transaction: RegisterTransactionKey,
    mut request: String,
    destination: SocketAddr,
    timers: RegisterClientTransactionTimers,
) {
    let reliable = super::wire::is_stream(destination);
    if reliable {
        zeroize::Zeroize::zeroize(&mut request);
    }
    let Some(transaction_notify) = registrations
        .read()
        .get(&transaction.account_id)
        .filter(|context| registration_context_matches(context, &transaction))
        .map(|context| Arc::clone(&context.transaction_notify))
    else {
        return;
    };
    let started_at = tokio::time::Instant::now();
    let deadline = started_at + timers.timer_f;
    let mut interval = timers.t1;
    let mut retransmit_at = started_at + interval;
    let mut provisional_received = false;

    loop {
        let wake_at = if reliable {
            deadline
        } else {
            retransmit_at.min(deadline)
        };
        let woke_by_notification = tokio::select! {
            _ = tokio::time::sleep_until(wake_at) => false,
            _ = transaction_notify.notified() => true,
        };

        if !register_transaction_is_pending(&registrations.read(), &transaction) {
            return;
        }

        if tokio::time::Instant::now() >= deadline {
            let removed = {
                let mut contexts = registrations.write();
                if register_transaction_is_pending(&contexts, &transaction) {
                    fail_unconfirmed_transaction(&mut contexts, &transaction)
                } else {
                    None
                }
            };
            if let Some(context) = removed {
                let (status, message) = if context.pending_unregister {
                    (
                        "unregisterFailed",
                        "Unregister was not confirmed before timeout".to_string(),
                    )
                } else {
                    ("error", "Request Timeout".to_string())
                };
                warn!(
                    timeout_secs = timers.timer_f.as_secs(),
                    "[SIP] REGISTER client transaction timed out"
                );
                try_send_sip_event(
                    &event_tx,
                    SipEvent::RegistrationStatus {
                        account_id: transaction.account_id,
                        status: status.to_string(),
                        message,
                    },
                );
            }
            return;
        }

        if woke_by_notification {
            if register_transaction_received_provisional(&registrations.read(), &transaction) {
                provisional_received = true;
                interval = timers.t2;
                retransmit_at = tokio::time::Instant::now() + interval;
            }
            continue;
        }

        // Close the select race where a provisional response commits after
        // the sleep becomes ready but before the retransmit send.
        if !provisional_received
            && register_transaction_received_provisional(&registrations.read(), &transaction)
        {
            provisional_received = true;
            interval = timers.t2;
            retransmit_at = tokio::time::Instant::now() + interval;
            continue;
        }

        let remaining_timer_f = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining_timer_f.is_zero() {
            continue;
        }
        let send_result = tokio::time::timeout(
            bounded_register_send_timeout(interval, remaining_timer_f),
            socket.send_to(request.as_bytes(), destination),
        )
        .await;
        match send_result {
            Ok(result) => {
                if let Err(error) = ensure_complete_register_datagram_send(result, request.len()) {
                    warn!(
                        error_kind = ?error.kind(),
                        "[SIP] REGISTER retransmission transport failed"
                    );
                }
            }
            Err(_) => warn!("[SIP] REGISTER retransmission transport timed out"),
        }
        interval = if provisional_received {
            timers.t2
        } else {
            next_register_retransmit_interval(interval, timers)
        };
        retransmit_at = tokio::time::Instant::now() + interval;
    }
}

async fn run_re_registration_timer(
    engine: Weak<SipEngine>,
    account_id: String,
    generation: u64,
    delay: Duration,
    cancellation: Arc<tokio::sync::Notify>,
) {
    tokio::select! {
        _ = tokio::time::sleep(delay) => {}
        _ = cancellation.notified() => return,
    }

    let Some(engine) = engine.upgrade() else {
        return;
    };
    let refresh_started = {
        let mut registrations = engine.registered_accounts.write();
        let Some(context) = registrations.get_mut(&account_id) else {
            return;
        };
        if !context.registered
            || context.pending_unregister
            || context.re_register_generation != generation
            || !Arc::ptr_eq(&context.refresh_timer_notify, &cancellation)
        {
            return;
        }
        let Some(destination) = context.server_addr else {
            return;
        };

        let account = context.account.clone();
        let call_id = context.call_id_header.clone();
        let local_tag = context.local_tag.clone();
        begin_next_register_transaction(context);
        let cseq = context.cseq;
        let via_branch = context.via_branch.clone();
        let refresh = context.requested_register_expiry_secs.max(60);
        engine.send_register_msg(
            &account,
            &call_id,
            &local_tag,
            &via_branch,
            cseq,
            destination,
            Some(refresh),
            None,
        );
        true
    };

    if refresh_started {
        info!("[SIP] Sending re-REGISTER");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RegisterAuthHeader {
    Authorization,
    ProxyAuthorization,
}

impl RegisterAuthHeader {
    fn name(self) -> &'static str {
        match self {
            Self::Authorization => "Authorization",
            Self::ProxyAuthorization => "Proxy-Authorization",
        }
    }
}

fn register_auth_challenge(msg: &str, status: u16) -> Option<(&str, RegisterAuthHeader)> {
    match status {
        401 => extract_header(msg, "WWW-Authenticate")
            .map(|challenge| (challenge, RegisterAuthHeader::Authorization)),
        407 => extract_header(msg, "Proxy-Authenticate")
            .map(|challenge| (challenge, RegisterAuthHeader::ProxyAuthorization)),
        _ => None,
    }
}

fn register_auth_line(auth_header: Option<(&str, RegisterAuthHeader)>) -> String {
    auth_header
        .map(|(value, kind)| format!("{}: {value}\r\n", kind.name()))
        .unwrap_or_default()
}

fn ensure_complete_register_datagram_send(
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

async fn await_complete_register_datagram_send<F>(
    send: F,
    expected_len: usize,
    timeout: Duration,
) -> io::Result<()>
where
    F: Future<Output = io::Result<usize>>,
{
    let result = tokio::time::timeout(timeout, send)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "REGISTER datagram send timed out"))?;
    ensure_complete_register_datagram_send(result, expected_len)
}

fn remove_provisional_registration(
    registrations: &mut HashMap<String, RegistrationContext>,
    account_id: &str,
    call_id: &str,
    cseq: u32,
    via_branch: &str,
) -> Option<bool> {
    let matches_transaction = registrations.get(account_id).is_some_and(|ctx| {
        !ctx.registered
            && ctx.call_id_header == call_id
            && ctx.cseq == cseq
            && ctx.via_branch == via_branch
    });
    if !matches_transaction {
        return None;
    }
    let removed = registrations.remove(account_id).map(|context| {
        context.transaction_notify.notify_one();
        cancel_refresh_timer(&context);
        context.pending_unregister
    });
    removed
}

fn response_cseq(msg: &str, expected_method: &str) -> Option<u32> {
    let mut parts = extract_single_header(msg, "CSeq")?.split_whitespace();
    let number = parts.next()?.parse::<u32>().ok()?;
    let method = parts.next()?;
    (method.eq_ignore_ascii_case(expected_method) && parts.next().is_none()).then_some(number)
}

fn response_registration_expires_on(
    msg: &str,
    username: &str,
    fallback: u32,
    (host, port, transport): (&str, u16, &str),
) -> u32 {
    let headers = normalized_registration_headers(msg);
    let mut implicit_stream_expiry = None;
    let mut rewritten_udp_expiry = None;
    for contact in registration_contacts(&headers) {
        let Some(expires) =
            extract_param(contact, "expires").and_then(|value| value.parse::<u32>().ok())
        else {
            continue;
        };
        let address = split_sip_header_value(contact, ';')
            .first()
            .copied()
            .unwrap_or_default();
        let uri = address
            .strip_suffix('>')
            .and_then(|v| v.rsplit_once('<'))
            .map_or(address, |(_, uri)| uri);
        if matches_advertised_contact_on(uri, username, host, port, Some(transport)) {
            // A missing transport may be a UDP binding at the same endpoint.
            // Use it for a stream only if the registrar omitted an explicit match.
            if transport == "udp" || !matches_advertised_contact(uri, username, host, port) {
                return expires;
            }
            implicit_stream_expiry.get_or_insert(expires);
            continue;
        }
        // Some registrars rewrite the UDP endpoint for NAT. Prefer the
        // advertised Contact and never inherit another transport's lifetime.
        if transport == "udp"
            && rewritten_udp_expiry.is_none()
            && uri.split_once(':').is_some_and(|(scheme, rest)| {
                scheme.eq_ignore_ascii_case("sip")
                    && rest
                        .split_once('@')
                        .is_some_and(|(user, _)| unescape_uri_unreserved(user) == username)
            })
            && extract_param(uri, "transport").is_none_or(|t| t.eq_ignore_ascii_case("udp"))
        {
            rewritten_udp_expiry = Some(expires);
        }
    }
    implicit_stream_expiry
        .or(rewritten_udp_expiry)
        .or_else(|| {
            extract_single_header(&headers, "Expires").and_then(|value| value.parse::<u32>().ok())
        })
        .unwrap_or(fallback)
}

fn registration_contacts(msg: &str) -> impl Iterator<Item = &str> {
    header_section(msg)
        .lines()
        .filter_map(|line| {
            let (name, value) = line.trim().split_once(':')?;
            (name.eq_ignore_ascii_case("Contact") || name.eq_ignore_ascii_case("m"))
                .then_some(value.trim())
        })
        .flat_map(|value| split_sip_header_value(value, ','))
}

// RFC 3261 §19.1.4 treats an unreserved character and its percent encoding as equal.
fn unescape_uri_unreserved(value: &str) -> Cow<'_, str> {
    if !value.contains('%') {
        return Cow::Borrowed(value);
    }
    let mut result = String::with_capacity(value.len());
    let mut remaining = value;
    while let Some((prefix, tail)) = remaining.split_once('%') {
        result.push_str(prefix);
        let decoded = tail
            .get(..2)
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) =
            decoded.filter(|b| b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(b))
        {
            result.push(char::from(byte));
            remaining = &tail[2..];
        } else {
            result.push('%');
            remaining = tail;
        }
    }
    result.push_str(remaining);
    Cow::Owned(result)
}

fn matches_advertised_contact(uri: &str, username: &str, host: &str, port: u16) -> bool {
    matches_advertised_contact_on(uri, username, host, port, None)
}

fn stream_transport(peer: SocketAddr) -> Option<&'static str> {
    if super::wire::is_tls(peer) {
        Some("tls")
    } else if super::wire::is_tcp(peer) {
        Some("tcp")
    } else {
        None
    }
}

fn matches_advertised_contact_on(
    uri: &str,
    username: &str,
    host: &str,
    port: u16,
    transport: Option<&str>,
) -> bool {
    let Some((scheme, address)) = uri.split_once(':') else {
        return false;
    };
    let Some((user, location)) = address.split_once('@') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("sip")
        || unescape_uri_unreserved(user) != username
        || location.contains('?')
    {
        return false;
    }
    let mut fields = location.split(';');
    let Some((reported_host, reported_port)) =
        fields.next().and_then(|field| field.rsplit_once(':'))
    else {
        return false;
    };
    // A registrar can normalize away the transport parameter. Treat the same
    // user and endpoint as still bound unless the transport differs.
    let mut seen_transport = false;
    reported_host.eq_ignore_ascii_case(host)
        && reported_port.parse::<u16>() == Ok(port)
        && !fields.any(|parameter| {
            let name = parameter
                .split_once('=')
                .map_or(parameter, |(name, _)| name);
            let name = unescape_uri_unreserved(name);
            if name.eq_ignore_ascii_case("transport") {
                let duplicate = std::mem::replace(&mut seen_transport, true);
                return duplicate
                    || !parameter.split_once('=').is_some_and(|(_, value)| {
                        transport.is_some_and(|expected| value.eq_ignore_ascii_case(expected))
                    });
            }
            ["user", "ttl", "method", "maddr"]
                .iter()
                .any(|key| name.eq_ignore_ascii_case(key))
        })
}

// SIP HCOLON permits SP/HTAB before the colon. Normalize before checking
// singleton Expires so differently spaced duplicates are still ambiguous.
fn normalized_registration_headers(msg: &str) -> Cow<'_, str> {
    let headers = header_section(msg);
    if !headers.contains("\n ")
        && !headers.contains("\n\t")
        && !headers.contains(" :")
        && !headers.contains("\t:")
    {
        return Cow::Borrowed(headers);
    }
    let mut lines = headers.lines();
    let mut unfolded = String::with_capacity(headers.len());
    unfolded.push_str(lines.next().unwrap_or_default());
    for line in lines {
        if line.starts_with([' ', '\t']) {
            unfolded.push(' ');
            unfolded.push_str(line.trim_start_matches([' ', '\t']));
        } else {
            unfolded.push_str("\r\n");
            if let Some((name, value)) = line.split_once(':') {
                unfolded.push_str(name.trim_end_matches([' ', '\t']));
                unfolded.push(':');
                unfolded.push_str(value);
            } else {
                unfolded.push_str(line);
            }
        }
    }
    Cow::Owned(unfolded)
}

#[cfg(test)]
fn removal_leaves_contact_listed(msg: &str, username: &str, host: &str, port: u16) -> bool {
    removal_leaves_contact_listed_on(msg, username, host, port, None)
}

fn removal_leaves_contact_listed_on(
    msg: &str,
    username: &str,
    host: &str,
    port: u16,
    transport: Option<&str>,
) -> bool {
    let headers = normalized_registration_headers(msg);
    let global_expiry = extract_single_header(&headers, "Expires");
    let mut contacts = registration_contacts(&headers);
    contacts.any(|contact| {
        let mut fields = split_sip_header_value(contact, ';').into_iter();
        let address = fields.next().unwrap_or_default();
        let uri = address
            .strip_suffix('>')
            .and_then(|name_addr| name_addr.rsplit_once('<'))
            .map_or(address, |(_, uri)| uri);
        // Wildcards, empty entries and malformed contacts cannot establish
        // absence. Distinct, well-formed bindings may belong to other devices.
        if !valid_binding_contact(contact, uri) {
            return true;
        }
        if !matches_advertised_contact_on(uri, username, host, port, transport) {
            return false;
        }
        let mut expiries = fields.filter_map(|parameter| {
            let (name, value) = parameter.split_once('=').unwrap_or((parameter, ""));
            name.trim()
                .eq_ignore_ascii_case("expires")
                .then_some(value.trim())
        });
        let expiry = expiries.next().or(global_expiry);
        // An entry without an unambiguous zero lifetime can still route calls.
        expiries.next().is_some()
            || !expiry.is_some_and(|value| !value.is_empty() && value.bytes().all(|b| b == b'0'))
    })
}

fn valid_binding_contact(contact: &str, uri: &str) -> bool {
    // Reuse the name-addr parser's quote and bracket checks before treating
    // a nonmatching URI as another device's binding.
    if super::parsing::validated_tag(contact).is_err() || uri.contains(['<', '>', '"', ' ', '\t']) {
        return false;
    }
    let Some((scheme, target)) = uri.split_once(':') else {
        return false;
    };
    if !(scheme.eq_ignore_ascii_case("sip") || scheme.eq_ignore_ascii_case("sips")) {
        return false;
    }
    let location = match target.split_once('@') {
        Some(("", _)) => return false,
        Some((_, location)) => location,
        None => target,
    };
    let mut fields = location.split('?').next().unwrap_or_default().split(';');
    let authority = fields.next().unwrap_or_default();
    let host = if let Some((host, port)) = authority.rsplit_once(':') {
        if !port.bytes().all(|b| b.is_ascii_digit()) || !port.parse::<u16>().is_ok_and(|p| p > 0) {
            return false;
        }
        host
    } else {
        authority
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
    {
        return false;
    }
    let mut seen_transport = false;
    for field in fields {
        let (name, value) = field.split_once('=').unwrap_or((field, ""));
        if name.is_empty() {
            return false;
        }
        if unescape_uri_unreserved(name).eq_ignore_ascii_case("transport") {
            if seen_transport
                || value.is_empty()
                || !value.bytes().all(super::parsing::is_sip_token_byte)
            {
                return false;
            }
            seen_transport = true;
        }
    }
    true
}

fn split_sip_header_value(value: &str, separator: char) -> Vec<&str> {
    let mut values = Vec::new();
    let mut start = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    let mut angle_depth = 0u32;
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
                _ if ch == separator && angle_depth == 0 => {
                    values.push(value[start..index].trim());
                    start = index + ch.len_utf8();
                }
                _ => {}
            }
        }
    }
    values.push(value[start..].trim());
    values
}

impl SipEngine {
    fn start_register_client_transaction(
        &self,
        transaction: RegisterTransactionKey,
        request: String,
        destination: SocketAddr,
    ) {
        let Some(socket) = self.socket.as_ref().map(Arc::clone) else {
            return;
        };
        tauri::async_runtime::spawn(run_register_client_transaction(
            socket,
            Arc::clone(&self.registered_accounts),
            self.event_tx.clone(),
            transaction,
            request,
            destination,
            RegisterClientTransactionTimers::SIP_DEFAULT,
        ));
    }

    pub(super) fn ensure_account_registered_with_current_configuration(
        &self,
        account: &Account,
    ) -> Result<(String, SocketAddr), String> {
        self.registered_accounts
            .read()
            .get(&account.id)
            .filter(|context| {
                context.registered
                    && !context.pending_unregister
                    && registration_account_matches(&context.account, account)
            })
            .and_then(|context| Some((context.call_id_header.clone(), context.server_addr?)))
            .ok_or_else(|| CURRENT_ACCOUNT_NOT_REGISTERED_ERROR.to_string())
    }

    /// Select a flow once per new request. Authentication and all subsequent
    /// dialog traffic use the chosen destination even when their sizes change.
    pub(super) async fn initial_request_destination(
        &self,
        account: &Account,
        registration_id: &str,
        registered: SocketAddr,
        request_bytes: usize,
    ) -> Result<SocketAddr, String> {
        if account.transport != Transport::UdpTcp
            || !registered.is_ipv4()
            || !super::wire::uses_tcp_for_size(request_bytes)
        {
            return Ok(registered);
        }
        let socket = self.socket.as_ref().ok_or("SIP socket not available")?;
        let current = |ctx: &RegistrationContext| {
            ctx.server_addr == Some(registered)
                && ctx.authorizes_dialog(registration_id, registered)
                && registration_account_matches(&ctx.account, account)
        };
        let active_flow = |ctx: &RegistrationContext| {
            ctx.mixed_tcp.filter(|peer| {
                ctx.owns_mixed_flow(*peer) && socket.local_stream_addr(*peer).is_some()
            })
        };
        {
            let registrations = self.registered_accounts.read();
            let ctx = registrations
                .get(&account.id)
                .filter(|ctx| current(ctx))
                .ok_or(CURRENT_ACCOUNT_NOT_REGISTERED_ERROR)?;
            if let Some(flow) = active_flow(ctx) {
                return Ok(flow);
            }
        }

        // Only connect to the bound registrar. Never hold a registration
        // lock over network I/O or attach a socket to a replacement account.
        let token = socket
            .connect_tcp(registered)
            .await
            .map_err(|_| "Mixed SIP TCP connection failed")?;
        let selected = self
            .registered_accounts
            .write()
            .get_mut(&account.id)
            .filter(|ctx| current(ctx))
            .and_then(|ctx| {
                active_flow(ctx).or_else(|| {
                    socket.local_stream_addr(token)?;
                    ctx.mixed_tcp = Some(token);
                    Some(token)
                })
            });
        if selected != Some(token) {
            socket.close_stream(token);
        }
        selected.ok_or_else(|| CURRENT_ACCOUNT_NOT_REGISTERED_ERROR.to_string())
    }

    pub async fn register_account(
        &self,
        account: &Account,
        shutting_down: &AtomicBool,
    ) -> Result<(), String> {
        validate_account(account)?;
        if self.tls_handover_blocked(account, Instant::now()) {
            return Err(PREVIOUS_ACCOUNT_NOT_OFFLINE.into());
        }
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };

        {
            let regs = self.registered_accounts.read();
            if let Some(ctx) = regs.get(&account.id) {
                if ctx.registered && !ctx.pending_unregister {
                    info!("[SIP] Account already registered; skipping duplicate REGISTER");
                    self.emit_reg_status(&account.id, "registered", "");
                    return Ok(());
                }
                return Err(
                    "Another registration transition is unresolved for this account".to_string(),
                );
            }
            if regs.keys().any(|id| id != &account.id) {
                return Err("Another SIP account is already active".to_string());
            }
        }

        if shutting_down.load(Ordering::Acquire) || !self.running.load(Ordering::Acquire) {
            return Err("SIP engine has stopped".to_string());
        }
        // Pick the REGISTER flow once. Authentication, refreshes and removal
        // must use the same Contact, even if later requests change size.
        let cseq = 1u32;
        let call_id_header = format!("{}@{}", uuid::Uuid::new_v4(), self.local_ip);
        let local_tag = generate_tag();
        let via_branch = generate_branch();
        let request = self.build_register_msg(
            account,
            &call_id_header,
            &local_tag,
            &via_branch,
            cseq,
            Some(account.register_refresh),
            None,
        );
        let tls = account.transport == Transport::Tls;
        let tcp = account.transport == Transport::Tcp
            || (account.transport == Transport::UdpTcp
                && super::wire::uses_tcp_for_size(request.len()));
        let peer = if tls || tcp {
            self.resolve_stream_peer(&account.server, account.port)
                .await
        } else {
            self.resolve_sip_addr(&account.server, account.port)
        }
        .ok_or_else(|| {
            self.emit_reg_status(&account.id, "error", "Cannot resolve SIP server");
            "Cannot resolve SIP server".to_string()
        })?;
        let resolved = if tls {
            socket.connect_tls(&account.server, peer).await.map_err(|error| {
                let reason = if error.contains("certificate") {
                    "TLS certificate verification failed. Check the SIP server name and certificate trust."
                } else {
                    "TLS connection failed. Check the SIP server, TLS port and network."
                };
                self.emit_reg_status(&account.id, "error", reason);
                reason.to_string()
            })?
        } else if tcp {
            socket.connect_tcp(peer).await.map_err(|_| {
                let reason = "TCP connection failed. Check the SIP server, port and network.";
                self.emit_reg_status(&account.id, "error", reason);
                reason.to_string()
            })?
        } else {
            peer
        };

        {
            let mut registrations = self.registered_accounts.write();
            // Shutdown marks admission closed before taking this lock to remove
            // each binding. DNS resolution may have spanned that entire pass.
            if shutting_down.load(Ordering::Acquire) || !self.running.load(Ordering::Acquire) {
                return Err("SIP engine has stopped".to_string());
            }
            if self.tls_handover_blocked(account, Instant::now()) {
                return Err(PREVIOUS_ACCOUNT_NOT_OFFLINE.into());
            }
            if let Some(context) = registrations.get(&account.id) {
                if context.registered && !context.pending_unregister {
                    drop(registrations);
                    info!("[SIP] Account already registered; skipping duplicate REGISTER");
                    self.emit_reg_status(&account.id, "registered", "");
                    return Ok(());
                }
                return Err(
                    "Another registration transition is unresolved for this account".to_string(),
                );
            }
            if registrations.keys().any(|id| id != &account.id) {
                return Err("Another SIP account is already active".to_string());
            }

            registrations.insert(
                account.id.clone(),
                RegistrationContext {
                    account: account.clone(),
                    registered: false,
                    cseq,
                    call_id_header: call_id_header.clone(),
                    local_tag: local_tag.clone(),
                    via_branch: via_branch.clone(),
                    server_addr: Some(resolved),
                    mixed_tcp: None,
                    pending_unregister: false,
                    querying_removal: false,
                    unregister_failed: false,
                    binding_uncertain: false,
                    unregister_confirmation: None,
                    registration_started_at: None,
                    re_register_generation: 0,
                    requested_register_expiry_secs: account.register_refresh,
                    tls_binding_until: None,
                    last_completed_cseq: None,
                    last_provisional_cseq: None,
                    transaction_notify: Arc::new(tokio::sync::Notify::new()),
                    refresh_timer_notify: Arc::new(tokio::sync::Notify::new()),
                    auth_attempts: 0,
                    last_keep_alive_at: Instant::now(),
                },
            );
        }

        if let Err(error) = self.send_initial_register_msg(&request, resolved).await {
            let removed_after_cancellation = remove_provisional_registration(
                &mut self.registered_accounts.write(),
                &account.id,
                &call_id_header,
                cseq,
                &via_branch,
            );
            if removed_after_cancellation == Some(false) {
                self.emit_reg_status(&account.id, "error", &error);
            }
            return Err(error);
        }

        let (cancelled_unregister, registration_cancelled) = {
            let mut regs = self.registered_accounts.write();
            let Some(context) = regs.get_mut(&account.id) else {
                return Err("Registration request was cancelled".to_string());
            };
            if context.call_id_header != call_id_header {
                return Err("Registration request was superseded".to_string());
            }

            let initial_transaction_is_current =
                context.cseq == cseq && context.via_branch == via_branch;
            if initial_transaction_is_current {
                context.registration_started_at = Some(Instant::now());
            }
            if context.pending_unregister && initial_transaction_is_current {
                begin_next_register_transaction(context);
                (
                    Some((
                        context.account.clone(),
                        context.call_id_header.clone(),
                        context.local_tag.clone(),
                        context.via_branch.clone(),
                        context.cseq,
                        context.server_addr,
                    )),
                    true,
                )
            } else {
                (None, context.pending_unregister)
            }
        };

        if let Some((account, call_id, local_tag, via_branch, cseq, server_addr)) =
            cancelled_unregister
        {
            let transaction = RegisterTransactionKey {
                account_id: account.id.clone(),
                call_id: call_id.clone(),
                via_branch: via_branch.clone(),
                cseq,
            };
            let Some(server_addr) = server_addr else {
                fail_registration_transaction(&mut self.registered_accounts.write(), &transaction);
                self.emit_reg_status(
                    &account.id,
                    "unregisterFailed",
                    "Registrar address is unavailable",
                );
                return Err("Could not cancel SIP registration".to_string());
            };
            let unregister_request = self.build_register_msg(
                &account,
                &call_id,
                &local_tag,
                &via_branch,
                cseq,
                Some(0),
                None,
            );
            if let Err(error) = self
                .send_initial_register_msg(&unregister_request, server_addr)
                .await
            {
                fail_registration_transaction(&mut self.registered_accounts.write(), &transaction);
                self.emit_reg_status(&account.id, "unregisterFailed", &error);
                return Err("Could not cancel SIP registration".to_string());
            }
            self.start_register_client_transaction(transaction, unregister_request, server_addr);
            info!("[SIP] Sent unregister for a cancelled initial registration");
            return Err("Registration request was cancelled".to_string());
        }
        if registration_cancelled {
            return Err("Registration request was cancelled".to_string());
        }

        self.start_register_client_transaction(
            RegisterTransactionKey {
                account_id: account.id.clone(),
                call_id: call_id_header,
                via_branch,
                cseq,
            },
            request,
            resolved,
        );

        info!("[SIP] Sending REGISTER");
        Ok(())
    }

    pub fn unregister_account(&self, account_id: &str) {
        let _ = self.start_unregister(account_id);
    }

    fn start_unregister(&self, account_id: &str) -> Option<watch::Receiver<bool>> {
        let mut regs = self.registered_accounts.write();
        let Some(context) = regs.get_mut(account_id) else {
            self.emit_reg_status(account_id, "unregistered", "");
            return None;
        };
        Some(self.begin_unregister(account_id, context))
    }

    fn begin_unregister(
        &self,
        account_id: &str,
        ctx: &mut RegistrationContext,
    ) -> watch::Receiver<bool> {
        let confirmation = ctx
            .unregister_confirmation
            .get_or_insert_with(|| watch::channel(false).0)
            .subscribe();
        if ctx.pending_unregister && !ctx.unregister_failed {
            return confirmation;
        }

        ctx.querying_removal = false;
        cancel_refresh_timer(ctx);
        if !ctx.registered
            && !ctx.pending_unregister
            && !ctx.binding_uncertain
            && ctx.registration_started_at.is_none()
        {
            ctx.pending_unregister = true;
            self.emit_reg_status(account_id, "unregistering", "");
            debug!("[SIP] Cancellation requested for initial registration send");
            return confirmation;
        }

        ctx.pending_unregister = true;
        ctx.registered = false;
        let Some(server_addr) = ctx.server_addr else {
            ctx.unregister_failed = true;
            ctx.unregister_confirmation.take();
            self.emit_reg_status(
                account_id,
                "unregisterFailed",
                "Registrar address is unavailable",
            );
            return confirmation;
        };
        begin_next_register_transaction(ctx);
        ctx.unregister_failed = false;
        ctx.auth_attempts = 0;
        self.emit_reg_status(account_id, "unregistering", "");
        self.send_register_msg(
            &ctx.account,
            &ctx.call_id_header,
            &ctx.local_tag,
            &ctx.via_branch,
            ctx.cseq,
            server_addr,
            Some(0),
            None,
        );
        confirmation
    }

    pub async fn unregister_account_confirmed(&self, account_id: &str) -> Result<(), String> {
        let Some(confirmation) = self.start_unregister(account_id) else {
            return Ok(());
        };
        Self::wait_for_unregister(confirmation).await
    }

    async fn wait_for_unregister(mut confirmation: watch::Receiver<bool>) -> Result<(), String> {
        // Both removal and its optional query have a Timer F and up to two
        // authentication retries. Cancellation can also wait for the first send.
        let timeout = INITIAL_REGISTER_SEND_TIMEOUT
            + REGISTER_TRANSACTION_TIMEOUT * 6
            + REMOVAL_VERIFY_DELAY
            + Duration::from_secs(1);
        let result =
            tokio::time::timeout(timeout, confirmation.wait_for(|confirmed| *confirmed)).await;
        match result {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(_)) => Err("The SIP server did not confirm unregister. Try again.".to_string()),
            Err(_) => Err("Unregister confirmation timed out".to_string()),
        }
    }

    fn registration_failure_status(&self, account_id: &str) -> &'static str {
        if self
            .registered_accounts
            .read()
            .get(account_id)
            .is_some_and(|context| context.pending_unregister)
        {
            "unregisterFailed"
        } else {
            "error"
        }
    }

    pub(crate) async fn confirm_previous_accounts_offline(
        &self,
        target: &Account,
    ) -> Result<(), String> {
        // Release old configurations and unresolved bindings even when the user
        // reconnects after the loss of a TLS flow.
        if self.tls_handover_blocked(target, Instant::now()) {
            return Err(PREVIOUS_ACCOUNT_NOT_OFFLINE.into());
        }
        // Confirm any live registration, including an earlier attempt that
        // reconnects the same account, before discarding its old Call-ID/CSeq.
        let confirmations: Vec<_> = self
            .registered_accounts
            .write()
            .iter_mut()
            .filter(|(id, context)| {
                id.as_str() != target.id
                    || !registration_account_matches(&context.account, target)
                    || context.pending_unregister
                    || context.binding_uncertain
            })
            .map(|(id, context)| self.begin_unregister(id, context))
            .collect();
        for confirmation in confirmations {
            Self::wait_for_unregister(confirmation)
                .await
                .map_err(|_| PREVIOUS_ACCOUNT_NOT_OFFLINE.to_string())?;
        }
        Ok(())
    }

    fn build_register_msg(
        &self,
        account: &Account,
        call_id: &str,
        local_tag: &str,
        branch: &str,
        cseq: u32,
        expires: Option<u32>,
        auth_header: Option<(&str, RegisterAuthHeader)>,
    ) -> String {
        let ip = self.contact_ip();
        let port = self.local_port();
        let user = &account.username;
        let domain = if account.domain.is_empty() {
            &account.server
        } else {
            &account.domain
        };

        let auth_line = register_auth_line(auth_header);
        // RFC 3261 §10.2.3: a REGISTER without Contact reads the bindings.
        // Never send a lifetime or a wildcard for a read-only query.
        let binding_headers = if let Some(expires) = expires {
            let contact_expiry = if expires == 0 { ";expires=0" } else { "" };
            format!("Contact: <sip:{user}@{ip}:{port}>{contact_expiry}\r\n{auth_line}Expires: {expires}\r\n")
        } else {
            auth_line
        };

        format!(
            "REGISTER sip:{domain} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
             Max-Forwards: 70\r\n\
             From: <sip:{user}@{domain}>;tag={local_tag}\r\n\
             To: <sip:{user}@{domain}>\r\n\
             Call-ID: {call_id}\r\n\
             CSeq: {cseq} REGISTER\r\n\
             {binding_headers}\
             Allow: INVITE, ACK, CANCEL, BYE, MESSAGE, OPTIONS\r\n\
             User-Agent: {USER_AGENT}\r\n\
               Content-Length: 0\r\n\r\n",
            rport = self.via_rport_param(),
        )
    }

    fn send_register_msg(
        &self,
        account: &Account,
        call_id: &str,
        local_tag: &str,
        branch: &str,
        cseq: u32,
        server_addr: SocketAddr,
        expires: Option<u32>,
        auth_header: Option<(&str, RegisterAuthHeader)>,
    ) {
        let Some(socket) = &self.socket else { return };
        let msg = self.build_register_msg(
            account,
            call_id,
            local_tag,
            branch,
            cseq,
            expires,
            auth_header,
        );

        debug!("[SIP] Sending REGISTER datagram");
        match ensure_complete_register_datagram_send(
            socket.try_send_to(msg.as_bytes(), server_addr),
            msg.len(),
        ) {
            Ok(()) => {
                debug!("[SIP] REGISTER datagram sent");
            }
            Err(e) => {
                error!("[SIP] Failed to send REGISTER: {e}");
            }
        }
        self.start_register_client_transaction(
            RegisterTransactionKey {
                account_id: account.id.clone(),
                call_id: call_id.to_string(),
                via_branch: branch.to_string(),
                cseq,
            },
            msg,
            server_addr,
        );
    }

    async fn send_initial_register_msg(
        &self,
        msg: &str,
        server_addr: SocketAddr,
    ) -> Result<(), String> {
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };

        debug!("[SIP] Waiting to send initial REGISTER datagram");
        match await_complete_register_datagram_send(
            socket.send_to(msg.as_bytes(), server_addr),
            msg.len(),
            INITIAL_REGISTER_SEND_TIMEOUT,
        )
        .await
        {
            Ok(()) => {
                debug!("[SIP] Initial REGISTER datagram sent");
                Ok(())
            }
            Err(error) => {
                error!(error_kind = ?error.kind(), "[SIP] Failed to send initial REGISTER");
                Err(REGISTER_SEND_ERROR.to_string())
            }
        }
    }

    fn start_re_registration_timer(
        engine: Weak<Self>,
        account_id: String,
        expires: u32,
        generation: u64,
        cancellation: Arc<tokio::sync::Notify>,
    ) {
        let delay = Duration::from_secs((expires as u64 * 3) / 4);
        info!(
            delay_secs = delay.as_secs(),
            "[SIP] Scheduled re-registration"
        );

        tokio::spawn(run_re_registration_timer(
            engine,
            account_id,
            generation,
            delay,
            cancellation,
        ));
    }

    /// Observe the single confirmed binding without copying account credentials.
    pub(crate) fn registered_account_id(&self) -> Option<String> {
        self.registered_accounts
            .read()
            .iter()
            .find_map(|(id, ctx)| (ctx.registered && !ctx.pending_unregister).then(|| id.clone()))
    }

    pub fn get_registration_status(&self, account_id: &str) -> RegistrationStatus {
        let regs = self.registered_accounts.read();
        if let Some(ctx) = regs.get(account_id) {
            if ctx.pending_unregister {
                RegistrationStatus::Simple(if ctx.unregister_failed {
                    RegistrationStatusSimple::UnregisterFailed
                } else {
                    RegistrationStatusSimple::Unregistering
                })
            } else if ctx.registered {
                RegistrationStatus::Simple(RegistrationStatusSimple::Registered)
            } else if ctx.binding_uncertain {
                RegistrationStatus::Error { error: RegistrationError {
                    message: "Registration could not be confirmed. Disconnect or reconnect this account.".to_string(),
                }}
            } else {
                RegistrationStatus::Simple(RegistrationStatusSimple::Registering)
            }
        } else {
            RegistrationStatus::Simple(RegistrationStatusSimple::Unregistered)
        }
    }

    pub(super) fn handle_register_response(
        self: &Arc<Self>,
        msg: &str,
        status: u16,
        src: SocketAddr,
    ) {
        let call_id_h = extract_single_header(msg, "Call-ID").unwrap_or_default();
        let Some(response_branch) = super::transaction::response_branch(msg, src) else {
            return;
        };
        let Some(cseq) = response_cseq(msg, "REGISTER") else {
            debug!("[SIP] Dropped malformed REGISTER response");
            return;
        };

        let transaction = {
            let mut regs = self.registered_accounts.write();
            regs.iter_mut()
                .find(|(_, ctx)| {
                    ctx.call_id_header == call_id_h
                        && ctx.via_branch == response_branch
                        && ctx.cseq == cseq
                        && ctx.last_completed_cseq != Some(cseq)
                        // Offline can be requested while the first REGISTER send
                        // is still completing. Its reply cannot confirm the
                        // higher-CSeq removal that will be sent immediately after.
                        && !(ctx.pending_unregister && ctx.registration_started_at.is_none())
                        && ctx
                            .server_addr
                            .is_some_and(|server| super::wire::matches_peer(server, src))
                })
                .map(|(account_id, context)| {
                    if status < 200 {
                        mark_register_transaction_proceeding(context, cseq);
                    } else {
                        context.last_completed_cseq = Some(cseq);
                        context.transaction_notify.notify_one();
                    }
                    let transaction = RegisterTransactionKey {
                        account_id: account_id.clone(),
                        call_id: call_id_h.to_string(),
                        via_branch: response_branch.to_string(),
                        cseq,
                    };
                    (transaction, context.pending_unregister)
                })
        };

        let Some((transaction, is_unregister)) = transaction else {
            debug!("[SIP] Dropped unmatched REGISTER response");
            return;
        };

        if status < 200 {
            debug!("[SIP] Received provisional REGISTER response {status}");
            return;
        }

        match status {
            200 => {
                if is_unregister {
                    let (username, querying_removal) = {
                        let registrations = self.registered_accounts.read();
                        let Some(context) = registrations
                            .get(&transaction.account_id)
                            .filter(|context| registration_context_matches(context, &transaction))
                        else {
                            return;
                        };
                        (context.account.username.clone(), context.querying_removal)
                    };
                    let (host, port) = self.signaling_contact(src);
                    if removal_leaves_contact_listed_on(
                        msg,
                        &username,
                        &host,
                        port,
                        Some(stream_transport(src).unwrap_or("udp")),
                    ) {
                        if !querying_removal {
                            self.verify_removal_after_delay(transaction);
                            return;
                        }
                        if fail_registration_transaction(
                            &mut self.registered_accounts.write(),
                            &transaction,
                        )
                        .is_some()
                        {
                            self.emit_reg_status(
                                &transaction.account_id,
                                "unregisterFailed",
                                "Registrar did not confirm removal of this binding",
                            );
                        }
                        return;
                    }
                    let removed = remove_registration_transaction(
                        &mut self.registered_accounts.write(),
                        &transaction,
                    );
                    if let Some(context) = removed {
                        if let Some(confirmation) = context.unregister_confirmation {
                            confirmation.send_replace(true);
                        }
                        info!("[SIP] Account unregistered successfully");
                        self.emit_reg_status(&transaction.account_id, "unregistered", "");
                    }
                    return;
                }

                let registration = {
                    let regs = self.registered_accounts.read();
                    regs.get(&transaction.account_id)
                        .filter(|context| {
                            !context.pending_unregister
                                && registration_context_matches(context, &transaction)
                        })
                        .map(|context| {
                            (
                                context.account.username.clone(),
                                context.requested_register_expiry_secs.max(60),
                            )
                        })
                };
                let Some((username, fallback_expires)) = registration else {
                    debug!("[SIP] Dropped stale REGISTER response after correlation");
                    return;
                };
                let (host, port) = self.signaling_contact(src);
                let expires = response_registration_expires_on(
                    msg,
                    &username,
                    fallback_expires,
                    (&host, port, stream_transport(src).unwrap_or("udp")),
                );
                if !(MIN_REGISTER_EXPIRY_SECS..=MAX_REGISTER_EXPIRY_SECS).contains(&expires) {
                    let mut registrations = self.registered_accounts.write();
                    let failed = if expires == 0 {
                        fail_registration_transaction(&mut registrations, &transaction)
                    } else {
                        fail_unconfirmed_transaction(&mut registrations, &transaction)
                    };
                    drop(registrations);
                    if failed.is_some() {
                        self.emit_reg_status(
                            &transaction.account_id,
                            "error",
                            "Registrar returned an unsupported binding lifetime",
                        );
                    }
                    return;
                }

                let (generation, refresh_cancellation) = {
                    let mut regs = self.registered_accounts.write();
                    let Some(context) = regs.get_mut(&transaction.account_id).filter(|context| {
                        !context.pending_unregister
                            && registration_context_matches(context, &transaction)
                    }) else {
                        debug!("[SIP] Dropped stale REGISTER success before commit");
                        return;
                    };
                    context.registered = true;
                    if super::wire::is_stream(src) {
                        context.tls_binding_until =
                            Some(Instant::now() + Duration::from_secs(expires.into()));
                    }
                    context.auth_attempts = 0;
                    context.registration_started_at = None;
                    context.last_keep_alive_at = Instant::now();
                    context.re_register_generation =
                        context.re_register_generation.saturating_add(1);
                    let refresh_cancellation = replace_refresh_timer(context);
                    (context.re_register_generation, refresh_cancellation)
                };
                self.emit_reg_status(&transaction.account_id, "registered", "");
                info!(
                    expires_secs = expires,
                    "[SIP] Account registered successfully"
                );

                SipEngine::start_re_registration_timer(
                    Arc::downgrade(self),
                    transaction.account_id,
                    expires,
                    generation,
                    refresh_cancellation,
                );
            }
            401 | 407 => {
                let auth_challenge = register_auth_challenge(msg, status);

                if let Some((challenge, auth_header)) = auth_challenge {
                    self.handle_register_auth_challenge(&transaction, challenge, auth_header);
                } else {
                    let removed = fail_registration_transaction(
                        &mut self.registered_accounts.write(),
                        &transaction,
                    )
                    .is_some();
                    if removed {
                        self.emit_reg_status(
                            &transaction.account_id,
                            self.registration_failure_status(&transaction.account_id),
                            "Auth challenge missing",
                        );
                        error!("[SIP] Registration 401/407 without auth challenge header");
                    }
                }
            }
            423 => {
                let min_expires =
                    extract_header(msg, "Min-Expires").and_then(|v| v.parse::<u32>().ok());
                if let Some(min) = min_expires.filter(|value| *value <= MAX_REGISTER_EXPIRY_SECS) {
                    let min = min.max(MIN_REGISTER_EXPIRY_SECS);
                    info!("[SIP] Server requires Min-Expires: {min}");
                    let retry = {
                        let mut regs = self.registered_accounts.write();
                        let Some(context) = regs
                            .get_mut(&transaction.account_id)
                            .filter(|context| registration_context_matches(context, &transaction))
                        else {
                            return;
                        };
                        if context.pending_unregister {
                            drop(regs);
                            if fail_registration_transaction(
                                &mut self.registered_accounts.write(),
                                &transaction,
                            )
                            .is_some()
                            {
                                self.emit_reg_status(
                                    &transaction.account_id,
                                    "unregisterFailed",
                                    "Unregister was rejected",
                                );
                            }
                            return;
                        }
                        let account = context.account.clone();
                        let call_id = context.call_id_header.clone();
                        let local_tag = context.local_tag.clone();
                        let server_addr = context.server_addr;
                        context.requested_register_expiry_secs = min;
                        begin_next_register_transaction(context);
                        let cseq = context.cseq;
                        let via_branch = context.via_branch.clone();
                        (account, call_id, local_tag, cseq, via_branch, server_addr)
                    };
                    if let (account, call_id, local_tag, cseq, via_branch, Some(addr)) = retry {
                        self.send_register_msg(
                            &account,
                            &call_id,
                            &local_tag,
                            &via_branch,
                            cseq,
                            addr,
                            Some(min),
                            None,
                        );
                    }
                } else {
                    let removed = fail_registration_transaction(
                        &mut self.registered_accounts.write(),
                        &transaction,
                    )
                    .is_some();
                    if removed {
                        self.emit_reg_status(
                            &transaction.account_id,
                            self.registration_failure_status(&transaction.account_id),
                            "423 Interval Too Brief",
                        );
                    }
                }
            }
            _ => {
                let removed = fail_registration_transaction(
                    &mut self.registered_accounts.write(),
                    &transaction,
                )
                .is_some();
                if removed {
                    self.emit_reg_status(
                        &transaction.account_id,
                        self.registration_failure_status(&transaction.account_id),
                        &format!("SIP {status}"),
                    );
                    warn!(sip_status = status, "[SIP] Registration failed");
                }
            }
        }
    }

    fn verify_removal_after_delay(self: &Arc<Self>, transaction: RegisterTransactionKey) {
        // Some registrars echo the previous binding before removal propagates.
        // The completed transaction suppresses duplicate replies during this
        // delay. Keep admission closed and preserve the original waiters.
        let engine = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(REMOVAL_VERIFY_DELAY).await;
            let Some(engine) = engine.upgrade() else {
                return;
            };
            let mut registrations = engine.registered_accounts.write();
            let Some(ctx) = registrations.get_mut(&transaction.account_id) else {
                return;
            };
            if !engine.running.load(Ordering::Acquire)
                || !registration_context_matches(ctx, &transaction)
                || !ctx.pending_unregister
                || ctx.unregister_failed
                || ctx.querying_removal
                || ctx.last_completed_cseq != Some(transaction.cseq)
            {
                return;
            }
            let Some(destination) = ctx.server_addr else {
                return;
            };
            ctx.querying_removal = true;
            ctx.auth_attempts = 0;
            begin_next_register_transaction(ctx);
            engine.send_register_msg(
                &ctx.account,
                &ctx.call_id_header,
                &ctx.local_tag,
                &ctx.via_branch,
                ctx.cseq,
                destination,
                None,
                None,
            );
        });
    }

    fn handle_register_auth_challenge(
        &self,
        transaction: &RegisterTransactionKey,
        auth_challenge: &str,
        auth_header: RegisterAuthHeader,
    ) {
        let (account, call_id, local_tag, via_branch, cseq, server_addr, expires) = {
            let mut regs = self.registered_accounts.write();
            let Some(ctx) = regs
                .get_mut(&transaction.account_id)
                .filter(|context| registration_context_matches(context, transaction))
            else {
                return;
            };
            if ctx.auth_attempts >= 2 {
                cancel_refresh_timer(ctx);
                ctx.transaction_notify.notify_one();
                fail_registration_transaction(&mut regs, transaction);
                drop(regs);
                self.emit_reg_status(
                    &transaction.account_id,
                    self.registration_failure_status(&transaction.account_id),
                    "Authentication retry limit reached",
                );
                return;
            }
            ctx.auth_attempts += 1;
            begin_next_register_transaction(ctx);
            (
                ctx.account.clone(),
                ctx.call_id_header.clone(),
                ctx.local_tag.clone(),
                ctx.via_branch.clone(),
                ctx.cseq,
                ctx.server_addr,
                if ctx.querying_removal {
                    None
                } else if ctx.pending_unregister {
                    Some(0)
                } else {
                    Some(ctx.requested_register_expiry_secs)
                },
            )
        };

        let domain = if account.domain.is_empty() {
            &account.server
        } else {
            &account.domain
        };
        let auth_user = if account.auth_id.is_empty() {
            &account.username
        } else {
            &account.auth_id
        };
        let uri = format!("sip:{domain}");

        let auth_response = compute_digest_auth(
            auth_challenge,
            auth_user,
            &account.password,
            "REGISTER",
            &uri,
        );

        let auth_transaction = RegisterTransactionKey {
            account_id: transaction.account_id.clone(),
            call_id: call_id.clone(),
            via_branch: via_branch.clone(),
            cseq,
        };

        if let Some(auth_line) = auth_response {
            if let Some(addr) = server_addr {
                self.send_register_msg(
                    &account,
                    &call_id,
                    &local_tag,
                    &via_branch,
                    cseq,
                    addr,
                    expires,
                    Some((&auth_line, auth_header)),
                );
                info!(
                    expires_secs = expires,
                    "[SIP] Re-sending REGISTER with authentication"
                );
            } else {
                fail_registration_transaction(
                    &mut self.registered_accounts.write(),
                    &auth_transaction,
                );
                self.emit_reg_status(
                    &transaction.account_id,
                    self.registration_failure_status(&transaction.account_id),
                    "Registrar address is unavailable",
                );
            }
        } else {
            fail_registration_transaction(&mut self.registered_accounts.write(), &auth_transaction);
            self.emit_reg_status(
                &transaction.account_id,
                self.registration_failure_status(&transaction.account_id),
                "Failed to compute digest",
            );
            error!("[SIP] Failed to compute digest auth for REGISTER");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::future::pending;
    use std::io::{Error, ErrorKind};
    use std::net::UdpSocket as StdUdpSocket;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::models::{Account, SrtpMode, Transport};

    use super::{
        await_complete_register_datagram_send, bounded_register_send_timeout,
        ensure_complete_register_datagram_send, mark_register_transaction_proceeding,
        next_register_retransmit_interval, register_auth_challenge, register_auth_line,
        register_transaction_is_pending, register_transaction_received_provisional,
        remove_provisional_registration, replace_refresh_timer, response_cseq,
        response_registration_expires_on, run_re_registration_timer,
        run_register_client_transaction, RegisterAuthHeader, RegisterClientTransactionTimers,
        RegisterTransactionKey, RegistrationContext, SipEngine,
        CURRENT_ACCOUNT_NOT_REGISTERED_ERROR, REGISTER_SEND_ERROR,
    };
    use crate::sip::parsing::{extract_header, extract_param};

    #[tokio::test]
    async fn unregister_waits_for_matching_success_and_rejected_attempt_remains_retryable() {
        let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut engine = SipEngine::without_transport_for_test();
        let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        socket.writable().await.unwrap();
        engine.socket = Some(Arc::new(socket.into()));
        let mut context = provisional_context("unregister-test", "z9hG4bK-original");
        context.registered = true;
        context.server_addr = Some(peer.local_addr().unwrap());
        engine
            .registered_accounts
            .write()
            .insert("account-1".into(), context);
        let engine = Arc::new(engine);
        for (status, succeeds) in [(503, false), (200, true)] {
            let task_engine = engine.clone();
            let waiting =
                tokio::spawn(
                    async move { task_engine.unregister_account_confirmed("account-1").await },
                );
            let mut buffer = [0u8; 4096];
            let (length, _) =
                tokio::time::timeout(Duration::from_secs(2), peer.recv_from(&mut buffer))
                    .await
                    .unwrap()
                    .unwrap();
            let request = std::str::from_utf8(&buffer[..length]).unwrap();
            assert!(request.contains("Expires: 0\r\n"));
            assert!(extract_header(request, "Contact")
                .unwrap()
                .ends_with(">;expires=0"));
            assert!(!waiting.is_finished());
            assert!(matches!(
                engine.get_registration_status("account-1"),
                crate::models::RegistrationStatus::Simple(
                    crate::models::RegistrationStatusSimple::Unregistering
                )
            ));
            assert!(!engine.is_trusted_signaling_peer(peer.local_addr().unwrap()));
            // Some registrars echo the removed Contact without a global Expires.
            let headers = ["Via", "From", "To", "Call-ID", "CSeq", "Contact"]
                .map(|name| format!("{name}: {}\r\n", extract_header(request, name).unwrap()))
                .join("");
            let response =
                format!("SIP/2.0 {status} Synthetic\r\n{headers}Content-Length: 0\r\n\r\n");
            engine.handle_register_response(
                &response.replace("unregister-test", "unmatched"),
                status,
                peer.local_addr().unwrap(),
            );
            assert!(!waiting.is_finished());
            engine.handle_register_response(&response, status, peer.local_addr().unwrap());
            assert_eq!(waiting.await.unwrap().is_ok(), succeeds);
            assert!(matches!(
                (engine.get_registration_status("account-1"), succeeds),
                (
                    crate::models::RegistrationStatus::Simple(
                        crate::models::RegistrationStatusSimple::Unregistered
                    ),
                    true
                ) | (
                    crate::models::RegistrationStatus::Simple(
                        crate::models::RegistrationStatusSimple::UnregisterFailed
                    ),
                    false
                )
            ));
        }
    }

    async fn receive_register(peer: &tokio::net::UdpSocket) -> (String, std::net::SocketAddr) {
        let mut bytes = [0; 4096];
        let (len, source) =
            tokio::time::timeout(Duration::from_secs(2), peer.recv_from(&mut bytes))
                .await
                .expect("registrar did not receive REGISTER")
                .unwrap();
        let message = std::str::from_utf8(&bytes[..len]).unwrap().to_owned();
        assert!(message.starts_with("REGISTER "));
        (message, source)
    }

    fn registrar_reply(request: &str, status: u16) -> String {
        let headers = ["Via", "From", "To", "Call-ID", "CSeq"]
            .map(|name| format!("{name}: {}\r\n", extract_header(request, name).unwrap()))
            .join("");
        format!("SIP/2.0 {status} Synthetic\r\n{headers}Content-Length: 0\r\n\r\n")
    }

    fn assert_binding_query(previous: &str, query: &str) {
        assert!(extract_header(query, "Contact").is_none());
        assert!(extract_header(query, "Expires").is_none());
        for header in ["Call-ID", "From", "To"] {
            assert!(extract_header(query, header) == extract_header(previous, header));
        }
        assert_eq!(
            response_cseq(query, "REGISTER").unwrap(),
            response_cseq(previous, "REGISTER").unwrap() + 1
        );
        assert!(extract_header(query, "Via") != extract_header(previous, "Via"));
    }

    #[tokio::test]
    async fn removal_readback_authenticates_without_mutating_any_binding() {
        let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let registrar = peer.local_addr().unwrap();
        let mut engine = SipEngine::without_transport_for_test();
        let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        socket.writable().await.unwrap();
        engine.socket = Some(Arc::new(socket.into()));
        let engine = Arc::new(engine);
        for (challenge, zero_contact) in [(401, false), (407, true)] {
            let mut ctx = provisional_context("read-back", "original");
            ctx.registered = true;
            ctx.server_addr = Some(registrar);
            engine
                .registered_accounts
                .write()
                .insert("account-1".into(), ctx);
            let waiting = engine.start_unregister("account-1").unwrap();
            let (removal, client) = receive_register(&peer).await;
            let binding = extract_header(&removal, "Contact")
                .unwrap()
                .trim_end_matches(";expires=0");
            let listed = registrar_reply(&removal, 200).replace(
                "Content-Length:",
                &format!("m: {binding}\r\nContent-Length:"),
            );
            engine.handle_register_response(&listed, 200, registrar);
            engine.handle_register_response(&listed, 200, registrar);
            let joined = engine.start_unregister("account-1").unwrap();
            let (query, source) = receive_register(&peer).await;
            assert_eq!(client, source);
            assert_binding_query(&removal, &query);
            assert!(engine.registered_account_id().is_none());
            let (header, auth) = if challenge == 401 {
                ("WWW-Authenticate", "Authorization")
            } else {
                ("Proxy-Authenticate", "Proxy-Authorization")
            };
            let challenge_reply = registrar_reply(&query, challenge).replace(
                "Content-Length:",
                &format!(
                    "{header}: Digest realm=\"test.invalid\", nonce=\"fixture\"\r\nContent-Length:"
                ),
            );
            engine.handle_register_response(&challenge_reply, challenge, registrar);
            let (retry, _) = receive_register(&peer).await;
            assert_binding_query(&query, &retry);
            assert!(extract_header(&retry, auth).is_some());
            for stale in [&removal, &query] {
                engine.handle_register_response(&registrar_reply(stale, 200), 200, registrar);
            }
            engine.handle_register_response(
                &registrar_reply(&retry, 200),
                200,
                "192.0.2.8:5060".parse().unwrap(),
            );
            assert!(!*waiting.borrow() && !*joined.borrow());
            let mut confirmed = registrar_reply(&retry, 200);
            if zero_contact {
                confirmed = confirmed.replace(
                    "Content-Length:",
                    &format!("Contact: {binding};expires=0\r\nContent-Length:"),
                );
            }
            engine.handle_register_response(&confirmed, 200, registrar);
            assert!(*waiting.borrow() && *joined.borrow());
            assert!(engine.registered_accounts.read().is_empty());
        }
        engine.stop();
    }

    #[tokio::test]
    async fn shutdown_cancels_delayed_removal_readback() {
        let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut engine = SipEngine::without_transport_for_test();
        let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        socket.writable().await.unwrap();
        engine.socket = Some(Arc::new(socket.into()));
        let mut ctx = provisional_context("cancel-readback", "original");
        ctx.registered = true;
        ctx.server_addr = Some(peer.local_addr().unwrap());
        engine
            .registered_accounts
            .write()
            .insert("account-1".into(), ctx);
        let engine = Arc::new(engine);
        let waiting = engine.start_unregister("account-1").unwrap();
        let (removal, _) = receive_register(&peer).await;
        let binding = extract_header(&removal, "Contact")
            .unwrap()
            .trim_end_matches(";expires=0");
        let response = registrar_reply(&removal, 200).replace(
            "Content-Length:",
            &format!("Contact: {binding};expires=60\r\nContent-Length:"),
        );
        engine.handle_register_response(&response, 200, peer.local_addr().unwrap());
        engine.stop();
        assert!(SipEngine::wait_for_unregister(waiting).await.is_err());
        assert!(tokio::time::timeout(
            super::REMOVAL_VERIFY_DELAY + Duration::from_millis(100),
            peer.recv_from(&mut [0; 1024]),
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn handover_sends_the_next_register_only_after_confirmed_offline() {
        use crate::commands::start_account_runtime;
        use crate::models::{RegistrationStatus, RegistrationStatusSimple};
        use std::sync::atomic::AtomicBool;

        let old_registrar = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let new_registrar = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut engine = SipEngine::without_transport_for_test();
        engine.socket = Some(Arc::new(
            tokio::net::UdpSocket::bind("127.0.0.1:0")
                .await
                .unwrap()
                .into(),
        ));
        let engine = Arc::new(engine);
        let listener = tokio::spawn(Arc::clone(&engine).recv_loop());
        let shutting_down = AtomicBool::new(false);
        let old = Account {
            port: old_registrar.local_addr().unwrap().port(),
            ..synthetic_account()
        };
        let target = Account {
            id: "account-2".into(),
            port: new_registrar.local_addr().unwrap().port(),
            ..synthetic_account()
        };
        start_account_runtime(&engine, &old, &shutting_down)
            .await
            .unwrap();
        let (initial, client) = receive_register(&old_registrar).await;
        assert!(extract_header(&initial, "Contact").unwrap().ends_with('>'));
        let old_success = registrar_reply(&initial, 200);
        old_registrar
            .send_to(old_success.as_bytes(), client)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            let mut events = engine.event_rx().lock().await;
            while let Some(event) = events.recv().await {
                if matches!(event, crate::sip::SipEvent::RegistrationStatus { account_id, status, .. }
                    if account_id == old.id && status == "registered") { return; }
            }
            panic!("event stream closed before registration");
        }).await.unwrap();

        for (final_status, still_bound) in [(503, false), (200, true), (200, false)] {
            let (result, ()) = tokio::join!(
                start_account_runtime(&engine, &target, &shutting_down),
                async {
                    let (removal, source) = receive_register(&old_registrar).await;
                    assert_eq!(extract_header(&removal, "Expires"), Some("0"));
                    assert_eq!(
                        extract_header(&removal, "Call-ID"),
                        extract_header(&initial, "Call-ID")
                    );
                    old_registrar
                        .send_to(old_success.as_bytes(), source)
                        .await
                        .unwrap();
                    old_registrar
                        .send_to(registrar_reply(&removal, 100).as_bytes(), source)
                        .await
                        .unwrap();
                    let final_request = if final_status == 200 && !still_bound {
                        let challenge = registrar_reply(&removal, 401).replace(
                            "Content-Length: 0",
                            "WWW-Authenticate: Digest realm=\"test.invalid\", nonce=\"fixture\"\r\nContent-Length: 0",
                        );
                        old_registrar
                            .send_to(challenge.as_bytes(), source)
                            .await
                            .unwrap();
                        let (retry, _) = receive_register(&old_registrar).await;
                        assert_eq!(extract_header(&retry, "Expires"), Some("0"));
                        assert!(extract_header(&retry, "Contact")
                            .unwrap()
                            .ends_with(">;expires=0"));
                        assert!(extract_header(&retry, "Authorization").is_some());
                        assert_ne!(
                            extract_header(&retry, "CSeq"),
                            extract_header(&removal, "CSeq")
                        );
                        old_registrar
                            .send_to(registrar_reply(&removal, 200).as_bytes(), source)
                            .await
                            .unwrap();
                        retry
                    } else {
                        removal
                    };
                    assert!(engine
                        .register_account(&target, &shutting_down)
                        .await
                        .is_err());
                    let mut bytes = [0; 4096];
                    assert!(
                        tokio::time::timeout(
                            Duration::from_millis(50),
                            new_registrar.recv_from(&mut bytes)
                        )
                        .await
                        .is_err(),
                        "target registrar received a premature REGISTER"
                    );
                    let contact = if still_bound {
                        extract_header(&final_request, "Contact")
                            .unwrap()
                            .trim_end_matches(";expires=0")
                            .replace('>', ";x-pbx=1>")
                    } else {
                        "<sip:1001@192.0.2.10:7777>".to_owned()
                    };
                    let response = registrar_reply(&final_request, final_status).replace(
                        "Content-Length:",
                        &format!("Contact: {contact};expires=300\r\nContent-Length:"),
                    );
                    old_registrar
                        .send_to(response.as_bytes(), source)
                        .await
                        .unwrap();
                    if still_bound {
                        let (query, _) = receive_register(&old_registrar).await;
                        assert_binding_query(&final_request, &query);
                        assert!(new_registrar.try_recv_from(&mut bytes).is_err());
                        let still_listed = registrar_reply(&query, 200).replace(
                            "Content-Length:",
                            &format!("Contact: {contact};expires=300\r\nContent-Length:"),
                        );
                        old_registrar
                            .send_to(still_listed.as_bytes(), source)
                            .await
                            .unwrap();
                    }
                }
            );
            if final_status == 503 || still_bound {
                assert_eq!(result, Err(super::PREVIOUS_ACCOUNT_NOT_OFFLINE.into()));
                assert!(matches!(
                    engine.get_registration_status(&old.id),
                    RegistrationStatus::Simple(RegistrationStatusSimple::UnregisterFailed)
                ));
                assert!(!engine.registered_accounts.read().contains_key(&target.id));
            } else {
                result.unwrap();
                let (next, _) = receive_register(&new_registrar).await;
                assert_eq!(extract_header(&next, "Expires"), Some("300"));
                assert_ne!(
                    extract_header(&next, "Call-ID"),
                    extract_header(&initial, "Call-ID")
                );
                assert!(!engine.registered_accounts.read().contains_key(&old.id));
            }
        }
        engine.stop();
        listener.await.unwrap();
    }

    #[tokio::test]
    async fn handover_cleans_up_an_unanswered_initial_register_or_a_rejected_refresh() {
        use crate::commands::start_account_runtime;
        use crate::models::RegistrationStatus;
        let old_peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let old_addr = old_peer.local_addr().unwrap();
        let new_peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let old = Account {
            port: old_addr.port(),
            ..synthetic_account()
        };
        let target = Account {
            id: "account-2".into(),
            port: new_peer.local_addr().unwrap().port(),
            ..synthetic_account()
        };
        let shutting_down = super::AtomicBool::new(false);
        for refuse_refresh in [false, true] {
            let socket = Arc::new(
                tokio::net::UdpSocket::bind("127.0.0.1:0")
                    .await
                    .unwrap()
                    .into(),
            );
            let mut engine = SipEngine::without_transport_for_test();
            engine.socket = Some(Arc::clone(&socket));
            let engine = Arc::new(engine);
            start_account_runtime(&engine, &old, &shutting_down)
                .await
                .unwrap();
            let (initial, _) = receive_register(&old_peer).await;
            if refuse_refresh {
                engine.handle_register_response(&registrar_reply(&initial, 200), 200, old_addr);
                let (generation, cancellation) = {
                    let registrations = engine.registered_accounts.read();
                    let binding = &registrations[&old.id];
                    (
                        binding.re_register_generation,
                        Arc::clone(&binding.refresh_timer_notify),
                    )
                };
                run_re_registration_timer(
                    Arc::downgrade(&engine),
                    old.id.clone(),
                    generation,
                    Duration::ZERO,
                    cancellation,
                )
                .await;
                let (refresh, _) = receive_register(&old_peer).await;
                engine.handle_register_response(&registrar_reply(&refresh, 503), 503, old_addr);
            } else {
                // The peer received the REGISTER. Its 200 is lost. Drive the
                // same transaction to Timer F without waiting 32 seconds.
                let transaction = {
                    let registrations = engine.registered_accounts.read();
                    let ctx = &registrations[&old.id];
                    RegisterTransactionKey {
                        account_id: old.id.clone(),
                        call_id: ctx.call_id_header.clone(),
                        via_branch: ctx.via_branch.clone(),
                        cseq: ctx.cseq,
                    }
                };
                run_register_client_transaction(
                    socket,
                    Arc::clone(&engine.registered_accounts),
                    engine.event_tx.clone(),
                    transaction,
                    initial.clone(),
                    old_addr,
                    RegisterClientTransactionTimers {
                        t1: Duration::from_secs(1),
                        t2: Duration::from_secs(4),
                        timer_f: Duration::from_millis(5),
                    },
                )
                .await;
            }
            assert!(matches!(
                engine.get_registration_status(&old.id),
                RegistrationStatus::Error { .. }
            ));
            assert!(engine
                .ensure_account_registered_with_current_configuration(&old)
                .is_err());
            let (switched, ()) = tokio::join!(
                start_account_runtime(&engine, &target, &shutting_down),
                async {
                    let (removal, _) = receive_register(&old_peer).await;
                    assert_eq!(extract_header(&removal, "Expires"), Some("0"));
                    assert_eq!(
                        extract_header(&removal, "Call-ID"),
                        extract_header(&initial, "Call-ID")
                    );
                    assert!(
                        response_cseq(&removal, "REGISTER").unwrap()
                            > response_cseq(&initial, "REGISTER").unwrap()
                    );
                    assert!(engine
                        .register_account(&target, &shutting_down)
                        .await
                        .is_err());
                    assert_eq!(
                        new_peer.try_recv_from(&mut [0; 128]).unwrap_err().kind(),
                        ErrorKind::WouldBlock
                    );
                    engine.handle_register_response(&registrar_reply(&removal, 200), 200, old_addr);
                }
            );
            switched.unwrap();
            let (next, _) = receive_register(&new_peer).await;
            assert_eq!(extract_header(&next, "Expires"), Some("300"));
            engine.stop();
        }
    }

    #[tokio::test]
    async fn first_refusal_releases_the_binding_but_positive_unsupported_lifetime_requires_cleanup()
    {
        let engine = Arc::new(SipEngine::without_transport_for_test());
        let source = "127.0.0.1:5060".parse().unwrap();
        for (status, retained) in [(403, false), (200, true)] {
            engine.registered_accounts.write().insert(
                "account-1".into(),
                provisional_context("first-call", "first-branch"),
            );
            let response = format!("SIP/2.0 {status} Synthetic\r\nVia: SIP/2.0/UDP 127.0.0.1;branch=first-branch\r\nCall-ID: first-call\r\nCSeq: 1 REGISTER\r\nExpires: 1\r\nContent-Length: 0\r\n\r\n");
            engine.handle_register_response(&response, status, source);
            assert_eq!(
                engine.registered_accounts.read().contains_key("account-1"),
                retained
            );
            if retained {
                assert!(engine.registered_accounts.read()["account-1"].binding_uncertain);
            }
        }
    }

    #[tokio::test]
    async fn an_already_closed_shutdown_fence_prevents_registration_at_admission() {
        let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let account = Account {
            port: peer.local_addr().unwrap().port(),
            ..synthetic_account()
        };
        let mut engine = SipEngine::without_transport_for_test();
        engine.socket = Some(Arc::new(
            tokio::net::UdpSocket::bind("127.0.0.1:0")
                .await
                .unwrap()
                .into(),
        ));
        assert!(engine
            .register_account(&account, &super::AtomicBool::new(true))
            .await
            .is_err());
        assert!(engine.registered_accounts.read().is_empty());
        assert_eq!(
            peer.try_recv_from(&mut [0; 128]).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    }

    #[tokio::test]
    async fn losing_a_context_or_receiving_the_initial_register_ok_cannot_confirm_handover() {
        let engine = Arc::new(SipEngine::without_transport_for_test());
        let mut original = provisional_context("handover-call", "z9hG4bK-initial");
        original.registration_started_at = None;
        let registrar = original.server_addr.unwrap();
        engine
            .registered_accounts
            .write()
            .insert("account-1".into(), original);
        let target = Account {
            id: "account-2".into(),
            ..synthetic_account()
        };
        let switching = engine.confirm_previous_accounts_offline(&target);
        tokio::pin!(switching);
        tokio::select! {
            biased;
            _ = &mut switching => panic!("unconfirmed initial REGISTER allowed a switch"),
            _ = std::future::ready(()) => {}
        }
        let response = "SIP/2.0 200 OK\r\nVia: SIP/2.0/UDP 127.0.0.1;branch=z9hG4bK-initial\r\nCall-ID: handover-call\r\nCSeq: 1 REGISTER\r\nContent-Length: 0\r\n\r\n";
        engine.handle_register_response(response, 200, registrar);
        assert!(engine.registered_accounts.read().contains_key("account-1"));
        engine.stop();
        assert_eq!(
            switching.await,
            Err(super::PREVIOUS_ACCOUNT_NOT_OFFLINE.into())
        );
    }

    #[test]
    fn my_day_observes_only_a_confirmed_registration() {
        let engine = SipEngine::without_transport_for_test();
        let mut ctx = provisional_context("registration-call", "registration-branch");
        engine
            .registered_accounts
            .write()
            .insert("a".into(), ctx.clone());
        assert_eq!(engine.registered_account_id(), None);
        ctx.registered = true;
        engine
            .registered_accounts
            .write()
            .insert("a".into(), ctx.clone());
        assert_eq!(engine.registered_account_id().as_deref(), Some("a"));
        ctx.pending_unregister = true;
        engine.registered_accounts.write().insert("a".into(), ctx);
        assert_eq!(engine.registered_account_id(), None);
    }

    fn synthetic_account() -> Account {
        Account {
            id: "account-1".to_string(),
            label: "Synthetic".to_string(),
            server: "127.0.0.1".to_string(),
            port: 5060,
            username: "1001".to_string(),
            domain: "pbx.invalid".to_string(),
            auth_id: "1001".to_string(),
            password: "synthetic-password".to_string(),
            has_password: true,
            display_name: "Synthetic User".to_string(),
            dialing_prefix: String::new(),
            proxy: String::new(),
            transport: Transport::Udp,
            srtp: SrtpMode::Disabled,
            ice_enabled: false,
            stun_server: String::new(),
            keep_alive: 15,
            register_refresh: 300,
            publish_presence: false,
            enabled: true,
            registration_status: None,
        }
    }

    fn provisional_context(call_id: &str, via_branch: &str) -> RegistrationContext {
        RegistrationContext {
            account: synthetic_account(),
            registered: false,
            cseq: 1,
            call_id_header: call_id.to_string(),
            local_tag: "local-tag".to_string(),
            via_branch: via_branch.to_string(),
            server_addr: Some("127.0.0.1:5060".parse().unwrap()),
            pending_unregister: false,
            querying_removal: false,
            unregister_failed: false,
            binding_uncertain: false,
            unregister_confirmation: None,
            registration_started_at: Some(Instant::now()),
            re_register_generation: 0,
            requested_register_expiry_secs: 300,
            tls_binding_until: None,
            mixed_tcp: None,
            last_completed_cseq: None,
            last_provisional_cseq: None,
            transaction_notify: Arc::new(tokio::sync::Notify::new()),
            refresh_timer_notify: Arc::new(tokio::sync::Notify::new()),
            auth_attempts: 0,
            last_keep_alive_at: Instant::now(),
        }
    }

    #[test]
    fn outgoing_call_guard_requires_exact_successfully_registered_snapshot() {
        let engine = SipEngine::new(None);
        let account = synthetic_account();
        let mut context = provisional_context("registration-call", "registration-branch");
        context.account = account.clone();
        context.registered = true;
        context.registration_started_at = None;
        engine
            .registered_accounts
            .write()
            .insert(account.id.clone(), context);

        assert!(engine
            .ensure_account_registered_with_current_configuration(&account)
            .is_ok());

        let mut edited = account.clone();
        edited.server = "new-pbx.invalid".to_string();
        assert_eq!(
            engine
                .ensure_account_registered_with_current_configuration(&edited)
                .unwrap_err(),
            CURRENT_ACCOUNT_NOT_REGISTERED_ERROR
        );

        // The rejected settings snapshot must not mutate or replace the
        // successfully registered runtime snapshot.
        assert_eq!(
            engine
                .registered_accounts
                .read()
                .get(&account.id)
                .unwrap()
                .account
                .server,
            account.server
        );
        engine.stop();
    }

    #[test]
    fn dialog_auth_is_bound_to_one_registration_and_peer_even_after_account_reuse() {
        let mut context = provisional_context("original", "branch");
        context.registered = true;
        let peer = context.server_addr.unwrap();
        assert!(context.authorizes_dialog("original", peer));
        assert!(!context.authorizes_dialog("original", "127.0.0.1:5099".parse().unwrap()));
        context.pending_unregister = true;
        assert!(!context.authorizes_dialog("original", peer));
        context.pending_unregister = false;
        context.call_id_header = "replacement".to_string();
        assert!(!context.authorizes_dialog("original", peer));
        context.registered = false;
        assert!(!context.authorizes_dialog("replacement", peer));
    }

    #[test]
    fn outgoing_call_guard_rejects_unregistering_or_refresh_only_contexts() {
        let engine = SipEngine::new(None);
        let account = synthetic_account();
        let mut context = provisional_context("registration-call", "registration-branch");
        context.account = account.clone();

        engine
            .registered_accounts
            .write()
            .insert(account.id.clone(), context);
        assert_eq!(
            engine
                .ensure_account_registered_with_current_configuration(&account)
                .unwrap_err(),
            CURRENT_ACCOUNT_NOT_REGISTERED_ERROR
        );

        {
            let mut registrations = engine.registered_accounts.write();
            let context = registrations.get_mut(&account.id).unwrap();
            context.registered = true;
            context.pending_unregister = true;
        }
        assert_eq!(
            engine
                .ensure_account_registered_with_current_configuration(&account)
                .unwrap_err(),
            CURRENT_ACCOUNT_NOT_REGISTERED_ERROR
        );
        engine.stop();
    }

    #[test]
    fn register_timer_e_backoff_is_exponential_and_capped_at_t2() {
        let timers = RegisterClientTransactionTimers {
            t1: Duration::from_millis(5),
            t2: Duration::from_millis(20),
            timer_f: Duration::from_millis(100),
        };
        let second = next_register_retransmit_interval(timers.t1, timers);
        let third = next_register_retransmit_interval(second, timers);
        let capped = next_register_retransmit_interval(third, timers);

        assert_eq!(second, Duration::from_millis(10));
        assert_eq!(third, timers.t2);
        assert_eq!(capped, timers.t2);

        let transaction = RegisterTransactionKey {
            account_id: "account-1".to_string(),
            call_id: "register-call".to_string(),
            via_branch: "register-branch".to_string(),
            cseq: 1,
        };
        let mut context = provisional_context(&transaction.call_id, &transaction.via_branch);
        context.last_provisional_cseq = Some(transaction.cseq);
        let registrations = HashMap::from([(transaction.account_id.clone(), context)]);
        assert!(register_transaction_received_provisional(
            &registrations,
            &transaction
        ));
    }

    #[test]
    fn register_send_timeout_never_exceeds_remaining_timer_f() {
        assert_eq!(
            bounded_register_send_timeout(Duration::from_secs(4), Duration::from_millis(75)),
            Duration::from_millis(75)
        );
        assert_eq!(
            bounded_register_send_timeout(Duration::from_secs(4), Duration::from_secs(10)),
            Duration::from_secs(4)
        );
        assert_eq!(
            bounded_register_send_timeout(Duration::from_secs(8), Duration::from_secs(10)),
            Duration::from_secs(5)
        );
        assert_eq!(
            bounded_register_send_timeout(Duration::from_secs(4), Duration::ZERO),
            Duration::ZERO
        );
    }

    #[test]
    fn provisional_register_response_is_correlated_without_completing_transaction() {
        let engine = SipEngine::new(None);
        let context = provisional_context("register-call", "register-branch");
        engine
            .registered_accounts
            .write()
            .insert("account-1".to_string(), context);
        let response = "SIP/2.0 100 Trying\r\n\
Via: SIP/2.0/UDP 127.0.0.1:5060;branch=register-branch\r\n\
Call-ID: register-call\r\n\
CSeq: 1 REGISTER\r\nContent-Length: 0\r\n\r\n";

        let source = "127.0.0.1:5090".parse().unwrap();
        for invalid in [
            response.replace("SIP/2.0/UDP", "SIP/2.0/TCP"),
            response.replace(
                "Call-ID:",
                "Via: SIP/2.0/UDP 127.0.0.1;branch=other\r\nCall-ID:",
            ),
        ] {
            engine.handle_register_response(&invalid, 100, source);
            assert!(engine.registered_accounts.read()["account-1"]
                .last_provisional_cseq
                .is_none());
        }
        engine.handle_register_response(response, 100, source);

        let registrations = engine.registered_accounts.read();
        let context = registrations.get("account-1").unwrap();
        assert_eq!(context.last_provisional_cseq, Some(1));
        assert_eq!(context.last_completed_cseq, None);
        assert!(register_transaction_is_pending(
            &registrations,
            &RegisterTransactionKey {
                account_id: "account-1".to_string(),
                call_id: "register-call".to_string(),
                via_branch: "register-branch".to_string(),
                cseq: 1,
            }
        ));
        drop(registrations);
        engine.stop();
    }

    #[test]
    fn duplicate_provisional_response_does_not_postpone_timer_e_at_t2() {
        tauri::async_runtime::block_on(async {
            let sender = Arc::new(
                tokio::net::UdpSocket::bind("127.0.0.1:0")
                    .await
                    .unwrap()
                    .into(),
            );
            let receiver = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let transaction = RegisterTransactionKey {
                account_id: "account-1".to_string(),
                call_id: "register-call".to_string(),
                via_branch: "register-branch".to_string(),
                cseq: 1,
            };
            let registrations = Arc::new(parking_lot::RwLock::new(HashMap::from([(
                transaction.account_id.clone(),
                provisional_context(&transaction.call_id, &transaction.via_branch),
            )])));
            let (event_tx, _event_rx) = tokio::sync::mpsc::channel(4);
            let task = tokio::spawn(run_register_client_transaction(
                sender,
                Arc::clone(&registrations),
                event_tx,
                transaction.clone(),
                "synthetic REGISTER".to_string(),
                receiver.local_addr().unwrap(),
                RegisterClientTransactionTimers {
                    t1: Duration::from_millis(100),
                    t2: Duration::from_millis(120),
                    timer_f: Duration::from_millis(500),
                },
            ));
            tokio::task::yield_now().await;

            {
                let mut contexts = registrations.write();
                let context = contexts.get_mut(&transaction.account_id).unwrap();
                assert!(mark_register_transaction_proceeding(
                    context,
                    transaction.cseq
                ));
            }

            tokio::time::sleep(Duration::from_millis(70)).await;
            {
                let mut contexts = registrations.write();
                let context = contexts.get_mut(&transaction.account_id).unwrap();
                assert!(!mark_register_transaction_proceeding(
                    context,
                    transaction.cseq
                ));
                assert_eq!(context.last_provisional_cseq, Some(transaction.cseq));
            }

            let mut buffer = [0u8; 64];
            let (received, _) =
                tokio::time::timeout(Duration::from_millis(80), receiver.recv_from(&mut buffer))
                    .await
                    .expect("duplicate provisional response must not postpone Timer E")
                    .unwrap();
            assert_eq!(&buffer[..received], b"synthetic REGISTER");

            let notify = {
                let mut contexts = registrations.write();
                let context = contexts.get_mut(&transaction.account_id).unwrap();
                context.last_completed_cseq = Some(transaction.cseq);
                Arc::clone(&context.transaction_notify)
            };
            notify.notify_one();
            tokio::time::timeout(Duration::from_millis(100), task)
                .await
                .expect("final response must cancel Timer E")
                .unwrap();
        });
    }

    #[test]
    fn refresh_timer_replacement_and_stop_cancel_without_retaining_engine() {
        let engine = SipEngine::new(None);
        let weak_engine = Arc::downgrade(&engine);
        let mut context = provisional_context("register-call", "register-branch");
        context.registered = true;
        context.registration_started_at = None;
        context.re_register_generation = 1;
        let first_cancellation = Arc::clone(&context.refresh_timer_notify);
        engine
            .registered_accounts
            .write()
            .insert("account-1".to_string(), context);

        tauri::async_runtime::block_on(async {
            let first_timer = tokio::spawn(run_re_registration_timer(
                weak_engine.clone(),
                "account-1".to_string(),
                1,
                Duration::from_secs(60 * 60),
                first_cancellation,
            ));
            tokio::task::yield_now().await;
            assert_eq!(Arc::strong_count(&engine), 1);

            let second_cancellation = {
                let mut registrations = engine.registered_accounts.write();
                let context = registrations.get_mut("account-1").unwrap();
                context.re_register_generation = 2;
                replace_refresh_timer(context)
            };
            tokio::time::timeout(Duration::from_millis(100), first_timer)
                .await
                .expect("replacement must cancel the previous refresh timer")
                .unwrap();

            let second_timer = tokio::spawn(run_re_registration_timer(
                weak_engine.clone(),
                "account-1".to_string(),
                2,
                Duration::from_secs(60 * 60),
                second_cancellation,
            ));
            tokio::task::yield_now().await;
            assert_eq!(Arc::strong_count(&engine), 1);

            engine.stop();
            tokio::time::timeout(Duration::from_millis(100), second_timer)
                .await
                .expect("engine stop must cancel the current refresh timer")
                .unwrap();
        });

        drop(engine);
        assert!(weak_engine.upgrade().is_none());
    }

    #[test]
    fn unregister_cancels_refresh_timer_promptly() {
        let engine = SipEngine::new(None);
        let weak_engine = Arc::downgrade(&engine);
        let mut context = provisional_context("register-call", "register-branch");
        context.registered = true;
        context.registration_started_at = None;
        context.re_register_generation = 1;
        let cancellation = Arc::clone(&context.refresh_timer_notify);
        engine
            .registered_accounts
            .write()
            .insert("account-1".to_string(), context);

        tauri::async_runtime::block_on(async {
            let timer = tokio::spawn(run_re_registration_timer(
                weak_engine,
                "account-1".to_string(),
                1,
                Duration::from_secs(60 * 60),
                cancellation,
            ));
            tokio::task::yield_now().await;

            engine.unregister_account("account-1");
            tokio::time::timeout(Duration::from_millis(100), timer)
                .await
                .expect("unregister must cancel the refresh timer")
                .unwrap();
            assert!(engine
                .registered_accounts
                .read()
                .get("account-1")
                .is_some_and(|context| context.pending_unregister));
            engine.stop();
        });
    }

    #[test]
    fn min_expires_retry_preserves_config_snapshot_and_authorizes_after_success() {
        let engine = SipEngine::new(None);
        tauri::async_runtime::block_on(async {
            let registrar = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let registrar_addr = registrar.local_addr().unwrap();
            let mut account = synthetic_account();
            account.register_refresh = 60;
            let mut context = provisional_context("register-call", "register-branch");
            context.account = account.clone();
            context.server_addr = Some(registrar_addr);
            context.requested_register_expiry_secs = account.register_refresh;
            engine
                .registered_accounts
                .write()
                .insert(account.id.clone(), context);

            let too_brief = "SIP/2.0 423 Interval Too Brief\r\n\
Via: SIP/2.0/UDP 127.0.0.1:5060;branch=register-branch\r\n\
Call-ID: register-call\r\n\
CSeq: 1 REGISTER\r\n\
Min-Expires: 120\r\nContent-Length: 0\r\n\r\n";
            engine.handle_register_response(too_brief, 423, registrar_addr);

            let mut buffer = [0u8; 4096];
            let (received, _) =
                tokio::time::timeout(Duration::from_millis(250), registrar.recv_from(&mut buffer))
                    .await
                    .expect("423 must produce an adjusted REGISTER retry")
                    .unwrap();
            let retry = std::str::from_utf8(&buffer[..received]).unwrap();
            assert!(retry.contains("Expires: 120\r\n"));
            let retry_branch = extract_header(retry, "Via")
                .and_then(|via| extract_param(via, "branch"))
                .unwrap()
                .to_string();
            let retry_cseq = response_cseq(retry, "REGISTER").unwrap();

            {
                let contexts = engine.registered_accounts.read();
                let context = contexts.get(&account.id).unwrap();
                assert_eq!(context.account.register_refresh, 60);
                assert_eq!(context.requested_register_expiry_secs, 120);
            }

            let success = format!(
                "SIP/2.0 200 OK\r\n\
Via: SIP/2.0/UDP 127.0.0.1:5060;branch={retry_branch}\r\n\
Call-ID: register-call\r\n\
CSeq: {retry_cseq} REGISTER\r\n\
Expires: 120\r\nContent-Length: 0\r\n\r\n"
            );
            engine.handle_register_response(&success, 200, registrar_addr);

            assert!(engine
                .ensure_account_registered_with_current_configuration(&account)
                .is_ok());
            assert_eq!(
                engine
                    .registered_accounts
                    .read()
                    .get(&account.id)
                    .unwrap()
                    .account
                    .register_refresh,
                60
            );
        });
        engine.stop();
    }

    #[test]
    fn dropped_register_is_retransmitted_and_final_response_cancels_timer_e() {
        tauri::async_runtime::block_on(async {
            let sender = Arc::new(
                tokio::net::UdpSocket::bind("127.0.0.1:0")
                    .await
                    .unwrap()
                    .into(),
            );
            let receiver = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let destination = receiver.local_addr().unwrap();
            let transaction = RegisterTransactionKey {
                account_id: "account-1".to_string(),
                call_id: "register-call".to_string(),
                via_branch: "register-branch".to_string(),
                cseq: 1,
            };
            let registrations = Arc::new(parking_lot::RwLock::new(HashMap::from([(
                transaction.account_id.clone(),
                provisional_context(&transaction.call_id, &transaction.via_branch),
            )])));
            let (event_tx, _event_rx) = tokio::sync::mpsc::channel(4);
            let task = tokio::spawn(run_register_client_transaction(
                Arc::clone(&sender),
                Arc::clone(&registrations),
                event_tx,
                transaction.clone(),
                "synthetic REGISTER".to_string(),
                destination,
                RegisterClientTransactionTimers {
                    t1: Duration::from_millis(10),
                    t2: Duration::from_millis(20),
                    timer_f: Duration::from_millis(200),
                },
            ));

            let mut buffer = [0u8; 64];
            let (received, _) =
                tokio::time::timeout(Duration::from_millis(100), receiver.recv_from(&mut buffer))
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(&buffer[..received], b"synthetic REGISTER");

            let notify = {
                let mut contexts = registrations.write();
                let context = contexts.get_mut(&transaction.account_id).unwrap();
                context.last_completed_cseq = Some(transaction.cseq);
                Arc::clone(&context.transaction_notify)
            };
            notify.notify_one();
            tokio::time::timeout(Duration::from_millis(100), task)
                .await
                .expect("completed REGISTER response must cancel retransmission task")
                .unwrap();
            assert!(tokio::time::timeout(
                Duration::from_millis(40),
                receiver.recv_from(&mut buffer)
            )
            .await
            .is_err());
        });
    }

    #[test]
    fn register_timer_f_cleans_only_its_exact_transaction() {
        tauri::async_runtime::block_on(async {
            let sender = Arc::new(
                tokio::net::UdpSocket::bind("127.0.0.1:0")
                    .await
                    .unwrap()
                    .into(),
            );
            let receiver = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let transaction = RegisterTransactionKey {
                account_id: "account-1".to_string(),
                call_id: "register-call".to_string(),
                via_branch: "register-branch".to_string(),
                cseq: 1,
            };
            let registrations = Arc::new(parking_lot::RwLock::new(HashMap::from([(
                transaction.account_id.clone(),
                provisional_context(&transaction.call_id, &transaction.via_branch),
            )])));
            let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(4);

            run_register_client_transaction(
                sender,
                Arc::clone(&registrations),
                event_tx,
                transaction,
                "synthetic REGISTER".to_string(),
                receiver.local_addr().unwrap(),
                RegisterClientTransactionTimers {
                    t1: Duration::from_millis(5),
                    t2: Duration::from_millis(10),
                    timer_f: Duration::from_millis(30),
                },
            )
            .await;

            let uncertain = registrations.read().get("account-1").unwrap().clone();
            assert!(uncertain.binding_uncertain);
            assert!(!uncertain.registered);
            assert!(matches!(
                event_rx.recv().await,
                Some(crate::sip::SipEvent::RegistrationStatus {
                    status,
                    message,
                    ..
                }) if status == "error" && message == "Request Timeout"
            ));

            let unregister_transaction = RegisterTransactionKey {
                account_id: "account-1".to_string(),
                call_id: "unregister-call".to_string(),
                via_branch: "unregister-branch".to_string(),
                cseq: 3,
            };
            let mut unregister_context = provisional_context(
                &unregister_transaction.call_id,
                &unregister_transaction.via_branch,
            );
            unregister_context.cseq = unregister_transaction.cseq;
            unregister_context.pending_unregister = true;
            let (confirmation, waiting) = tokio::sync::watch::channel(false);
            unregister_context.unregister_confirmation = Some(confirmation);
            registrations.write().insert(
                unregister_transaction.account_id.clone(),
                unregister_context,
            );
            let unregister_sender = Arc::new(
                tokio::net::UdpSocket::bind("127.0.0.1:0")
                    .await
                    .unwrap()
                    .into(),
            );
            let (unregister_event_tx, mut unregister_event_rx) = tokio::sync::mpsc::channel(4);
            run_register_client_transaction(
                unregister_sender,
                Arc::clone(&registrations),
                unregister_event_tx,
                unregister_transaction,
                "synthetic unregister".to_string(),
                receiver.local_addr().unwrap(),
                RegisterClientTransactionTimers {
                    t1: Duration::from_millis(5),
                    t2: Duration::from_millis(10),
                    timer_f: Duration::from_millis(30),
                },
            )
            .await;
            assert!(matches!(
                unregister_event_rx.recv().await,
                Some(crate::sip::SipEvent::RegistrationStatus {
                    status,
                    message,
                    ..
                }) if status == "unregisterFailed" && !message.is_empty()
            ));
            assert!(SipEngine::wait_for_unregister(waiting).await.is_err());

            let mut replacement = provisional_context("register-call", "replacement-branch");
            replacement.cseq = 2;
            registrations
                .write()
                .insert("account-1".to_string(), replacement);
            let stale = RegisterTransactionKey {
                account_id: "account-1".to_string(),
                call_id: "register-call".to_string(),
                via_branch: "register-branch".to_string(),
                cseq: 1,
            };
            assert!(!register_transaction_is_pending(
                &registrations.read(),
                &stale
            ));
            assert_eq!(registrations.read().get("account-1").unwrap().cseq, 2);
        });
    }

    #[test]
    fn lost_stream_refresh_response_preserves_possible_extended_binding_after_eof() {
        for (transport, addr) in [
            (Transport::Tcp, "[fd43:5443::1]:5060"),
            (Transport::Tls, "[fd43:5458::1]:5061"),
        ] {
            let engine = SipEngine::without_transport_for_test();
            let mut ctx = provisional_context("refresh", "branch");
            ctx.registered = true;
            let peer = addr.parse().unwrap();
            ctx.server_addr = Some(peer);
            ctx.account.transport = transport;
            let now = Instant::now();
            ctx.tls_binding_until = Some(now + Duration::from_secs(30));
            let mut other = ctx.account.clone();
            other.id = "other".into();
            let transaction = RegisterTransactionKey {
                account_id: ctx.account.id.clone(),
                call_id: ctx.call_id_header.clone(),
                via_branch: ctx.via_branch.clone(),
                cseq: ctx.cseq,
            };
            engine
                .registered_accounts
                .write()
                .insert(ctx.account.id.clone(), ctx);
            super::fail_unconfirmed_transaction(
                &mut engine.registered_accounts.write(),
                &transaction,
            )
            .unwrap();
            engine.tls_connection_closed(peer);
            assert!(engine.tls_handover_blocked(&other, now + Duration::from_secs(120)));
            assert!(!engine.tls_handover_blocked(&other, now + Duration::from_secs(310)));
        }
    }

    #[test]
    fn tls_expiry_uses_the_current_flow_contact_only() {
        let msg = "SIP/2.0 200 OK\r\nContact: <sip:1001@127.0.0.1:55000;transport=tls>;expires=900, <sip:1001@127.0.0.1:55111;transport=TLS>;expires=120\r\nExpires: 300\r\n\r\n";
        assert_eq!(
            super::response_registration_expires_on(msg, "1001", 60, ("127.0.0.1", 55111, "tls")),
            120
        );
        assert_eq!(
            super::response_registration_expires_on(msg, "1001", 60, ("127.0.0.1", 55112, "tls")),
            300
        );
        assert!(super::removal_leaves_contact_listed_on(
            msg,
            "1001",
            "127.0.0.1",
            55111,
            Some("tls")
        ));
        assert!(!super::removal_leaves_contact_listed_on(
            msg,
            "1001",
            "127.0.0.1",
            55111,
            None
        ));
    }

    #[test]
    fn register_response_cseq_requires_exact_method_and_shape() {
        let response = "SIP/2.0 200 OK\r\nCSeq: 7 REGISTER\r\nContent-Length: 0\r\n\r\n";
        assert_eq!(response_cseq(response, "REGISTER"), Some(7));

        let lowercase = "SIP/2.0 200 OK\r\nCSeq: 8 register\r\n\r\n";
        assert_eq!(response_cseq(lowercase, "REGISTER"), Some(8));

        let wrong_method = "SIP/2.0 200 OK\r\nCSeq: 7 INVITE\r\n\r\n";
        assert_eq!(response_cseq(wrong_method, "REGISTER"), None);

        let trailing_data = "SIP/2.0 200 OK\r\nCSeq: 7 REGISTER extra\r\n\r\n";
        assert_eq!(response_cseq(trailing_data, "REGISTER"), None);
    }

    #[test]
    fn stream_expiry_prefers_explicit_transport_in_either_contact_order() {
        let implicit = "<sip:1001@127.0.0.1:5060>;expires=120";
        for transport in ["tcp", "tls"] {
            let explicit = format!("<sip:1001@127.0.0.1:5060;transport={transport}>;expires=900");
            let expiry = |contacts: &str, transport| {
                let response =
                    format!("SIP/2.0 200 OK\r\nContact: {contacts}\r\nExpires: 300\r\n\r\n");
                response_registration_expires_on(
                    &response,
                    "1001",
                    60,
                    ("127.0.0.1", 5060, transport),
                )
            };
            assert_eq!(expiry(implicit, transport), 120);
            for contacts in [
                format!("{implicit}, {explicit}"),
                format!("{explicit}, {implicit}"),
            ] {
                assert_eq!(expiry(&contacts, transport), 900);
                assert_eq!(expiry(&contacts, "udp"), 120);
            }
        }
    }

    #[test]
    fn matching_contact_expiry_overrides_global_registration_expiry() {
        let response_registration_expires = |msg: &str, user: &str, fallback| {
            response_registration_expires_on(msg, user, fallback, ("127.0.0.1", 5060, "udp"))
        };
        let mixed = "SIP/2.0 200 OK\r\nContact: <sip:1001@127.0.0.1:5060;transport=tcp>;expires=900, <sip:1001@127.0.0.1:5100>;expires=600, <sip:1001@127.0.0.1:5060>;expires=120\r\nExpires: 300\r\n\r\n";
        assert_eq!(response_registration_expires(mixed, "1001", 60), 120);
        assert_eq!(
            response_registration_expires_on(mixed, "1001", 60, ("127.0.0.1", 5060, "tcp")),
            900
        );
        let response = "SIP/2.0 200 OK\r\n\
Contact: <sip:other@pbx.example>;expires=600, <sip:1001@pbx.example>;expires=120\r\n\
Expires: 300\r\nContent-Length: 0\r\n\r\n";
        assert_eq!(response_registration_expires(response, "1001", 60), 120);
        assert_eq!(response_registration_expires(response, "missing", 60), 300);
        assert_eq!(
            response_registration_expires(
                &response.replace("expires=120", "expires=0"),
                "1001",
                60
            ),
            0
        );
    }

    #[test]
    fn removal_recognizes_the_advertised_contact_using_sip_uri_comparison() {
        for (contact, listed) in [
            ("<SIP:Agent@192.0.2.5:5062>;Expires = 10", true),
            ("<sip:%41gent@192.0.2.5:5062;x-pbx=1;lr>;expires=10", true),
            (
                r#""Line <Sales>" <sip:Agent@192.0.2.5:5062;x-pbx=1>;expires=10"#,
                true,
            ),
            (
                "<sip:Agent@192.0.2.5:5062>;expires=0, <sip:Agent@192.0.2.6:5062>;expires=10",
                false,
            ),
            (
                "<sip:other@192.0.2.6:5062>;expires=60,\r\n\t<sip:Agent@192.0.2.5:5062;x-pbx=1>;\r\n expires=300",
                true,
            ),
            ("<sip:agent@192.0.2.5:5062>;expires=10", false),
            ("<sip:%61gent@192.0.2.5:5062>;expires=10", false),
            ("<sip:Agent@192.0.2.5:5060>;expires=10", false),
            ("<sip:Agent@192.0.2.5>;expires=10", false),
            ("<sips:Agent@192.0.2.5:5062>;expires=10", false),
            ("<sip:Agent@192.0.2.5:5062?Subject=call>;expires=10", false),
        ] {
            let response = format!("SIP/2.0 200 OK\r\nm: {contact}\r\nExpires: 99\r\n\r\n");
            assert_eq!(
                super::removal_leaves_contact_listed(&response, "Agent", "192.0.2.5", 5062),
                listed,
                "{contact}"
            );
        }
        for parameter in [
            "Transport=udp",
            "%75ser=phone",
            "ttl=3",
            "method=REGISTER",
            "maddr=192.0.2.9",
        ] {
            let uri = format!("sip:Agent@192.0.2.5:5062;{parameter}");
            assert!(!super::matches_advertised_contact(
                &uri,
                "Agent",
                "192.0.2.5",
                5062
            ));
        }
        assert!(super::matches_advertised_contact(
            "sip:A%2d%21+1@HOST.invalid:5062",
            "A-!+1",
            "host.invalid",
            5062
        ));
        assert!(!super::matches_advertised_contact(
            "sip:A%2B1@192.0.2.5:5062",
            "A+1",
            "192.0.2.5",
            5062
        ));
    }

    #[test]
    fn removal_readback_cannot_confirm_ambiguous_or_retained_bindings() {
        let contact = "<sip:Agent@192.0.2.5:5062;transport=udp>";
        for value in [
            "*".to_owned(),
            String::new(),
            "malformed".to_owned(),
            "<sip:Agent@192.0.2.5:5062".to_owned(),
            "<sip:Agent@192.0.2.5:bad>;expires=300".to_owned(),
            "<sip:Agent@192.0.2.5:5062;transport=udp;transport=udp>;expires=300".to_owned(),
            "<sip:Agent@192.0.2.5:5062> <sip:Other@192.0.2.7:5062>;expires=300".to_owned(),
            contact.to_owned(),
            format!("{contact};expires=0;expires=20"),
            format!("{contact};expires=0, {contact};expires=20"),
            format!("{contact};expires=0;note=\"unfinished, {contact};expires=60"),
            format!("{contact};expires=0\r\nm : {contact};expires=20"),
        ] {
            let response = format!("SIP/2.0 200 OK\r\nContact: {value}\r\n\r\n");
            assert!(super::removal_leaves_contact_listed_on(
                &response,
                "Agent",
                "192.0.2.5",
                5062,
                Some("udp")
            ));
        }
    }

    #[test]
    fn registration_lifetimes_allow_header_whitespace_without_accepting_ambiguity() {
        let endpoint = ("192.0.2.5", 5062, "udp");
        let listed =
            |msg: &str| super::removal_leaves_contact_listed(msg, "Agent", endpoint.0, endpoint.1);
        for name in ["Contact ", "m\t"] {
            let response = format!("SIP/2.0 200 OK\r\n{name}: <sip:Agent@192.0.2.5:5062>");
            let positive = format!("{response};expires=120\r\nExpires: 0\r\n\r\n");
            assert!(listed(&positive));
            assert_eq!(
                response_registration_expires_on(&positive, "Agent", 60, endpoint),
                120
            );
            assert!(listed(&format!("{response}\r\n\r\n")));
            let zero = format!("{response}\r\nExpires \t: 0\r\n\r\n");
            assert!(!listed(&zero));
            assert_eq!(
                response_registration_expires_on(&zero, "Agent", 60, endpoint),
                0
            );
            assert!(listed(&format!(
                "{response}\r\nExpires: 0\r\nExpires : 120\r\n\r\n"
            )));
        }
    }

    #[test]
    fn removal_requires_an_unambiguous_zero_expiry_for_a_listed_binding() {
        for (parameters, global, listed) in [
            ("", "", true),
            ("", "Expires: 99\r\n", true),
            ("", "Expires: 0\r\n", false),
            ("", "Expires \t: 0\r\n", false),
            ("", "Expires: 0\r\nExpires : 60\r\n", true),
            ("", "Expires: malformed\r\n", true),
            (";expires=000", "Expires: 99\r\n", false),
            (";expires=12", "Expires: 0\r\n", true),
            (";expires=malformed", "Expires: 0\r\n", true),
            (";expires", "", true),
            (";expires=0;expires=10", "", true),
            (r#";note="one;expires=0;two""#, "", true),
        ] {
            let response = format!(
                "SIP/2.0 200 OK\r\nm: <sip:Agent@192.0.2.5:5062>{parameters}\r\n{global}\r\n"
            );
            assert_eq!(
                super::removal_leaves_contact_listed(&response, "Agent", "192.0.2.5", 5062),
                listed,
                "{parameters} {global}"
            );
        }
    }

    #[test]
    fn register_challenge_status_selects_the_matching_auth_header() {
        let response = "SIP/2.0 401 Unauthorized\r\n\
WWW-Authenticate: Digest realm=\"origin.invalid\", nonce=\"origin-nonce\"\r\n\
Proxy-Authenticate: Digest realm=\"proxy.invalid\", nonce=\"proxy-nonce\"\r\n\r\n";

        let (origin_challenge, origin_kind) = register_auth_challenge(response, 401).unwrap();
        assert!(origin_challenge.contains("origin.invalid"));
        assert_eq!(origin_kind, RegisterAuthHeader::Authorization);
        assert_eq!(
            register_auth_line(Some(("Digest synthetic-origin-response", origin_kind))),
            "Authorization: Digest synthetic-origin-response\r\n"
        );

        let (proxy_challenge, proxy_kind) = register_auth_challenge(response, 407).unwrap();
        assert!(proxy_challenge.contains("proxy.invalid"));
        assert_eq!(proxy_kind, RegisterAuthHeader::ProxyAuthorization);
        assert_eq!(
            register_auth_line(Some(("Digest synthetic-proxy-response", proxy_kind))),
            "Proxy-Authorization: Digest synthetic-proxy-response\r\n"
        );
    }

    #[test]
    fn initial_register_send_requires_a_complete_datagram() {
        assert!(ensure_complete_register_datagram_send(Ok(256), 256).is_ok());

        let short = ensure_complete_register_datagram_send(Ok(255), 256).unwrap_err();
        assert_eq!(short.kind(), ErrorKind::WriteZero);

        let transport = ensure_complete_register_datagram_send(
            Err(Error::new(
                ErrorKind::NetworkUnreachable,
                "synthetic failure",
            )),
            256,
        )
        .unwrap_err();
        assert_eq!(transport.kind(), ErrorKind::NetworkUnreachable);
    }

    #[test]
    fn timed_out_initial_register_send_is_bounded_and_cleanup_is_transaction_scoped() {
        let error = tauri::async_runtime::block_on(await_complete_register_datagram_send(
            pending::<std::io::Result<usize>>(),
            256,
            Duration::ZERO,
        ))
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(REGISTER_SEND_ERROR, "Could not send SIP REGISTER datagram");

        let mut registrations = HashMap::new();
        registrations.insert(
            "account-1".to_string(),
            provisional_context("call-current", "branch-current"),
        );
        assert_eq!(
            remove_provisional_registration(
                &mut registrations,
                "account-1",
                "call-current",
                1,
                "branch-current",
            ),
            Some(false)
        );
        assert!(registrations.is_empty());
    }

    #[test]
    fn initial_register_failure_cleans_only_its_provisional_transaction() {
        let mut registrations = HashMap::new();
        registrations.insert(
            "account-1".to_string(),
            provisional_context("call-current", "branch-current"),
        );

        assert_eq!(
            remove_provisional_registration(
                &mut registrations,
                "account-1",
                "call-stale",
                1,
                "branch-stale",
            ),
            None
        );
        assert!(registrations.contains_key("account-1"));

        assert_eq!(
            remove_provisional_registration(
                &mut registrations,
                "account-1",
                "call-current",
                1,
                "branch-current",
            ),
            Some(false)
        );
        assert!(!registrations.contains_key("account-1"));
    }

    #[test]
    fn concurrent_same_account_starts_reserve_only_one_registration_transaction() {
        let registrar = StdUdpSocket::bind("127.0.0.1:0").unwrap();
        let mut account = synthetic_account();
        account.port = registrar.local_addr().unwrap().port();
        let engine = SipEngine::new(None);

        tauri::async_runtime::block_on(async {
            let shutting_down = super::AtomicBool::new(false);
            let (first, second) = tokio::join!(
                engine.register_account(&account, &shutting_down),
                engine.register_account(&account, &shutting_down),
            );

            assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
            assert_eq!(engine.registered_accounts.read().len(), 1);
            engine.stop();
        });
    }

    #[test]
    fn concurrent_different_account_starts_preserve_single_active_account() {
        let registrar = StdUdpSocket::bind("127.0.0.1:0").unwrap();
        let registrar_port = registrar.local_addr().unwrap().port();
        let mut first_account = synthetic_account();
        first_account.port = registrar_port;
        let mut second_account = synthetic_account();
        second_account.id = "account-2".to_string();
        second_account.username = "1002".to_string();
        second_account.auth_id = "1002".to_string();
        second_account.port = registrar_port;
        let engine = SipEngine::new(None);

        tauri::async_runtime::block_on(async {
            let shutting_down = super::AtomicBool::new(false);
            let (first, second) = tokio::join!(
                engine.register_account(&first_account, &shutting_down),
                engine.register_account(&second_account, &shutting_down),
            );

            assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
            assert_eq!(engine.registered_accounts.read().len(), 1);
            engine.stop();
        });
    }
}
