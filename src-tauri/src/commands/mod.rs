//! Tauri command handlers, split by domain (R6 / TD-02).
//!
//! `lib.rs` keeps lifecycle, logging, `AppState`, and the handler list; the
//! actual `#[tauri::command]` functions live in these submodules. Submodules
//! are descendants of the crate root, so they can still reach crate-private
//! helpers (logging utilities, `AppState` fields) by path.

pub(crate) mod account;
pub(crate) mod call;
pub(crate) mod contact;
pub(crate) mod data;
pub(crate) mod diagnostics;
pub(crate) mod messaging;
pub(crate) mod my_day;
pub(crate) mod operator_notes;
pub(crate) mod settings;
pub(crate) mod window;

// Re-export every command so `lib.rs` can reference them by bare name in
// `tauri::generate_handler!`.
pub(crate) use account::*;
pub(crate) use call::*;
pub(crate) use contact::*;
pub(crate) use data::*;
pub(crate) use diagnostics::*;
pub(crate) use messaging::*;
pub(crate) use my_day::*;
pub(crate) use operator_notes::*;
pub(crate) use settings::*;
pub(crate) use window::*;

use crate::models::Account;
use crate::sip::SipEngine;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_ACCOUNT_ID_LENGTH: usize = 128;

pub(crate) fn validate_account_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > MAX_ACCOUNT_ID_LENGTH
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err("Invalid account identifier".to_string());
    }
    Ok(())
}

pub(crate) fn redact_account_id(id: &str) -> &'static str {
    if id.is_empty() {
        "unknown"
    } else {
        "redacted"
    }
}

pub(crate) fn account_not_found_error() -> String {
    "Account not found".to_string()
}

pub(crate) fn window_label_can_control_call(label: &str, call_id: u32) -> bool {
    label == "main" || label == format!("incoming-call-{call_id}")
}

pub(crate) fn ensure_window_can_control_call(
    window: &tauri::WebviewWindow,
    call_id: u32,
) -> Result<(), String> {
    if window_label_can_control_call(window.label(), call_id) {
        Ok(())
    } else {
        Err("This window is not authorized to control the requested call".to_string())
    }
}

/// Enforce the single-active-account invariant and (re)register.
pub(crate) async fn start_account_runtime(
    sip: &SipEngine,
    account: &Account,
    shutting_down: &AtomicBool,
) -> Result<(), String> {
    ensure_account_can_register(account)?;
    crate::sip::validation::validate_account(account)?;
    sip.confirm_previous_accounts_offline(account).await?;
    if shutting_down.load(Ordering::Acquire) {
        return Err("Calltrix is shutting down".to_string());
    }
    sip.register_account(account, shutting_down).await
}

fn ensure_account_can_register(account: &Account) -> Result<(), String> {
    if account.enabled {
        Ok(())
    } else {
        Err("This SIP account is disabled. Enable it before connecting.".to_string())
    }
}

/// Common imports for command modules.
pub(crate) mod prelude {
    pub(crate) use super::{
        account_not_found_error, ensure_window_can_control_call, redact_account_id,
        start_account_runtime, validate_account_id,
    };
    pub(crate) use crate::models::*;
    pub(crate) use crate::AppState;
    pub(crate) use tauri::{AppHandle, Manager, State, WebviewWindow};
    pub(crate) use tracing::warn;
}

#[cfg(test)]
mod tests {
    use super::{ensure_account_can_register, validate_account_id, window_label_can_control_call};
    use crate::models::Account;

    #[test]
    fn popup_can_control_only_the_call_encoded_in_its_label() {
        assert!(window_label_can_control_call("main", 42));
        assert!(window_label_can_control_call("incoming-call-42", 42));
        assert!(!window_label_can_control_call("incoming-call-41", 42));
        assert!(!window_label_can_control_call("other", 42));
    }

    #[test]
    fn disabled_account_cannot_start_registration_runtime() {
        let mut account: Account =
            serde_json::from_str(include_str!("../../../tests/contract/account.json"))
                .expect("account fixture");
        account.enabled = false;

        assert_eq!(
            ensure_account_can_register(&account),
            Err("This SIP account is disabled. Enable it before connecting.".to_string())
        );
    }

    #[test]
    fn account_ids_are_bounded_and_control_character_safe() {
        for valid in ["550e8400-e29b-41d4-a716-446655440000", "legacy_account-1"] {
            assert!(validate_account_id(valid).is_ok());
        }
        for invalid in ["", "account\r\nforged", "account/id", "non-ascii-å"] {
            assert_eq!(
                validate_account_id(invalid),
                Err("Invalid account identifier".to_string())
            );
        }
        assert!(validate_account_id(&"a".repeat(129)).is_err());
    }
}
