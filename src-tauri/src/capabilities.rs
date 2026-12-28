use crate::models::{
    Account, AccountPayload, AppSettings, AutoAnswerMode, CallForwardingMode, SrtpMode, Transport,
};

pub(crate) const WINDOWS_ALPHA_VIDEO_ERROR: &str =
    "Video calls are not available in the Windows alpha";
pub(crate) const WINDOWS_ALPHA_CONFERENCE_ERROR: &str =
    "Conference calls are not available in the Windows alpha";
pub(crate) const WINDOWS_ALPHA_UNATTENDED_AUTO_ANSWER: bool = false;
pub(crate) const LOCAL_RECORDING_AVAILABLE: bool = false;
pub(crate) const LOCAL_RECORDING_UNAVAILABLE_ERROR: &str =
    "Local call recording is not available in the Windows alpha";

pub(crate) fn ensure_local_recording_available() -> Result<(), String> {
    if LOCAL_RECORDING_AVAILABLE {
        Ok(())
    } else {
        Err(LOCAL_RECORDING_UNAVAILABLE_ERROR.to_string())
    }
}

fn validate_account_capability_values(
    transport: &Transport,
    srtp: &SrtpMode,
    proxy: &str,
    ice_enabled: bool,
    stun_server: &str,
    publish_presence: bool,
) -> Result<(), String> {
    if !matches!(
        (transport, srtp),
        (
            Transport::Udp | Transport::Tcp | Transport::UdpTcp,
            SrtpMode::Disabled
        ) | (Transport::Tls, SrtpMode::Disabled | SrtpMode::Required)
    ) {
        return Err("SRTP requires TLS and must be required or disabled".to_string());
    }
    if !proxy.trim().is_empty() {
        return Err("Outbound SIP proxy is not available in the Windows alpha".to_string());
    }
    if ice_enabled {
        return Err("ICE is not available in the Windows alpha".to_string());
    }
    if !stun_server.trim().is_empty() {
        return Err("Per-account STUN is not available in the Windows alpha".to_string());
    }
    if publish_presence {
        return Err("SIP presence is not available in the Windows alpha".to_string());
    }
    Ok(())
}

pub(crate) fn validate_account_capabilities(account: &Account) -> Result<(), String> {
    validate_account_capability_values(
        &account.transport,
        &account.srtp,
        &account.proxy,
        account.ice_enabled,
        &account.stun_server,
        account.publish_presence,
    )
}

pub(crate) fn validate_account_payload_capabilities(
    payload: &AccountPayload,
) -> Result<(), String> {
    validate_account_capability_values(
        &payload.transport,
        &payload.srtp,
        &payload.proxy,
        payload.ice_enabled,
        &payload.stun_server,
        payload.publish_presence,
    )
}

pub(crate) fn validate_app_settings_capabilities(settings: &AppSettings) -> Result<(), String> {
    if settings.enable_stun || !settings.stun_server.trim().is_empty() {
        return Err("Global STUN is not available in the Windows alpha".to_string());
    }
    if settings.enable_srtp {
        return Err("Global SRTP is not available in the Windows alpha".to_string());
    }
    if settings.call_forwarding != CallForwardingMode::No
        || !settings.forwarding_number.trim().is_empty()
    {
        return Err("Automatic call forwarding is not available in the Windows alpha".to_string());
    }
    if settings.auto_answer != AutoAnswerMode::Off {
        return Err("Automatic call answering is not available in the Windows alpha".to_string());
    }
    Ok(())
}

pub(crate) fn validate_settings_patch_capabilities(
    patch: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    if patch.get("enableStun").and_then(serde_json::Value::as_bool) == Some(true) {
        return Err("Global STUN is not available in the Windows alpha".to_string());
    }
    if patch
        .get("stunServer")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|value| !value.trim().is_empty())
    {
        return Err("Global STUN is not available in the Windows alpha".to_string());
    }
    if patch.get("enableSrtp").and_then(serde_json::Value::as_bool) == Some(true) {
        return Err("Global SRTP is not available in the Windows alpha".to_string());
    }
    if patch
        .get("callForwarding")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|value| value != "no")
        || patch
            .get("forwardingNumber")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    {
        return Err("Automatic call forwarding is not available in the Windows alpha".to_string());
    }
    if patch
        .get("autoAnswer")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|value| value != "off")
    {
        return Err("Automatic call answering is not available in the Windows alpha".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supported_payload() -> AccountPayload {
        AccountPayload {
            label: "Test account".to_string(),
            server: "pbx.example".to_string(),
            port: 5060,
            username: "1001".to_string(),
            domain: "pbx.example".to_string(),
            auth_id: "1001".to_string(),
            password: Some("synthetic-password".to_string()),
            display_name: "Test User".to_string(),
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
    fn windows_alpha_accepts_udp_without_optional_network_features() {
        assert!(validate_account_payload_capabilities(&supported_payload()).is_ok());
    }

    #[test]
    fn only_explicit_security_profiles_are_supported() {
        for transport in [
            Transport::Tcp,
            Transport::UdpTcp,
            Transport::Tls,
            Transport::Udp,
        ] {
            for mode in [SrtpMode::Disabled, SrtpMode::Required, SrtpMode::Optional] {
                let mut payload = supported_payload();
                payload.transport = transport.clone();
                payload.srtp = mode;
                let allowed = match transport {
                    Transport::Udp | Transport::Tcp | Transport::UdpTcp => {
                        payload.srtp == SrtpMode::Disabled
                    }
                    Transport::Tls => payload.srtp != SrtpMode::Optional,
                };
                assert_eq!(
                    validate_account_payload_capabilities(&payload).is_ok(),
                    allowed
                );
            }
        }
    }

    #[test]
    fn windows_alpha_rejects_srtp_proxy_ice_and_stun() {
        for mode in [SrtpMode::Optional, SrtpMode::Required] {
            let mut srtp = supported_payload();
            srtp.srtp = mode;
            assert!(validate_account_payload_capabilities(&srtp).is_err());
        }

        let mut proxy = supported_payload();
        proxy.proxy = "proxy.example".to_string();
        assert!(validate_account_payload_capabilities(&proxy).is_err());

        let mut ice = supported_payload();
        ice.ice_enabled = true;
        assert!(validate_account_payload_capabilities(&ice).is_err());

        let mut stun = supported_payload();
        stun.stun_server = "stun.example".to_string();
        assert!(validate_account_payload_capabilities(&stun).is_err());

        let mut presence = supported_payload();
        presence.publish_presence = true;
        assert!(validate_account_payload_capabilities(&presence).is_err());
    }

    #[test]
    fn windows_alpha_rejects_global_stun_and_srtp() {
        let mut settings = AppSettings::default();
        assert!(validate_app_settings_capabilities(&settings).is_ok());

        settings.enable_stun = true;
        assert!(validate_app_settings_capabilities(&settings).is_err());
        settings.enable_stun = false;
        settings.stun_server = "stun.example:19302".to_string();
        assert!(validate_app_settings_capabilities(&settings).is_err());
        settings.stun_server.clear();
        settings.enable_srtp = true;
        assert!(validate_app_settings_capabilities(&settings).is_err());
        settings.enable_srtp = false;
        settings.call_forwarding = CallForwardingMode::Always;
        assert!(validate_app_settings_capabilities(&settings).is_err());
        settings.call_forwarding = CallForwardingMode::No;
        settings.auto_answer = AutoAnswerMode::Always;
        assert!(validate_app_settings_capabilities(&settings).is_err());
    }

    #[test]
    fn windows_alpha_rejects_direct_ipc_patch_for_global_stun() {
        let mut patch = serde_json::Map::new();
        patch.insert("enableStun".to_string(), serde_json::Value::Bool(true));
        assert!(validate_settings_patch_capabilities(&patch).is_err());
    }

    #[test]
    fn windows_alpha_local_recording_capability_is_stably_unavailable() {
        assert_eq!(
            ensure_local_recording_available(),
            Err(LOCAL_RECORDING_UNAVAILABLE_ERROR.to_string())
        );
        assert!(!LOCAL_RECORDING_UNAVAILABLE_ERROR.contains(['/', '\\']));
    }
}
