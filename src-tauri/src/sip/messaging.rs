use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tracing::{debug, error, info, warn};

use crate::models::Account;

use super::engine::{
    PendingMessageTransaction, MAX_INBOUND_MESSAGE_TRANSACTIONS, MAX_PENDING_MESSAGES,
};
use super::inbound::InboundRequestDecision;
use super::logging::mask_phone;
use super::parsing::{
    extract_display_name, extract_header, extract_param, extract_single_header,
    extract_uri_from_header,
};
use super::state::try_send_sip_event;
use super::transaction::{build_stateless_response, generate_branch, generate_tag};
use super::types::{CachedMessageResponse, InboundMessageTransactionKey};
use super::validation::{
    normalize_dial_target, validate_account, validate_message_content, MAX_MESSAGE_BYTES,
};
use super::USER_AGENT;
use super::{SipEngine, SipEvent};

const OUTBOUND_MESSAGE_TIMEOUT: Duration = Duration::from_secs(32);
const INBOUND_MESSAGE_CACHE_TTL: Duration = Duration::from_secs(64);

#[derive(Debug)]
struct ParsedIncomingMessage<'a> {
    from: &'a str,
    content: &'a str,
    transaction_key: InboundMessageTransactionKey,
}

struct ParsedMessageResponse<'a> {
    call_id: &'a str,
    via_branch: String,
    cseq: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IncomingMessageError {
    BadRequest,
    TooManyHops,
    PayloadTooLarge,
    UnsupportedMediaType,
}

fn is_final_message_response(status: u16) -> bool {
    status >= 200
}

fn parse_message_response(msg: &str, src: SocketAddr) -> Option<ParsedMessageResponse<'_>> {
    let call_id = extract_single_header(msg, "Call-ID")?;
    if call_id.is_empty() {
        return None;
    }
    let via_branch = super::transaction::response_branch(msg, src)?;
    let mut cseq_parts = extract_single_header(msg, "CSeq")?.split_whitespace();
    let cseq = cseq_parts.next()?.parse::<u32>().ok()?;
    if !cseq_parts
        .next()
        .is_some_and(|method| method.eq_ignore_ascii_case("MESSAGE"))
        || cseq_parts.next().is_some()
    {
        return None;
    }
    Some(ParsedMessageResponse {
        call_id,
        via_branch,
        cseq,
    })
}

fn message_response_matches(
    transaction: &PendingMessageTransaction,
    response: &ParsedMessageResponse<'_>,
    source: SocketAddr,
) -> bool {
    transaction.peer_ip == source.ip()
        && transaction.cseq == response.cseq
        && transaction.via_branch == response.via_branch
}

fn inbound_message_id(key: &InboundMessageTransactionKey) -> String {
    let mut first = DefaultHasher::new();
    0u8.hash(&mut first);
    key.hash(&mut first);
    let mut second = DefaultHasher::new();
    1u8.hash(&mut second);
    key.hash(&mut second);
    format!("sip-in-{:016x}{:016x}", first.finish(), second.finish())
}

impl IncomingMessageError {
    fn response(self) -> (u16, &'static str) {
        match self {
            Self::BadRequest => (400, "Bad Request"),
            Self::TooManyHops => (483, "Too Many Hops"),
            Self::PayloadTooLarge => (413, "Content Too Large"),
            Self::UnsupportedMediaType => (415, "Unsupported Media Type"),
        }
    }
}

fn parse_incoming_message<'a>(
    account_id: &str,
    msg: &'a str,
    source: SocketAddr,
) -> Result<ParsedIncomingMessage<'a>, IncomingMessageError> {
    let mut request_line = msg
        .lines()
        .next()
        .ok_or(IncomingMessageError::BadRequest)?
        .split_whitespace();
    if request_line.next() != Some("MESSAGE")
        || !request_line.next().is_some_and(|uri| {
            uri.get(..4)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("sip:"))
        })
        || request_line.next() != Some("SIP/2.0")
        || request_line.next().is_some()
    {
        return Err(IncomingMessageError::BadRequest);
    }

    let via = extract_header(msg, "Via").ok_or(IncomingMessageError::BadRequest)?;
    if via.split_whitespace().next().map_or(true, |transport| {
        !transport.eq_ignore_ascii_case(super::wire::via_protocol(source))
    }) {
        return Err(IncomingMessageError::BadRequest);
    }
    let via_branch = extract_param(via, "branch").ok_or(IncomingMessageError::BadRequest)?;
    if !via_branch.starts_with("z9hG4bK") || via_branch.len() > 128 {
        return Err(IncomingMessageError::BadRequest);
    }
    let from = extract_single_header(msg, "From").ok_or(IncomingMessageError::BadRequest)?;
    let from_tag = extract_param(from, "tag").ok_or(IncomingMessageError::BadRequest)?;
    if from_tag.is_empty() || from_tag.len() > 128 {
        return Err(IncomingMessageError::BadRequest);
    }
    let from_uri = extract_uri_from_header(from).ok_or(IncomingMessageError::BadRequest)?;
    if !from_uri
        .get(..4)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("sip:"))
        || !from_uri.contains('@')
    {
        return Err(IncomingMessageError::BadRequest);
    }
    let to = extract_single_header(msg, "To").ok_or(IncomingMessageError::BadRequest)?;
    if from.len() > 1024 || to.len() > 1024 {
        return Err(IncomingMessageError::BadRequest);
    }
    let call_id = extract_single_header(msg, "Call-ID").ok_or(IncomingMessageError::BadRequest)?;
    if call_id.is_empty() || call_id.len() > 256 || call_id.chars().any(char::is_whitespace) {
        return Err(IncomingMessageError::BadRequest);
    }
    let max_forwards = extract_single_header(msg, "Max-Forwards")
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or(IncomingMessageError::BadRequest)?;
    if max_forwards == 0 {
        return Err(IncomingMessageError::TooManyHops);
    }

    let mut cseq_parts = extract_single_header(msg, "CSeq")
        .ok_or(IncomingMessageError::BadRequest)?
        .split_whitespace();
    let cseq = cseq_parts
        .next()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
        .ok_or(IncomingMessageError::BadRequest)?;
    if !cseq_parts
        .next()
        .is_some_and(|method| method.eq_ignore_ascii_case("MESSAGE"))
        || cseq_parts.next().is_some()
    {
        return Err(IncomingMessageError::BadRequest);
    }

    let content_type = extract_single_header(msg, "Content-Type")
        .ok_or(IncomingMessageError::UnsupportedMediaType)?;
    let mut media_type_parts = content_type.split(';');
    if !media_type_parts
        .next()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/plain"))
    {
        return Err(IncomingMessageError::UnsupportedMediaType);
    }
    for parameter in media_type_parts {
        if let Some((name, value)) = parameter.split_once('=') {
            if name.trim().eq_ignore_ascii_case("charset")
                && !value.trim().trim_matches('"').eq_ignore_ascii_case("utf-8")
            {
                return Err(IncomingMessageError::UnsupportedMediaType);
            }
        }
    }

    let declared_length = extract_single_header(msg, "Content-Length")
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or(IncomingMessageError::BadRequest)?;
    if declared_length > MAX_MESSAGE_BYTES {
        return Err(IncomingMessageError::PayloadTooLarge);
    }
    let body_start = msg
        .find("\r\n\r\n")
        .map(|position| position + 4)
        .ok_or(IncomingMessageError::BadRequest)?;
    let content = &msg[body_start..];
    if content.len() != declared_length {
        return Err(IncomingMessageError::BadRequest);
    }
    validate_message_content(content).map_err(|error| {
        if error.contains("too long") {
            IncomingMessageError::PayloadTooLarge
        } else {
            IncomingMessageError::BadRequest
        }
    })?;

    Ok(ParsedIncomingMessage {
        from,
        content,
        transaction_key: InboundMessageTransactionKey {
            account_id: account_id.to_owned(),
            source_ip: source.ip(),
            via_branch,
            call_id: call_id.to_string(),
            cseq,
            from_tag,
        },
    })
}

// A reply uses the account domain. Never substitute it for a different
// sender domain or normalize one SIP user into another.
fn local_message_sender(from: &str, domain: &str) -> Option<String> {
    let uri = extract_uri_from_header(from)?;
    if !uri.get(..4)?.eq_ignore_ascii_case("sip:") {
        return None;
    }
    let (user, host) = uri[4..].split_once('@')?;
    let host = host.split(';').next()?;
    let hostname = match host.split_once(':') {
        Some((hostname, port)) if port.parse::<u16>().ok()? != 0 => hostname,
        Some(_) => return None,
        None => host,
    };
    let number = normalize_dial_target(user).ok()?;
    (number == user && hostname.eq_ignore_ascii_case(domain)).then_some(number)
}

impl SipEngine {
    pub(crate) fn message_binding_active(&self, account_id: &str, registration_id: &str) -> bool {
        self.registered_accounts
            .read()
            .get(account_id)
            .is_some_and(|ctx| {
                ctx.registered && !ctx.pending_unregister && ctx.call_id_header == registration_id
            })
    }

    pub(crate) async fn send_message_with_id(
        &self,
        number: &str,
        content: &str,
        account: &Account,
        message_id: String,
    ) -> Result<String, String> {
        validate_account(account)?;
        let number = normalize_dial_target(number)?;
        validate_message_content(content)?;
        if self
            .get_current_settings()
            .is_some_and(|s| s.disable_messaging)
        {
            return Err("SIP messaging is disabled".to_string());
        }
        let (registration_id, resolved) =
            self.ensure_account_registered_with_current_configuration(account)?;
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };

        let domain = if account.domain.is_empty() {
            &account.server
        } else {
            &account.domain
        };
        let ip = self.contact_ip();
        let port = self.local_port();
        let branch = generate_branch();
        let call_id_header = format!("{}@{}", uuid::Uuid::new_v4(), self.local_ip);
        let local_tag = generate_tag();
        let remote_uri = format!("sip:{number}@{domain}");

        let content_bytes = content.as_bytes();
        let msg = format!(
            "MESSAGE {remote_uri} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
             Max-Forwards: 70\r\n\
             From: \"{display}\" <sip:{user}@{domain}>;tag={local_tag}\r\n\
             To: <{remote_uri}>\r\n\
             Call-ID: {call_id_header}\r\n\
             CSeq: 1 MESSAGE\r\n\
             Contact: <sip:{user}@{ip}:{port}>\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             User-Agent: {USER_AGENT}\r\n\
             Content-Length: {content_len}\r\n\r\n{content}",
            display = account.display_name,
            user = account.username,
            content_len = content_bytes.len(),
            rport = self.via_rport_param(),
        );

        let resolved = self
            .initial_request_destination(account, &registration_id, resolved, msg.len())
            .await?;
        // Keep the current binding stable through dispatch.
        let registrations = self.registered_accounts.read();
        if !registrations
            .get(&account.id)
            .is_some_and(|context| context.authorizes_dialog(&registration_id, resolved))
        {
            return Err(super::registration::CURRENT_ACCOUNT_NOT_REGISTERED_ERROR.to_string());
        }
        {
            let mut pending = self.pending_messages.write();
            if pending.values().any(|tx| tx.message_id == message_id) {
                return Err("Message is already awaiting delivery".to_string());
            }
            if pending.len() >= MAX_PENDING_MESSAGES {
                return Err("Too many messages are awaiting delivery".to_string());
            }
            pending.insert(
                call_id_header.clone(),
                PendingMessageTransaction {
                    message_id: message_id.clone(),
                    peer_ip: resolved.ip(),
                    via_branch: branch,
                    cseq: 1,
                    deadline: Instant::now() + OUTBOUND_MESSAGE_TIMEOUT,
                },
            );
        }

        info!("[SIP] Sending MESSAGE to {}", mask_phone(&number));
        let result = super::call_control::ensure_complete_datagram_send(
            socket.try_send_to(msg.as_bytes(), resolved),
            msg.len(),
        );
        drop(registrations);
        if let Err(e) = result {
            self.pending_messages.write().remove(&call_id_header);
            error!("[SIP] Failed to send MESSAGE: {e}");
            return Err(format!("Send MESSAGE failed: {e}"));
        }

        Ok(message_id)
    }

    pub(super) fn expire_message_transactions(&self) {
        let now = Instant::now();
        let expired = {
            let mut pending = self.pending_messages.write();
            let expired_call_ids = pending
                .iter()
                .filter_map(|(call_id, transaction)| {
                    (transaction.deadline <= now).then(|| call_id.clone())
                })
                .collect::<Vec<_>>();
            expired_call_ids
                .into_iter()
                .filter_map(|call_id| pending.remove(&call_id))
                .collect::<Vec<_>>()
        };

        for transaction in expired {
            try_send_sip_event(
                &self.event_tx,
                SipEvent::MessageFailed {
                    message_id: transaction.message_id,
                    reason: "SIP MESSAGE request timed out".to_string(),
                },
            );
        }
    }

    pub(super) fn handle_incoming_message(&self, msg: &str, src: SocketAddr) {
        let Some(socket) = &self.socket else { return };

        let account = match self.classify_inbound_request(msg, src) {
            InboundRequestDecision::Accepted(account) => account,
            InboundRequestDecision::TrustedPeerUnknownTarget => {
                if let Some(response) = build_stateless_response(msg, 404, "Not Found") {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
                return;
            }
            InboundRequestDecision::Malformed => {
                if let Some(response) = build_stateless_response(msg, 400, "Bad Request") {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
                return;
            }
            InboundRequestDecision::UntrustedPeer => return,
        };

        if self
            .get_current_settings()
            .map(|settings| settings.disable_messaging)
            .unwrap_or(false)
        {
            if let Some(response) = build_stateless_response(msg, 403, "Forbidden") {
                let _ = socket.try_send_to(response.as_bytes(), src);
            }
            debug!("[SIP] Rejected MESSAGE because messaging is disabled");
            return;
        }

        let parsed = match parse_incoming_message(&account.account_id, msg, src) {
            Ok(parsed) => parsed,
            Err(error) => {
                let (status, reason) = error.response();
                if let Some(response) = build_stateless_response(msg, status, reason) {
                    let _ = socket.try_send_to(response.as_bytes(), src);
                }
                return;
            }
        };

        let Some(remote_number) = local_message_sender(parsed.from, &account.local_domain) else {
            if let Some(response) = build_stateless_response(msg, 403, "Forbidden") {
                let _ = socket.try_send_to(response.as_bytes(), src);
            }
            return;
        };
        {
            let mut cache = self.inbound_message_responses.write();
            cache.retain(|_, cached| cached.cached_at.elapsed() <= INBOUND_MESSAGE_CACHE_TTL);
            if let Some(cached) = cache.get(&parsed.transaction_key) {
                let _ = socket.try_send_to(cached.response.as_bytes(), src);
                return;
            }
            let mut inflight = self.inbound_messages_inflight.write();
            if inflight.contains(&parsed.transaction_key) {
                return;
            }
            if cache.len() + inflight.len() >= MAX_INBOUND_MESSAGE_TRANSACTIONS {
                drop(cache);
                drop(inflight);
                if let Some(unavailable) = build_stateless_response(msg, 503, "Service Unavailable")
                {
                    let _ = socket.try_send_to(unavailable.as_bytes(), src);
                }
                return;
            }
            if !self.claim_inbound_message_budget(
                &account.account_id,
                super::wire::physical_peer(src).ip(),
                parsed.content.len(),
            ) {
                drop(cache);
                drop(inflight);
                if let Some(unavailable) = build_stateless_response(msg, 503, "Service Unavailable")
                {
                    let _ = socket.try_send_to(unavailable.as_bytes(), src);
                }
                warn!("[SIP] Rejected MESSAGE because the inbound quota was reached");
                return;
            }
            inflight.insert(parsed.transaction_key.clone());
        }

        let remote_name = extract_display_name(parsed.from);
        let Some(response) = build_stateless_response(msg, 200, "OK") else {
            self.inbound_messages_inflight
                .write()
                .remove(&parsed.transaction_key);
            return;
        };
        let unavailable_response = build_stateless_response(msg, 503, "Service Unavailable");
        let transaction_key = parsed.transaction_key.clone();
        let message_id = inbound_message_id(&transaction_key);
        let (persistence_ack, persistence_result) = tokio::sync::oneshot::channel();
        if !try_send_sip_event(
            &self.event_tx,
            SipEvent::IncomingMessage {
                message_id,
                registration_id: account.registration_id,
                remote_number: remote_number.clone(),
                remote_name,
                content: parsed.content.to_string(),
                account_id: account.account_id,
                persistence_ack,
            },
        ) {
            self.inbound_messages_inflight
                .write()
                .remove(&transaction_key);
            if let Some(unavailable) = unavailable_response {
                let _ = socket.try_send_to(unavailable.as_bytes(), src);
            }
            return;
        }
        let socket = Arc::clone(socket);
        let cache = Arc::clone(&self.inbound_message_responses);
        let inflight = Arc::clone(&self.inbound_messages_inflight);
        let masked_remote = mask_phone(&remote_number);
        let character_count = parsed.content.chars().count();
        tauri::async_runtime::spawn(async move {
            let persisted = tokio::time::timeout(Duration::from_secs(5), persistence_result)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(false);
            if persisted {
                let mut cached_responses = cache.write();
                let mut inflight_messages = inflight.write();
                inflight_messages.remove(&transaction_key);
                cached_responses.insert(
                    transaction_key,
                    CachedMessageResponse {
                        response: response.clone(),
                        cached_at: Instant::now(),
                    },
                );
                drop(inflight_messages);
                drop(cached_responses);
                let _ = socket.try_send_to(response.as_bytes(), src);
                info!(
                    "[SIP] Persisted MESSAGE from {} ({} chars)",
                    masked_remote, character_count
                );
            } else if let Some(unavailable) = unavailable_response {
                inflight.write().remove(&transaction_key);
                let _ = socket.try_send_to(unavailable.as_bytes(), src);
            } else {
                inflight.write().remove(&transaction_key);
            }
        });
    }

    pub(super) fn handle_message_response(&self, msg: &str, status: u16, src: SocketAddr) {
        let Some(response) = parse_message_response(msg, src) else {
            debug!("[SIP] Dropped malformed MESSAGE response");
            return;
        };

        {
            let pending = self.pending_messages.read();
            let Some(transaction) = pending.get(response.call_id) else {
                debug!("[SIP] MESSAGE response {status} for unknown Call-ID");
                return;
            };
            if !message_response_matches(transaction, &response, src) {
                debug!("[SIP] Dropped unmatched MESSAGE response");
                return;
            }
        }
        if !is_final_message_response(status) {
            debug!("[SIP] MESSAGE provisional response {status}");
            return;
        }

        let transaction = self.pending_messages.write().remove(response.call_id);
        let Some(transaction) = transaction else {
            debug!("[SIP] MESSAGE response {status} for unknown Call-ID");
            return;
        };

        if (200..300).contains(&status) {
            info!("[SIP] MESSAGE delivered ({status})");
            try_send_sip_event(
                &self.event_tx,
                SipEvent::MessageDelivered {
                    message_id: transaction.message_id,
                },
            );
        } else if status >= 300 {
            let reason = format!("SIP MESSAGE failed with status {status}");
            warn!("[SIP] MESSAGE delivery failed ({status})");
            try_send_sip_event(
                &self.event_tx,
                SipEvent::MessageFailed {
                    message_id: transaction.message_id,
                    reason,
                },
            );
        }
    }

    pub(super) fn reject_incoming_notify(&self, msg: &str, src: SocketAddr) {
        let Some(socket) = &self.socket else { return };

        let response = match self.classify_inbound_request(msg, src) {
            InboundRequestDecision::Accepted(_) => build_stateless_response(msg, 489, "Bad Event"),
            InboundRequestDecision::TrustedPeerUnknownTarget => {
                build_stateless_response(msg, 404, "Not Found")
            }
            InboundRequestDecision::Malformed => build_stateless_response(msg, 400, "Bad Request"),
            InboundRequestDecision::UntrustedPeer => None,
        };
        if let Some(response) = response {
            let _ = socket.try_send_to(response.as_bytes(), src);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_sender_must_round_trip_to_the_same_local_recipient() {
        let parse = |from| local_message_sender(from, "pbx.example");
        assert_eq!(
            parse("<SIP:1002@PBX.example:5060>;tag=a").as_deref(),
            Some("1002")
        );
        assert!(parse("<sip:10-02@pbx.example>;tag=a").is_none());
        assert!(parse("<sip:1002@other.example>;tag=a").is_none());
        assert!(parse("<sip:1002@pbx.example:invalid>;tag=a").is_none());
    }

    #[tokio::test]
    async fn outbound_message_requires_the_current_binding_and_keeps_the_database_id() {
        let (engine, peer) =
            crate::sip::dialog::tests::offline_dialog(crate::models::CallState::Connected).await;
        let account = engine.registered_accounts.read()["account-1"]
            .account
            .clone();
        assert!(engine.message_binding_active(&account.id, "registration-call-id"));
        assert!(!engine.message_binding_active(&account.id, "previous-registration"));
        let send = async |a: &Account| {
            engine
                .send_message_with_id("1002", "synthetic", a, "original-id".into())
                .await
        };
        let mut edited = account.clone();
        edited.server = "other.invalid".into();
        assert!(send(&edited).await.is_err());
        assert!(peer.try_recv_from(&mut [0; 2048]).is_err());
        assert_eq!(send(&account).await.unwrap(), "original-id");
        let mut bytes = [0; 2048];
        let (len, _) = tokio::time::timeout(Duration::from_secs(2), peer.recv_from(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert!(bytes[..len].starts_with(b"MESSAGE "));
        assert!(send(&account).await.is_err());
        assert!(peer.try_recv_from(&mut bytes).is_err());
        assert_eq!(
            engine
                .pending_messages
                .read()
                .values()
                .next()
                .unwrap()
                .message_id,
            "original-id"
        );
    }

    fn message(content_type: &str, content: &str, declared_length: usize) -> String {
        format!(
            "MESSAGE sip:1001@pbx.example SIP/2.0\r\n\
             Via: SIP/2.0/UDP 192.0.2.10:5060;branch=z9hG4bK-message\r\n\
             Max-Forwards: 70\r\n\
             From: <sip:1002@pbx.example>;tag=remote-tag\r\n\
             To: <sip:1001@pbx.example>\r\n\
             Call-ID: message-call-id\r\n\
             CSeq: 7 MESSAGE\r\n\
             Content-Type: {content_type}\r\n\
             Content-Length: {declared_length}\r\n\r\n{content}"
        )
    }

    #[test]
    fn incoming_plain_text_message_preserves_exact_utf8_body() {
        let content = "  hello \u{10ff}  ";
        let packet = message("text/plain; charset=utf-8", content, content.len());
        let parsed =
            parse_incoming_message("test", &packet, "192.0.2.10:5060".parse().unwrap()).unwrap();
        let retransmission =
            parse_incoming_message("test", &packet, "192.0.2.10:5090".parse().unwrap()).unwrap();

        assert_eq!(parsed.content, content);
        assert_eq!(parsed.transaction_key.cseq, 7);
        assert_eq!(parsed.transaction_key.via_branch, "z9hG4bK-message");
        assert_eq!(parsed.transaction_key, retransmission.transaction_key);
        let other =
            parse_incoming_message("other", &packet, "192.0.2.10:5060".parse().unwrap()).unwrap();
        assert_ne!(parsed.transaction_key, other.transaction_key);
        assert_ne!(
            inbound_message_id(&parsed.transaction_key),
            inbound_message_id(&other.transaction_key)
        );
    }

    #[test]
    fn incoming_message_requires_exact_length_and_supported_media_type() {
        let bad_length = message("text/plain", "hello", 4);
        assert_eq!(
            parse_incoming_message("test", &bad_length, "192.0.2.10:5060".parse().unwrap())
                .unwrap_err(),
            IncomingMessageError::BadRequest
        );

        let unsupported = message("application/json", "{}", 2);
        assert_eq!(
            parse_incoming_message("test", &unsupported, "192.0.2.10:5060".parse().unwrap())
                .unwrap_err(),
            IncomingMessageError::UnsupportedMediaType
        );
    }

    #[test]
    fn incoming_message_rejects_nul_and_oversized_payloads() {
        let nul = message("text/plain", "hello\0world", 11);
        assert_eq!(
            parse_incoming_message("test", &nul, "192.0.2.10:5060".parse().unwrap()).unwrap_err(),
            IncomingMessageError::BadRequest
        );

        let oversized_content = "x".repeat(MAX_MESSAGE_BYTES + 1);
        let oversized = message("text/plain", &oversized_content, oversized_content.len());
        assert_eq!(
            parse_incoming_message("test", &oversized, "192.0.2.10:5060".parse().unwrap())
                .unwrap_err(),
            IncomingMessageError::PayloadTooLarge
        );
    }

    #[test]
    fn incoming_message_rejects_invalid_request_envelope() {
        let packet = message("text/plain", "hello", 5);
        for invalid in [
            packet.replacen("MESSAGE ", "INVITE ", 1),
            packet.replace("SIP/2.0/UDP", "SIP/2.0/TCP"),
            packet.replace("z9hG4bK-message", "not-a-magic-cookie"),
            packet.replace("Max-Forwards: 70", "Max-Forwards: 0"),
            packet.replace("tag=remote-tag", "notag=remote-tag"),
        ] {
            assert!(
                parse_incoming_message("test", &invalid, "192.0.2.10:5060".parse().unwrap())
                    .is_err()
            );
        }
        assert_eq!(
            parse_incoming_message(
                "test",
                &packet.replace("Max-Forwards: 70", "Max-Forwards: 0"),
                "192.0.2.10:5060".parse().unwrap()
            )
            .unwrap_err(),
            IncomingMessageError::TooManyHops
        );
    }

    #[test]
    fn provisional_message_response_is_not_final() {
        assert!(!is_final_message_response(100));
        assert!(!is_final_message_response(183));
        assert!(is_final_message_response(200));
        assert!(is_final_message_response(503));
    }

    #[test]
    fn message_response_requires_exact_transaction_headers() {
        let response = "SIP/2.0 200 OK\r\n\
Via: SIP/2.0/UDP 192.0.2.20:5060;branch=z9hG4bK-outbound\r\n\
Call-ID: outbound-message\r\n\
CSeq: 1 MESSAGE\r\n\
Content-Length: 0\r\n\r\n";
        let udp = "192.0.2.10:5090".parse().unwrap();
        let parsed = parse_message_response(response, udp).unwrap();
        assert!(
            parse_message_response(&response.replace("SIP/2.0/UDP", "SIP/2.0/TCP"), udp).is_none()
        );
        let duplicate = response.replace(
            "Call-ID:",
            "Via: SIP/2.0/UDP 127.0.0.1;branch=other\r\nCall-ID:",
        );
        assert!(parse_message_response(&duplicate, udp).is_none());
        assert_eq!(parsed.call_id, "outbound-message");
        assert_eq!(parsed.via_branch, "z9hG4bK-outbound");
        assert_eq!(parsed.cseq, 1);

        let transaction = PendingMessageTransaction {
            message_id: "message-id".to_string(),
            peer_ip: "192.0.2.10".parse().unwrap(),
            via_branch: "z9hG4bK-outbound".to_string(),
            cseq: 1,
            deadline: Instant::now() + OUTBOUND_MESSAGE_TIMEOUT,
        };
        assert!(message_response_matches(
            &transaction,
            &parsed,
            "192.0.2.10:5090".parse().unwrap()
        ));

        let wrong_cseq = response.replace("1 MESSAGE", "2 MESSAGE");
        assert!(!message_response_matches(
            &transaction,
            &parse_message_response(&wrong_cseq, udp).unwrap(),
            "192.0.2.10:5060".parse().unwrap()
        ));
        let wrong_branch = response.replace("z9hG4bK-outbound", "z9hG4bK-other");
        assert!(!message_response_matches(
            &transaction,
            &parse_message_response(&wrong_branch, udp).unwrap(),
            "192.0.2.10:5060".parse().unwrap()
        ));
        assert!(!message_response_matches(
            &transaction,
            &parsed,
            "198.51.100.20:5060".parse().unwrap()
        ));
        assert!(parse_message_response(&response.replace("MESSAGE", "INVITE"), udp).is_none());
        assert!(parse_message_response(
            &response.replace(
                "Call-ID: outbound-message",
                "Call-ID: outbound-message\r\ni: duplicate"
            ),
            udp
        )
        .is_none());
    }
}
