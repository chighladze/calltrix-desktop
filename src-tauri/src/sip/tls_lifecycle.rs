use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::models::{Account, CallEndReason, CallState, Transport};

use super::{state::try_send_sip_event, SipEngine, SipEvent};

// EOF is not an acknowledgement of an Expires: 0 request. Keep the
// identity and latest possible expiry, without retaining a password.
pub(super) struct LostBinding {
    id: String,
    transport: Transport,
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
                && (target.transport != lost.transport
                    || target.id != lost.id
                    || target.server != lost.server
                    || target.port != lost.port
                    || target.username != lost.username
                    || target.domain != lost.domain
                    || target.auth_id != lost.auth_id)
        })
    }

    // Each TCP or TLS connection has its own token. A late EOF must
    // never close a replacement registration, even with the same server.
    pub(super) fn tls_connection_closed(&self, token: SocketAddr) {
        let reason = if super::wire::is_tls(token) {
            "TLS connection closed. Reconnect to continue."
        } else {
            "TCP connection closed. Reconnect to continue."
        };
        let mut accounts = Vec::new();
        self.registered_accounts.write().retain(|id, ctx| {
            // A mixed account can have a separate outbound TCP stream for
            // large requests. Losing it must leave its UDP binding alone.
            if ctx.mixed_tcp == Some(token) {
                ctx.mixed_tcp = None;
            }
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
                    transport: account.transport.clone(),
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
                    reason: reason.into(),
                },
            );
        }
        for account in accounts {
            self.emit_reg_status(&account, "error", reason);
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
        let flows = socket.stream_flows();
        idle.retain(|peer, _| flows.contains(peer));
        for token in flows {
            let registered = self
                .registered_accounts
                .read()
                .values()
                .any(|ctx| ctx.server_addr == Some(token) || ctx.mixed_tcp == Some(token));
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
                socket.close_stream(token);
                idle.remove(&token);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sip::dialog::tests::offline_dialog;
    use crate::sip::wire::tests::tls_peer_with_udp_probe;
    use tokio::time::timeout;

    #[tokio::test]
    async fn tcp_eof_blocks_transport_switch_until_the_binding_expires() {
        let (engine, _udp) = offline_dialog(CallState::Connected).await;
        let token = "[fd43:5443::1]:5060".parse().unwrap();
        let now = Instant::now();
        let account = {
            let mut registrations = engine.registered_accounts.write();
            let ctx = registrations.get_mut("account-1").unwrap();
            ctx.server_addr = Some(token);
            ctx.account.transport = Transport::Tcp;
            ctx.pending_unregister = true;
            ctx.tls_binding_until = Some(now + Duration::from_secs(60));
            ctx.account.clone()
        };
        engine.tls_connection_closed(token);
        assert!(engine.registered_accounts.read().is_empty());
        assert!(!engine.tls_handover_blocked(&account, now));
        let mut other = account.clone();
        other.id = "other".into();
        assert!(engine.tls_handover_blocked(&other, now));
        for transport in [Transport::Udp, Transport::Tls, Transport::UdpTcp] {
            let mut changed = account.clone();
            changed.transport = transport;
            assert!(engine.tls_handover_blocked(&changed, now));
            assert!(!engine.tls_handover_blocked(&changed, now + Duration::from_secs(61)));
        }
    }

    #[tokio::test]
    async fn mixed_tcp_survives_reaping_and_its_eof_preserves_the_udp_binding() {
        let (engine, _original) = offline_dialog(CallState::Connected).await;
        let (_listener, udp) = tls_peer_with_udp_probe().await.unwrap();
        let peer = udp.local_addr().unwrap();
        let socket = engine.socket.as_ref().unwrap();
        let token = timeout(Duration::from_secs(3), socket.connect_tcp(peer))
            .await
            .unwrap()
            .unwrap();
        {
            let mut registrations = engine.registered_accounts.write();
            let ctx = registrations.get_mut("account-1").unwrap();
            ctx.account.transport = Transport::UdpTcp;
            ctx.server_addr = Some(peer);
            ctx.mixed_tcp = Some(token);
        }
        let mut idle = HashMap::new();
        let now = Instant::now();
        engine.reap_tls_connections(&mut idle, now);
        engine.reap_tls_connections(&mut idle, now + Duration::from_secs(5));
        assert!(socket.local_stream_addr(token).is_some());
        engine
            .calls
            .write()
            .values_mut()
            .next()
            .unwrap()
            .remote_addr = Some(token);
        socket.close_stream(token);
        engine.tls_connection_closed(token);
        let registrations = engine.registered_accounts.read();
        let ctx = registrations.get("account-1").unwrap();
        assert!(ctx.registered);
        assert_eq!(ctx.server_addr, Some(peer));
        assert_eq!(ctx.mixed_tcp, None);
        assert!(engine.lost_tls_binding.read().is_none());
        assert_eq!(
            engine.calls.read().values().next().unwrap().state,
            CallState::Disconnected
        );
    }
}
