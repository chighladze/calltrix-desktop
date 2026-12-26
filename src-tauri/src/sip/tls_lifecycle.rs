use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::models::{Account, CallEndReason, CallState, Transport};

use super::{state::try_send_sip_event, SipEngine, SipEvent};

const CLOSED: &str = "TLS connection closed. Reconnect to continue.";

// EOF is not an acknowledgement of an Expires: 0 request. Keep the
// identity and latest possible expiry, without retaining a password.
pub(super) struct LostBinding {
    id: String,
    server: String,
    port: u16,
    username: String,
    domain: String,
    auth_id: String,
    until: Instant,
}

impl SipEngine {
    pub(super) fn tls_handover_blocked(&self, target: &Account, now: Instant) -> bool {
        self.lost_tls_binding.read().as_ref().is_some_and(|lost| {
            lost.until > now
                && (target.transport != Transport::Tls
                    || target.id != lost.id
                    || target.server != lost.server
                    || target.port != lost.port
                    || target.username != lost.username
                    || target.domain != lost.domain
                    || target.auth_id != lost.auth_id)
        })
    }

    // Each authenticated connection has its own token. A late EOF must
    // never close a replacement registration, even with the same server.
    pub(super) fn tls_connection_closed(&self, token: SocketAddr) {
        let mut accounts = Vec::new();
        self.registered_accounts.write().retain(|id, ctx| {
            if ctx.server_addr != Some(token) {
                return true;
            }
            ctx.transaction_notify.notify_one();
            ctx.refresh_timer_notify.notify_one();
            let now = Instant::now();
            let mut until = ctx.tls_binding_until.unwrap_or(now);
            if (!ctx.pending_unregister && ctx.registration_started_at.is_some())
                || (ctx.tls_binding_until.is_none()
                    && (ctx.registered || ctx.pending_unregister || ctx.binding_uncertain))
            {
                until =
                    until.max(now + Duration::from_secs(ctx.requested_register_expiry_secs.into()));
            }
            if until > now {
                let mut previous = self.lost_tls_binding.write();
                let account = &ctx.account;
                *previous = Some(LostBinding {
                    id: id.clone(),
                    server: account.server.clone(),
                    port: account.port,
                    username: account.username.clone(),
                    domain: account.domain.clone(),
                    auth_id: account.auth_id.clone(),
                    until: previous.as_ref().map_or(until, |old| until.max(old.until)),
                });
            }
            accounts.push(id.clone());
            false
        });

        let mut ended = Vec::new();
        for call in self
            .calls
            .write()
            .values_mut()
            .filter(|call| call.remote_addr == Some(token))
        {
            call.pending_answer = None;
            call.hold_transaction = None;
            call.pending_local_hold = None;
            call.termination = None;
            call.pending_refer = None;
            call.last_incoming_invite_response = None;
            call.setup_deadline = None;
            if call.state != CallState::Disconnected {
                let media = call.detach_ended_media(CallEndReason::TransportFailure, None);
                ended.push((call.call_id, media));
            }
        }
        for (id, media) in ended {
            media.stop();
            self.emit_call_state(id, "disconnected");
        }

        let mut messages = Vec::new();
        self.pending_messages.write().retain(|_, tx| {
            if tx.peer_ip != token.ip() {
                return true;
            }
            messages.push(tx.message_id.clone());
            false
        });
        for message_id in messages {
            try_send_sip_event(
                &self.event_tx,
                SipEvent::MessageFailed {
                    message_id,
                    reason: CLOSED.into(),
                },
            );
        }
        for account in accounts {
            self.emit_reg_status(&account, "error", CLOSED);
        }
    }

    // Unregistration can leave live dialogs behind. Keep their original
    // transport through final ACKs and pending MESSAGE responses. A short
    // grace period covers concurrent admission and queued final writes.
    pub(super) fn reap_tls_connections(
        &self,
        idle: &mut HashMap<SocketAddr, Instant>,
        now: Instant,
    ) {
        let Some(socket) = &self.socket else { return };
        let flows = socket.tls_flows();
        idle.retain(|peer, _| flows.contains(peer));
        for token in flows {
            let registered = self
                .registered_accounts
                .read()
                .values()
                .any(|ctx| ctx.server_addr == Some(token));
            let dialog = self.calls.read().values().any(|call| {
                call.remote_addr == Some(token)
                    && (call.state != CallState::Disconnected
                        || call.pending_answer.is_some()
                        || call.termination.is_some()
                        || call.completed_acks.pending(now)
                        || call
                            .terminal_retention_until
                            .is_some_and(|until| until > now))
            });
            let sending = self
                .pending_messages
                .read()
                .values()
                .any(|tx| tx.peer_ip == token.ip());
            let receiving = self
                .inbound_messages_inflight
                .read()
                .iter()
                .any(|key| key.source_ip == token.ip());
            if registered || dialog || sending || receiving {
                idle.remove(&token);
            } else if now.saturating_duration_since(*idle.entry(token).or_insert(now))
                >= Duration::from_secs(2)
            {
                socket.close_tls(token);
                idle.remove(&token);
            }
        }
    }
}
