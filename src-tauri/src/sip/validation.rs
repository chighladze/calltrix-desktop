use crate::models::{Account, AccountPayload};

const MAX_DIAL_TARGET_LEN: usize = 64;
const MAX_SIP_USER_LEN: usize = 128;
const MAX_HOST_LEN: usize = 255;
const MAX_DISPLAY_NAME_LEN: usize = 128;
const MAX_LABEL_LEN: usize = 128;
const MAX_PASSWORD_LEN: usize = 1024;
const MAX_DIALING_PREFIX_LEN: usize = 16;
pub(super) const MAX_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_DTMF_DIGITS: usize = 64;
pub(super) const MIN_REGISTER_EXPIRY_SECS: u32 = 60;
pub(super) const MAX_REGISTER_EXPIRY_SECS: u32 = 86_400;
const MIN_KEEP_ALIVE_SECS: u32 = 5;
const MAX_KEEP_ALIVE_SECS: u32 = 3_600;

pub(crate) fn normalize_account_payload(payload: &mut AccountPayload) -> Result<(), String> {
    payload.label = payload.label.trim().to_string();
    payload.server = payload.server.trim().to_string();
    payload.username = payload.username.trim().to_string();
    payload.domain = payload.domain.trim().to_string();
    payload.auth_id = payload.auth_id.trim().to_string();
    payload.display_name = payload.display_name.trim().to_string();
    payload.dialing_prefix = normalize_dialing_prefix(&payload.dialing_prefix)?;
    payload.proxy = payload.proxy.trim().to_string();
    payload.stun_server = payload.stun_server.trim().to_string();
    Ok(())
}

// Rebinding an existing thread to a different PBX could redirect replies.
// Password rotation, display and device preferences do not affect routing.
pub(crate) fn changes_message_identity(current: &Account, next: &AccountPayload) -> bool {
    !current.server.eq_ignore_ascii_case(&next.server)
        || current.port != next.port
        || current.transport != next.transport
        || !current.domain.eq_ignore_ascii_case(&next.domain)
        || current.username != next.username
        || current.auth_id != next.auth_id
}

pub(crate) fn normalize_dial_target(value: &str) -> Result<String, String> {
    let normalized: String = value
        .trim()
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace() && !matches!(ch, '-' | '(' | ')'))
        .collect();

    if normalized.is_empty() {
        return Err("Dial target is required".to_string());
    }
    if normalized.len() > MAX_DIAL_TARGET_LEN {
        return Err("Dial target is too long".to_string());
    }
    let supported = if let Some(international) = normalized.strip_prefix('+') {
        !international.is_empty() && international.chars().all(|ch| ch.is_ascii_digit())
    } else {
        normalized
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '*' | '#'))
    };
    if !supported {
        return Err("Dial target contains unsupported characters".to_string());
    }

    Ok(normalized)
}

pub(crate) fn normalize_dialing_prefix(value: &str) -> Result<String, String> {
    let normalized = value.trim().to_string();

    if normalized.len() > MAX_DIALING_PREFIX_LEN {
        return Err("Dialing prefix is too long".to_string());
    }
    let supported = if let Some(international) = normalized.strip_prefix('+') {
        international.chars().all(|ch| ch.is_ascii_digit())
    } else {
        normalized
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '*' | '#'))
    };
    if !supported {
        return Err("Dialing prefix contains unsupported characters".to_string());
    }

    Ok(normalized)
}

pub(crate) fn apply_dialing_prefix(value: &str, prefix: &str) -> Result<String, String> {
    let number = normalize_dial_target(value)?;
    let prefix = normalize_dialing_prefix(prefix)?;

    if prefix.is_empty() {
        return Ok(number);
    }

    // Prefixes are PSTN access rules, not extension or PBX feature-code rules.
    // A prefix replaces the canonical international '+' marker.
    let pstn_number = number.strip_prefix('+').unwrap_or(&number);
    if pstn_number.len() <= 3 || !pstn_number.chars().all(|ch| ch.is_ascii_digit()) {
        return Ok(number);
    }
    let prefix_match = prefix.strip_prefix('+').unwrap_or(&prefix);
    if pstn_number.starts_with(prefix_match) {
        return if prefix.starts_with('+') {
            normalize_dial_target(&format!("+{pstn_number}"))
        } else {
            Ok(pstn_number.to_string())
        };
    }

    normalize_dial_target(&format!("{prefix}{pstn_number}"))
}

pub(crate) fn normalize_transfer_target(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if let Some((user, host)) = trimmed.split_once('@') {
        if host.contains('@') {
            return Err("Transfer target is invalid".to_string());
        }
        let user = normalize_dial_target(user)?;
        validate_host("Transfer target domain", host, false)?;
        Ok(format!("{user}@{host}"))
    } else {
        normalize_dial_target(trimmed)
    }
}

pub(crate) fn validate_dtmf_digits(value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err("DTMF digits are required".to_string());
    }
    if value.len() > MAX_DTMF_DIGITS {
        return Err("Too many DTMF digits".to_string());
    }
    if !value
        .chars()
        .all(|ch| ch.is_ascii_digit() || matches!(ch, '*' | '#' | 'A'..='D' | 'a'..='d'))
    {
        return Err("DTMF digits contain unsupported characters".to_string());
    }
    Ok(())
}

pub(crate) fn validate_message_content(value: &str) -> Result<(), String> {
    if value.as_bytes().contains(&0) {
        return Err("Message contains an unsupported control character".to_string());
    }
    if value.len() > MAX_MESSAGE_BYTES {
        return Err("Message is too long".to_string());
    }
    Ok(())
}

pub(crate) fn validate_account(account: &Account) -> Result<(), String> {
    crate::capabilities::validate_account_capabilities(account)?;
    validate_account_fields(
        &account.label,
        &account.server,
        account.port,
        &account.username,
        &account.domain,
        &account.auth_id,
        &account.password,
        &account.display_name,
        &account.dialing_prefix,
        &account.proxy,
        &account.stun_server,
        account.keep_alive,
        account.register_refresh,
    )
}

pub(crate) fn validate_account_payload(payload: &AccountPayload) -> Result<(), String> {
    crate::capabilities::validate_account_payload_capabilities(payload)?;
    validate_account_fields(
        &payload.label,
        &payload.server,
        payload.port,
        &payload.username,
        &payload.domain,
        &payload.auth_id,
        payload.password.as_deref().unwrap_or(""),
        &payload.display_name,
        &payload.dialing_prefix,
        &payload.proxy,
        &payload.stun_server,
        payload.keep_alive,
        payload.register_refresh,
    )
}

#[allow(clippy::too_many_arguments)]
fn validate_account_fields(
    label: &str,
    server: &str,
    port: u16,
    username: &str,
    domain: &str,
    auth_id: &str,
    password: &str,
    display_name: &str,
    dialing_prefix: &str,
    proxy: &str,
    stun_server: &str,
    keep_alive: u32,
    register_refresh: u32,
) -> Result<(), String> {
    validate_text("Account label", label, MAX_LABEL_LEN, false)?;
    validate_host("SIP server", server, false)?;
    if port == 0 {
        return Err("SIP port must be between 1 and 65535".to_string());
    }
    validate_sip_user("SIP username", username, false)?;
    validate_host("SIP domain", domain, true)?;
    validate_auth_id(auth_id)?;
    if password.len() > MAX_PASSWORD_LEN {
        return Err("SIP password is too long".to_string());
    }
    validate_display_name(display_name)?;
    normalize_dialing_prefix(dialing_prefix)?;
    validate_host("SIP proxy", proxy, true)?;
    validate_host("STUN server", stun_server, true)?;
    if keep_alive != 0 && !(MIN_KEEP_ALIVE_SECS..=MAX_KEEP_ALIVE_SECS).contains(&keep_alive) {
        return Err(format!(
            "Keep-alive interval must be 0 or between {MIN_KEEP_ALIVE_SECS} and {MAX_KEEP_ALIVE_SECS} seconds"
        ));
    }
    if !(MIN_REGISTER_EXPIRY_SECS..=MAX_REGISTER_EXPIRY_SECS).contains(&register_refresh) {
        return Err(format!(
            "Registration refresh must be between {MIN_REGISTER_EXPIRY_SECS} and {MAX_REGISTER_EXPIRY_SECS} seconds"
        ));
    }
    Ok(())
}

fn validate_sip_user(label: &str, value: &str, allow_empty: bool) -> Result<(), String> {
    if value.is_empty() {
        return if allow_empty {
            Ok(())
        } else {
            Err(format!("{label} is required"))
        };
    }
    if value.len() > MAX_SIP_USER_LEN {
        return Err(format!("{label} is too long"));
    }
    if !value.chars().all(|ch| {
        ch.is_ascii_alphanumeric()
            || matches!(
                ch,
                '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')' | '+' | '#'
            )
    }) {
        return Err(format!("{label} contains unsupported characters"));
    }
    Ok(())
}

fn validate_auth_id(value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Ok(());
    }
    if value.len() > MAX_SIP_USER_LEN {
        return Err("SIP auth ID is too long".to_string());
    }
    if value
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '"' | '\\'))
    {
        return Err("SIP auth ID contains unsupported characters".to_string());
    }
    Ok(())
}

fn validate_host(label: &str, value: &str, allow_empty: bool) -> Result<(), String> {
    if value.is_empty() {
        return if allow_empty {
            Ok(())
        } else {
            Err(format!("{label} is required"))
        };
    }
    if value.len() > MAX_HOST_LEN {
        return Err(format!("{label} is too long"));
    }
    if !value.is_ascii()
        || value.chars().any(|ch| {
            ch.is_control()
                || ch.is_whitespace()
                || matches!(
                    ch,
                    '@' | '<' | '>' | '"' | '\\' | '/' | '?' | '#' | ';' | ':'
                )
        })
    {
        return Err(format!("{label} contains unsupported characters"));
    }
    Ok(())
}

fn validate_display_name(value: &str) -> Result<(), String> {
    validate_text("Display name", value, MAX_DISPLAY_NAME_LEN, true)?;
    if value.chars().any(|ch| matches!(ch, '"' | '\\' | '<' | '>')) {
        return Err("Display name contains unsupported characters".to_string());
    }
    Ok(())
}

fn validate_text(
    label: &str,
    value: &str,
    max_len: usize,
    allow_empty: bool,
) -> Result<(), String> {
    if value.is_empty() && !allow_empty {
        return Err(format!("{label} is required"));
    }
    if value.len() > max_len {
        return Err(format!("{label} is too long"));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("{label} contains an unsupported control character"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{SrtpMode, Transport};

    fn valid_payload() -> AccountPayload {
        AccountPayload {
            label: "User 1001".to_string(),
            server: "pbx.internal.example".to_string(),
            port: 5060,
            username: "1001".to_string(),
            domain: "pbx.internal.example".to_string(),
            auth_id: "1001@example.com".to_string(),
            password: Some("secret".to_string()),
            display_name: "User One".to_string(),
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
        }
    }

    #[test]
    fn dial_target_normalizes_common_presentation_characters() {
        assert_eq!(
            normalize_dial_target(" +1 (202) 555-0104 ").unwrap(),
            "+12025550104"
        );
        assert_eq!(normalize_dial_target("*8#").unwrap(), "*8#");
        assert_eq!(normalize_dial_target("12*34#").unwrap(), "12*34#");
    }

    #[test]
    fn dial_target_allows_plus_only_as_a_numeric_international_prefix() {
        assert_eq!(
            normalize_dial_target("+12025550104").unwrap(),
            "+12025550104"
        );

        for invalid in ["12+34", "++12025550104", "+", "+*8#"] {
            assert!(
                normalize_dial_target(invalid).is_err(),
                "accepted {invalid}"
            );
        }
    }

    #[test]
    fn dial_target_rejects_header_injection_and_oversized_values() {
        assert!(normalize_dial_target("1001\r\nX-Evil: yes").is_err());
        assert!(normalize_dial_target(&"1".repeat(MAX_DIAL_TARGET_LEN + 1)).is_err());
    }

    #[test]
    fn dialing_prefix_is_added_once_to_pstn_targets_after_normalization() {
        assert_eq!(
            apply_dialing_prefix("123 45-67-89", "0").unwrap(),
            "0123456789"
        );
        assert_eq!(
            apply_dialing_prefix("(012) 345-67-89", "0").unwrap(),
            "0123456789"
        );
        assert_eq!(apply_dialing_prefix("123456789", "").unwrap(), "123456789");
        assert_eq!(
            apply_dialing_prefix("123456789", "9").unwrap(),
            "9123456789"
        );
    }

    #[test]
    fn dialing_prefix_replaces_a_leading_international_marker() {
        assert_eq!(
            apply_dialing_prefix("+1 202 555-0104", "0").unwrap(),
            "012025550104"
        );
        assert_eq!(apply_dialing_prefix("+441234", "+").unwrap(), "+441234");
        assert_eq!(apply_dialing_prefix("+441234", "+44").unwrap(), "+441234");
        assert_eq!(apply_dialing_prefix("1234", "+44").unwrap(), "+441234");
    }

    #[test]
    fn dialing_prefix_skips_short_extensions_and_feature_codes() {
        assert_eq!(apply_dialing_prefix("112", "0").unwrap(), "112");
        assert_eq!(apply_dialing_prefix("*8#", "0").unwrap(), "*8#");
        assert_eq!(apply_dialing_prefix("#21#", "0").unwrap(), "#21#");
        assert_eq!(apply_dialing_prefix("1234", "0").unwrap(), "01234");
    }

    #[test]
    fn dialing_prefix_rejects_unsafe_or_oversized_values_and_targets() {
        assert!(normalize_dialing_prefix("0\r\nX-Evil: yes").is_err());
        assert!(normalize_dialing_prefix("0+").is_err());
        assert!(normalize_dialing_prefix("+*9").is_err());
        assert!(normalize_dialing_prefix(&"1".repeat(MAX_DIALING_PREFIX_LEN + 1)).is_err());
        assert!(apply_dialing_prefix(&"1".repeat(MAX_DIAL_TARGET_LEN), "0").is_err());
    }

    #[test]
    fn message_identity_survives_password_rotation_but_not_an_account_rebind() {
        let mut next = valid_payload();
        let mut data = serde_json::to_value(&next).unwrap();
        data["id"] = "test".into();
        data["password"] = "synthetic".into();
        let current = serde_json::from_value(data).unwrap();
        next.password = Some("rotated".into());
        next.label = "Updated".into();
        assert!(!changes_message_identity(&current, &next));
        next.transport = crate::models::Transport::Tls;
        assert!(changes_message_identity(&current, &next));
        next.transport = current.transport.clone();
        next.server = "different.invalid".into();
        assert!(changes_message_identity(&current, &next));
        next.server = current.server.clone();
        next.username.push('1');
        assert!(changes_message_identity(&current, &next));
    }

    #[test]
    fn account_payload_normalization_trims_configuration_but_not_passwords() {
        let mut payload = valid_payload();
        payload.label = "  Work SIP  ".to_string();
        payload.server = "  pbx.example.invalid  ".to_string();
        payload.username = "  1001  ".to_string();
        payload.domain = "  example.invalid  ".to_string();
        payload.auth_id = "  auth-1001  ".to_string();
        payload.password = Some("  password spaces are significant  ".to_string());
        payload.display_name = "  Test User  ".to_string();
        payload.dialing_prefix = "  9  ".to_string();

        normalize_account_payload(&mut payload).unwrap();

        assert_eq!(payload.label, "Work SIP");
        assert_eq!(payload.server, "pbx.example.invalid");
        assert_eq!(payload.username, "1001");
        assert_eq!(payload.domain, "example.invalid");
        assert_eq!(payload.auth_id, "auth-1001");
        assert_eq!(payload.display_name, "Test User");
        assert_eq!(payload.dialing_prefix, "9");
        assert_eq!(
            payload.password.as_deref(),
            Some("  password spaces are significant  ")
        );
    }

    #[test]
    fn keep_alive_allows_disabled_or_bounded_intervals() {
        for interval in [0, MIN_KEEP_ALIVE_SECS, 15, MAX_KEEP_ALIVE_SECS] {
            let mut payload = valid_payload();
            payload.keep_alive = interval;
            assert!(validate_account_payload(&payload).is_ok());
        }

        for interval in [1, MIN_KEEP_ALIVE_SECS - 1, MAX_KEEP_ALIVE_SECS + 1] {
            let mut payload = valid_payload();
            payload.keep_alive = interval;
            assert!(validate_account_payload(&payload).is_err());
        }
    }

    #[test]
    fn transfer_target_accepts_optional_safe_domain() {
        assert_eq!(
            normalize_transfer_target("1002@pbx.example").unwrap(),
            "1002@pbx.example"
        );
        assert!(normalize_transfer_target("1002@pbx.example\r\nX-Evil: yes").is_err());
    }

    #[test]
    fn account_rejects_header_breaking_fields() {
        let mut payload = valid_payload();
        payload.display_name = "User\"\r\nX-Evil: yes".to_string();
        assert!(validate_account_payload(&payload).is_err());

        let mut payload = valid_payload();
        payload.username = "1001>\r\nX-Evil: yes".to_string();
        assert!(validate_account_payload(&payload).is_err());

        let mut payload = valid_payload();
        payload.domain = "pbx.example\r\nX-Evil: yes".to_string();
        assert!(validate_account_payload(&payload).is_err());
    }

    #[test]
    fn account_accepts_valid_user_payload() {
        assert!(validate_account_payload(&valid_payload()).is_ok());
    }

    #[test]
    fn account_rejects_zero_sip_port() {
        let mut payload = valid_payload();
        payload.port = 0;
        assert_eq!(
            validate_account_payload(&payload).unwrap_err(),
            "SIP port must be between 1 and 65535"
        );
    }

    #[test]
    fn account_rejects_an_embedded_registrar_port() {
        let mut payload = valid_payload();
        payload.server = "pbx.example.invalid:5070".to_string();
        assert_eq!(
            validate_account_payload(&payload).unwrap_err(),
            "SIP server contains unsupported characters"
        );
    }

    #[test]
    fn account_bounds_registration_and_keepalive_intervals() {
        for invalid in [0, 1, MIN_REGISTER_EXPIRY_SECS - 1, u32::MAX] {
            let mut payload = valid_payload();
            payload.register_refresh = invalid;
            assert!(validate_account_payload(&payload).is_err());
        }
        for valid in [MIN_REGISTER_EXPIRY_SECS, MAX_REGISTER_EXPIRY_SECS] {
            let mut payload = valid_payload();
            payload.register_refresh = valid;
            assert!(validate_account_payload(&payload).is_ok());
        }
    }

    #[test]
    fn dtmf_rejects_non_dtmf_content() {
        assert!(validate_dtmf_digits("12#*AD").is_ok());
        assert!(validate_dtmf_digits("1\r\nSignal=9").is_err());
    }

    #[test]
    fn message_rejects_nul_and_oversized_content() {
        assert!(validate_message_content("hello\r\nworld").is_ok());
        assert!(validate_message_content("hello\0world").is_err());
        assert!(validate_message_content(&"a".repeat(MAX_MESSAGE_BYTES + 1)).is_err());
    }
}
