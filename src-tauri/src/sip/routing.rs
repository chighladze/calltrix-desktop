use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tracing::{debug, error, info, warn};

use super::parsing::{collect_via_headers, extract_header, extract_single_header};
use super::SipEngine;
use super::USER_AGENT;

const MAX_SIP_DATAGRAM_BYTES: usize = 32 * 1024;
const REGISTRATION_KEEP_ALIVE_PAYLOAD: &[u8] = b"\r\n\r\n";

fn due_registration_keep_alive_targets(
    registrations: &mut std::collections::HashMap<String, super::registration::RegistrationContext>,
    now: Instant,
) -> Vec<SocketAddr> {
    registrations
        .values_mut()
        .filter_map(|context| {
            let interval_secs = context.account.keep_alive;
            let due = context.registered
                && !context.pending_unregister
                && interval_secs > 0
                && now.saturating_duration_since(context.last_keep_alive_at)
                    >= Duration::from_secs(u64::from(interval_secs));
            if !due {
                return None;
            }

            context.last_keep_alive_at = now;
            let auxiliary = context
                .mixed_tcp
                .filter(|peer| context.owns_mixed_flow(*peer));
            Some(context.server_addr.into_iter().chain(auxiliary))
        })
        .flatten()
        .collect()
}

impl SipEngine {
    pub async fn recv_loop(self: Arc<Self>) {
        let Some(socket) = &self.socket else {
            error!("[SIP] No socket available for recv_loop!");
            return;
        };
        let mut buf = [0u8; MAX_SIP_DATAGRAM_BYTES + 1];
        info!("[SIP] Receive loop started");

        let mut next_report_sample = Instant::now();
        let mut idle_flows = std::collections::HashMap::new();
        while self.running.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now >= next_report_sample {
                self.sample_call_media(now);
                self.reap_tls_connections(&mut idle_flows, now);
                next_report_sample = now + Duration::from_secs(1);
            }
            let recv_result =
                tokio::time::timeout(Duration::from_millis(100), socket.receive(&mut buf)).await;

            // Check deadlines before accepting late responses after sleep.
            let now = Instant::now();
            self.service_call_setups(now);
            self.service_pending_answers(now);
            self.service_hold_transactions(now);
            self.service_termination_transactions(now);
            self.expire_message_transactions();

            match recv_result {
                Ok(Ok(super::wire::WireEvent::Closed(token))) => self.tls_connection_closed(token),
                Ok(Ok(super::wire::WireEvent::Packet(len, src))) => {
                    // Even a continuous stream of keep-alives or discarded
                    // packets must leave the transaction timers running.
                    if len > MAX_SIP_DATAGRAM_BYTES {
                        warn!("[SIP] Dropped oversized SIP datagram");
                    } else if len > 4 {
                        if let Ok(msg) = std::str::from_utf8(&buf[..len]) {
                            debug!("[SIP] Received SIP datagram ({} bytes)", len);
                            self.handle_sip_message(msg, src);
                        }
                        zeroize::Zeroize::zeroize(&mut buf[..len]);
                    }
                }
                Ok(Err(e)) => {
                    if self.running.load(Ordering::Relaxed) {
                        warn!("[SIP] Recv error: {e}");
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(_) => {}
            }

            let keep_alive_targets = due_registration_keep_alive_targets(
                &mut self.registered_accounts.write(),
                Instant::now(),
            );
            for addr in keep_alive_targets {
                match socket.try_send_to(REGISTRATION_KEEP_ALIVE_PAYLOAD, addr) {
                    Ok(sent) if sent == REGISTRATION_KEEP_ALIVE_PAYLOAD.len() => {}
                    Ok(_) => warn!(
                        code = "keep_alive_short_send",
                        "[SIP] Registration keep-alive datagram was incomplete"
                    ),
                    Err(error) => warn!(
                        code = "keep_alive_send_failed",
                        error_kind = ?error.kind(),
                        "[SIP] Could not send registration keep-alive"
                    ),
                }
            }
        }
        info!("[SIP] Receive loop stopped");
    }

    fn handle_sip_message(self: &Arc<Self>, msg: &str, src: SocketAddr) {
        let first_line = match msg.lines().next() {
            Some(l) => l.trim(),
            None => return,
        };

        if first_line.starts_with("SIP/2.0 ") {
            let status = first_line
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(0);
            let cseq_method = extract_header(msg, "CSeq")
                .map(|s| s.split_whitespace().last().unwrap_or("").to_string())
                .unwrap_or_default();

            debug!("[SIP] Response {status}");

            match cseq_method.as_str() {
                "REGISTER" => self.handle_register_response(msg, status, src),
                "INVITE" => self.handle_invite_response(msg, status, src),
                "BYE" => {
                    self.handle_termination_response(msg, status, src);
                    self.handle_transfer_bye_response(msg, status, src);
                }
                "CANCEL" => self.handle_termination_response(msg, status, src),
                "INFO" => debug!("[SIP] INFO response {status}"),
                "REFER" => self.handle_refer_response(msg, status, src),
                "MESSAGE" => self.handle_message_response(msg, status, src),
                _ => debug!("[SIP] Unhandled response method"),
            }
        } else if first_line.starts_with("INVITE ") {
            self.handle_incoming_invite_or_reinvite(msg, src);
        } else if first_line.starts_with("BYE ") {
            self.handle_incoming_bye(msg, src);
        } else if first_line.starts_with("ACK ") {
            self.observe_invite_ack(msg, src);
        } else if first_line.starts_with("CANCEL ") {
            self.handle_incoming_cancel(msg, src);
        } else if first_line.starts_with("OPTIONS ") {
            if self.is_trusted_signaling_peer(src) {
                self.send_options_reply(msg, src);
            }
        } else if first_line.starts_with("MESSAGE ") {
            self.handle_incoming_message(msg, src);
        } else if first_line.starts_with("NOTIFY ") {
            self.handle_refer_notify(msg, src);
        } else {
            debug!("[SIP] Ignored unsupported SIP request");
        }
    }

    fn send_options_reply(&self, msg: &str, src: SocketAddr) {
        let Some(socket) = &self.socket else { return };
        let via_headers = collect_via_headers(msg);
        let (Some(from), Some(to), Some(call_id_h), Some(cseq)) = (
            extract_single_header(msg, "From"),
            extract_single_header(msg, "To"),
            extract_single_header(msg, "Call-ID"),
            extract_single_header(msg, "CSeq"),
        ) else {
            return;
        };
        if via_headers.is_empty() {
            return;
        }

        let response = format!(
            "SIP/2.0 200 OK\r\n{via_headers}From: {from}\r\nTo: {to}\r\nCall-ID: {call_id_h}\r\nCSeq: {cseq}\r\nAllow: INVITE, ACK, CANCEL, BYE, MESSAGE, OPTIONS\r\nUser-Agent: {USER_AGENT}\r\nContent-Length: 0\r\n\r\n"
        );
        let _ = socket.try_send_to(response.as_bytes(), src);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::models::{Account, SrtpMode, Transport};

    use super::*;
    use crate::sip::registration::RegistrationContext;

    fn registration_context(
        account_id: &str,
        keep_alive: u32,
        registered: bool,
        pending_unregister: bool,
        last_keep_alive_at: Instant,
    ) -> RegistrationContext {
        RegistrationContext {
            account: Account {
                id: account_id.to_string(),
                label: "Synthetic account".to_string(),
                server: "127.0.0.1".to_string(),
                port: 5060,
                username: "1001".to_string(),
                domain: "pbx.invalid".to_string(),
                auth_id: "1001".to_string(),
                password: String::new(),
                has_password: false,
                display_name: "Synthetic User".to_string(),
                dialing_prefix: String::new(),
                proxy: String::new(),
                transport: Transport::Udp,
                srtp: SrtpMode::Disabled,
                ice_enabled: false,
                stun_server: String::new(),
                keep_alive,
                register_refresh: 300,
                publish_presence: false,
                enabled: true,
                registration_status: None,
            },
            registered,
            cseq: 1,
            call_id_header: format!("{account_id}@invalid"),
            local_tag: "local-tag".to_string(),
            via_branch: "z9hG4bK-synthetic".to_string(),
            server_addr: Some("127.0.0.1:5060".parse().unwrap()),
            pending_unregister,
            querying_removal: false,
            unregister_failed: false,
            binding_uncertain: false,
            unregister_confirmation: None,
            registration_started_at: None,
            re_register_generation: 1,
            requested_register_expiry_secs: 300,
            tls_binding_until: None,
            mixed_tcp: None,
            last_completed_cseq: Some(1),
            last_provisional_cseq: None,
            transaction_notify: std::sync::Arc::new(tokio::sync::Notify::new()),
            refresh_timer_notify: std::sync::Arc::new(tokio::sync::Notify::new()),
            auth_attempts: 0,
            last_keep_alive_at,
        }
    }

    #[test]
    fn keep_alive_targets_use_each_registered_accounts_interval() {
        let now = Instant::now();
        let mut registrations = HashMap::from([
            (
                "due".to_string(),
                registration_context("due", 5, true, false, now - Duration::from_secs(5)),
            ),
            (
                "later".to_string(),
                registration_context("later", 30, true, false, now - Duration::from_secs(5)),
            ),
        ]);

        let targets = due_registration_keep_alive_targets(&mut registrations, now);

        assert_eq!(targets, vec!["127.0.0.1:5060".parse().unwrap()]);
        assert!(due_registration_keep_alive_targets(&mut registrations, now).is_empty());
    }

    #[test]
    fn mixed_keep_alive_includes_only_the_current_auxiliary_connection() {
        let now = Instant::now();
        let mut ctx = registration_context("mixed", 5, true, false, now - Duration::from_secs(5));
        ctx.account.transport = Transport::UdpTcp;
        let udp = ctx.server_addr.unwrap();
        let tcp = "[fd43:5443::1:7f00:1]:5060".parse().unwrap();
        ctx.mixed_tcp = Some(tcp);
        let mut registrations = HashMap::from([("mixed".to_string(), ctx)]);
        assert_eq!(
            due_registration_keep_alive_targets(&mut registrations, now),
            [udp, tcp]
        );
        registrations.get_mut("mixed").unwrap().mixed_tcp = None;
        assert_eq!(
            due_registration_keep_alive_targets(&mut registrations, now + Duration::from_secs(5)),
            [udp]
        );
    }

    #[test]
    fn keep_alive_skips_disabled_inactive_and_unregistering_accounts() {
        let now = Instant::now();
        let overdue = now - Duration::from_secs(60);
        let mut registrations = HashMap::from([
            (
                "disabled".to_string(),
                registration_context("disabled", 0, true, false, overdue),
            ),
            (
                "inactive".to_string(),
                registration_context("inactive", 5, false, false, overdue),
            ),
            (
                "unregistering".to_string(),
                registration_context("unregistering", 5, true, true, overdue),
            ),
        ]);

        assert!(due_registration_keep_alive_targets(&mut registrations, now).is_empty());
    }
}
