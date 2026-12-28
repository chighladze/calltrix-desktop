use std::collections::HashMap;
use std::net::SocketAddr;

use super::parsing::{
    extract_domain_from_uri, extract_single_header, extract_uri_from_header,
    extract_user_from_uri_str,
};
use super::registration::RegistrationContext;
use super::SipEngine;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InboundAccount {
    pub(super) srtp: crate::models::SrtpMode,
    pub(super) account_id: String,
    pub(super) registration_id: String,
    pub(super) local_user: String,
    pub(super) local_domain: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum InboundRequestDecision {
    Accepted(InboundAccount),
    TrustedPeerUnknownTarget,
    Malformed,
    UntrustedPeer,
}

fn is_active_context(ctx: &RegistrationContext) -> bool {
    ctx.registered && !ctx.pending_unregister
}

fn source_matches_context(ctx: &RegistrationContext, source: SocketAddr) -> bool {
    use crate::models::Transport;
    if !is_active_context(ctx) {
        return false;
    }
    if ctx.owns_mixed_flow(source) {
        return true;
    }
    let expected = match ctx.account.transport {
        Transport::Tls => super::wire::is_tls(source),
        Transport::Tcp => super::wire::is_tcp(source),
        Transport::Udp => source.is_ipv4(),
        Transport::UdpTcp => source.is_ipv4() || super::wire::is_tcp(source),
    };
    expected
        && ctx
            .server_addr
            .is_some_and(|server| super::wire::matches_peer(server, source))
}

fn effective_domain(ctx: &RegistrationContext) -> &str {
    if ctx.account.domain.trim().is_empty() {
        &ctx.account.server
    } else {
        &ctx.account.domain
    }
}

fn target_matches_context(
    ctx: &RegistrationContext,
    target_user: &str,
    target_domain: &str,
) -> bool {
    ctx.account.username == target_user && effective_domain(ctx).eq_ignore_ascii_case(target_domain)
}

fn parse_request_uri(msg: &str) -> Option<&str> {
    let mut request_line = msg.lines().next()?.split_whitespace();
    let method = request_line.next()?;
    let uri = request_line.next()?;
    let version = request_line.next()?;
    if method.is_empty()
        || request_line.next().is_some()
        || version != "SIP/2.0"
        || !uri
            .get(..4)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("sip:"))
    {
        return None;
    }
    Some(uri)
}

fn parse_sip_target(uri: &str) -> Option<(String, String)> {
    if !uri
        .get(..4)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("sip:"))
    {
        return None;
    }
    let target = &uri[4..];
    let user = extract_user_from_uri_str(target);
    let domain = extract_domain_from_uri(target);
    (!user.is_empty() && !domain.is_empty()).then_some((user, domain))
}

fn request_target_matches_context(
    ctx: &RegistrationContext,
    target_user: &str,
    target_domain: &str,
    local_contact_domain: &str,
) -> bool {
    if ctx.account.username != target_user {
        return false;
    }

    // REGISTER advertises Contact as sip:<username>@<local-ip>:<port>.
    // A trusted PBX may therefore route a new call to that Contact while the
    // To header retains the original DID or alias.
    effective_domain(ctx).eq_ignore_ascii_case(target_domain)
        || local_contact_domain.eq_ignore_ascii_case(target_domain)
}

fn inbound_account(account_id: &str, ctx: &RegistrationContext) -> InboundAccount {
    InboundAccount {
        srtp: ctx.account.srtp.clone(),
        account_id: account_id.to_string(),
        registration_id: ctx.call_id_header.clone(),
        local_user: ctx.account.username.clone(),
        local_domain: effective_domain(ctx).to_string(),
    }
}

fn classify_inbound_request_with_contact(
    contexts: &HashMap<String, RegistrationContext>,
    msg: &str,
    source: SocketAddr,
    local_contact_domain: &str,
) -> InboundRequestDecision {
    let trusted_contexts = contexts
        .iter()
        .filter(|(_, ctx)| source_matches_context(ctx, source))
        .collect::<Vec<_>>();

    if trusted_contexts.is_empty() {
        return InboundRequestDecision::UntrustedPeer;
    }

    let Some(request_uri) = parse_request_uri(msg) else {
        return InboundRequestDecision::Malformed;
    };
    let Some((request_user, request_domain)) = parse_sip_target(request_uri) else {
        return InboundRequestDecision::Malformed;
    };

    let Some(to_header) = extract_single_header(msg, "To") else {
        return InboundRequestDecision::Malformed;
    };
    let Some(to_uri) = extract_uri_from_header(to_header) else {
        return InboundRequestDecision::Malformed;
    };
    let Some((to_user, to_domain)) = parse_sip_target(&to_uri) else {
        return InboundRequestDecision::Malformed;
    };

    let mut request_matches = trusted_contexts.iter().filter(|(_, ctx)| {
        request_target_matches_context(ctx, &request_user, &request_domain, local_contact_domain)
    });
    if let Some((account_id, ctx)) = request_matches.next() {
        if request_matches.next().is_none() {
            return InboundRequestDecision::Accepted(inbound_account(account_id, ctx));
        }
    }

    trusted_contexts
        .into_iter()
        .find(|(_, ctx)| target_matches_context(ctx, &to_user, &to_domain))
        .map(|(account_id, ctx)| InboundRequestDecision::Accepted(inbound_account(account_id, ctx)))
        .unwrap_or(InboundRequestDecision::TrustedPeerUnknownTarget)
}

#[cfg(test)]
fn classify_inbound_request(
    contexts: &HashMap<String, RegistrationContext>,
    msg: &str,
    source: SocketAddr,
) -> InboundRequestDecision {
    classify_inbound_request_with_contact(contexts, msg, source, "")
}

impl SipEngine {
    pub(super) fn classify_inbound_request(
        &self,
        msg: &str,
        source: SocketAddr,
    ) -> InboundRequestDecision {
        classify_inbound_request_with_contact(
            &self.registered_accounts.read(),
            msg,
            source,
            &self.signaling_contact(source).0,
        )
    }

    pub(super) fn is_trusted_signaling_peer(&self, source: SocketAddr) -> bool {
        self.registered_accounts
            .read()
            .values()
            .any(|ctx| source_matches_context(ctx, source))
    }
}

#[cfg(test)]
pub(in crate::sip) mod tests {
    use super::*;
    use crate::models::{Account, SrtpMode, Transport};
    use std::time::Instant;

    pub(in crate::sip) fn context(
        username: &str,
        domain: &str,
        server_ip: &str,
        registered: bool,
        pending_unregister: bool,
    ) -> RegistrationContext {
        RegistrationContext {
            account: Account {
                id: "account-1".to_string(),
                label: "Synthetic".to_string(),
                server: "pbx.example".to_string(),
                port: 5060,
                username: username.to_string(),
                domain: domain.to_string(),
                auth_id: username.to_string(),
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
            },
            registered,
            cseq: 1,
            call_id_header: "registration-call-id".to_string(),
            local_tag: "local-tag".to_string(),
            via_branch: "z9hG4bK-register".to_string(),
            server_addr: Some(format!("{server_ip}:5060").parse().unwrap()),
            pending_unregister,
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
            transaction_notify: std::sync::Arc::new(tokio::sync::Notify::new()),
            refresh_timer_notify: std::sync::Arc::new(tokio::sync::Notify::new()),
            auth_attempts: 0,
            last_keep_alive_at: std::time::Instant::now(),
        }
    }

    fn invite(to: &str) -> String {
        format!(
            "INVITE sip:{to} SIP/2.0\r\n\
             Via: SIP/2.0/UDP 192.0.2.10:5060;branch=z9hG4bK-test\r\n\
             From: <sip:caller@example.net>;tag=remote\r\n\
             To: <sip:{to}>\r\n\
             Call-ID: test-call\r\n\
             CSeq: 1 INVITE\r\n\
             Content-Length: 0\r\n\r\n"
        )
    }

    #[test]
    fn exact_registered_aor_and_peer_are_accepted() {
        let mut contexts = HashMap::new();
        contexts.insert(
            "account-1".to_string(),
            context("1001", "pbx.example", "192.0.2.10", true, false),
        );

        assert_eq!(
            classify_inbound_request(
                &contexts,
                &invite("1001@pbx.example"),
                "192.0.2.10:5090".parse().unwrap(),
            ),
            InboundRequestDecision::Accepted(InboundAccount {
                srtp: SrtpMode::Disabled,
                account_id: "account-1".to_string(),
                registration_id: "registration-call-id".to_string(),
                local_user: "1001".to_string(),
                local_domain: "pbx.example".to_string(),
            })
        );

        let uppercase_scheme = invite("1001@pbx.example").replacen(
            "To: <sip:1001@pbx.example>",
            "To: <SIP:1001@pbx.example>",
            1,
        );
        assert!(matches!(
            classify_inbound_request(
                &contexts,
                &uppercase_scheme,
                "192.0.2.10:5090".parse().unwrap(),
            ),
            InboundRequestDecision::Accepted(_)
        ));
    }

    #[test]
    fn username_or_domain_only_match_is_rejected() {
        let mut contexts = HashMap::new();
        contexts.insert(
            "account-1".to_string(),
            context("1001", "pbx.example", "192.0.2.10", true, false),
        );
        let source = "192.0.2.10:5060".parse().unwrap();

        assert_eq!(
            classify_inbound_request(&contexts, &invite("9999@pbx.example"), source),
            InboundRequestDecision::TrustedPeerUnknownTarget
        );
        assert_eq!(
            classify_inbound_request(&contexts, &invite("1001@other.example"), source),
            InboundRequestDecision::TrustedPeerUnknownTarget
        );

        contexts.insert(
            "account-1".to_string(),
            context("1001", "customer-aor.example", "192.0.2.10", true, false),
        );
        assert_eq!(
            classify_inbound_request(&contexts, &invite("1001@pbx.example"), source),
            InboundRequestDecision::TrustedPeerUnknownTarget
        );
    }

    #[test]
    fn unregistered_pending_or_untrusted_context_is_never_accepted() {
        for (registered, pending_unregister) in [(false, false), (true, true)] {
            let mut contexts = HashMap::new();
            contexts.insert(
                "account-1".to_string(),
                context(
                    "1001",
                    "pbx.example",
                    "192.0.2.10",
                    registered,
                    pending_unregister,
                ),
            );
            assert_eq!(
                classify_inbound_request(
                    &contexts,
                    &invite("1001@pbx.example"),
                    "192.0.2.10:5060".parse().unwrap(),
                ),
                InboundRequestDecision::UntrustedPeer
            );
        }

        let mut contexts = HashMap::new();
        contexts.insert(
            "account-1".to_string(),
            context("1001", "pbx.example", "192.0.2.10", true, false),
        );
        assert_eq!(
            classify_inbound_request(
                &contexts,
                &invite("1001@pbx.example"),
                "198.51.100.20:5060".parse().unwrap(),
            ),
            InboundRequestDecision::UntrustedPeer
        );
    }
    #[test]
    fn registered_contact_accepts_did_but_never_a_foreign_user_peer_or_offline_context() {
        let source = "192.0.2.10:5060".parse().unwrap();
        let mut contexts = HashMap::new();
        contexts.insert(
            "account-1".into(),
            context("1001", "pbx.example", "192.0.2.10", true, false),
        );
        let message = invite("did@pbx.example").replacen(
            "INVITE sip:did@pbx.example",
            "INVITE sip:1001@192.0.2.20:5060",
            1,
        );
        assert!(matches!(
            classify_inbound_request_with_contact(&contexts, &message, source, "192.0.2.20"),
            InboundRequestDecision::Accepted(_)
        ));
        let foreign = message.replacen("sip:1001@192.0.2.20", "sip:1002@192.0.2.20", 1);
        assert_eq!(
            classify_inbound_request_with_contact(&contexts, &foreign, source, "192.0.2.20"),
            InboundRequestDecision::TrustedPeerUnknownTarget
        );
        assert_eq!(
            classify_inbound_request_with_contact(
                &contexts,
                &message,
                "192.0.2.11:5060".parse().unwrap(),
                "192.0.2.20"
            ),
            InboundRequestDecision::UntrustedPeer
        );
        contexts.get_mut("account-1").unwrap().pending_unregister = true;
        assert_eq!(
            classify_inbound_request_with_contact(&contexts, &message, source, "192.0.2.20"),
            InboundRequestDecision::UntrustedPeer
        );
    }
}
