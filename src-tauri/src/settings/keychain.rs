use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use tracing::warn;

use super::KEYRING_ACCOUNT_PREFIX;
#[cfg(not(test))]
use super::KEYRING_SERVICE;
use crate::error::{AppError, AppResult};

const KEYCHAIN_UNAVAILABLE_ERROR: &str =
    "OS credential storage is unavailable. Retry the operation.";
const CREDENTIAL_ENVELOPE_PREFIX: &str = "calltrix-credential:v1:";
pub(super) const KEYCHAIN_RECOVERY_MAX_BYTES: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug)]
pub(super) enum KeychainRecoveryStage {
    StartupRead,
    RetryRead,
}

impl KeychainRecoveryStage {
    fn as_str(self) -> &'static str {
        match self {
            Self::StartupRead => "startup_read",
            Self::RetryRead => "retry_read",
        }
    }
}

fn keychain_unavailable() -> AppError {
    AppError::General(KEYCHAIN_UNAVAILABLE_ERROR.to_string())
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum KeychainOperation {
    Read,
    Write,
    Delete,
}

#[cfg(test)]
fn injected_failures(
) -> &'static Mutex<std::collections::HashMap<(KeychainOperation, String), usize>> {
    static FAILURES: OnceLock<
        Mutex<std::collections::HashMap<(KeychainOperation, String), usize>>,
    > = OnceLock::new();
    FAILURES.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

#[cfg(test)]
pub(super) fn inject_keychain_failure(
    operation: KeychainOperation,
    account_id: &str,
    attempts: usize,
) {
    let mut failures = injected_failures()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    failures.insert((operation, account_id.to_string()), attempts);
}

#[cfg(test)]
fn consume_injected_failure(operation: KeychainOperation, account_id: &str) -> bool {
    let mut failures = injected_failures()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let key = (operation, account_id.to_string());
    let Some(remaining) = failures.get_mut(&key) else {
        return false;
    };
    if *remaining == 0 {
        failures.remove(&key);
        return false;
    }
    *remaining -= 1;
    if *remaining == 0 {
        failures.remove(&key);
    }
    true
}

pub(super) fn keyring_username(account_id: &str) -> String {
    format!("{KEYRING_ACCOUNT_PREFIX}{account_id}")
}

pub(super) fn new_credential_ref(account_id: &str) -> String {
    format!(
        "{KEYRING_ACCOUNT_PREFIX}{account_id}:v:{}",
        uuid::Uuid::new_v4()
    )
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum CredentialRead {
    Absent,
    Bound(String),
    Legacy(String),
    BindingMismatch,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CredentialEnvelope {
    v: u8,
    binding_hash: String,
    password: String,
}

fn encode_credential(binding: &str, password: &str) -> AppResult<String> {
    let encoded = serde_json::to_string(&CredentialEnvelope {
        v: 1,
        binding_hash: binding.to_string(),
        password: password.to_string(),
    })?;
    Ok(format!("{CREDENTIAL_ENVELOPE_PREFIX}{encoded}"))
}

fn decode_credential(stored: String, expected_binding: &str) -> CredentialRead {
    let Some(encoded) = stored.strip_prefix(CREDENTIAL_ENVELOPE_PREFIX) else {
        if stored.is_empty() || stored.starts_with("calltrix-credential:") {
            return CredentialRead::BindingMismatch;
        }
        return CredentialRead::Legacy(stored);
    };
    let Ok(envelope) = serde_json::from_str::<CredentialEnvelope>(encoded) else {
        return CredentialRead::BindingMismatch;
    };
    if envelope.v != 1 || envelope.password.is_empty() || envelope.binding_hash != expected_binding
    {
        CredentialRead::BindingMismatch
    } else {
        CredentialRead::Bound(envelope.password)
    }
}

#[cfg(not(test))]
fn keyring_entry(username: &str) -> AppResult<keyring::Entry> {
    keyring::Entry::new(crate::profile::keyring_service(KEYRING_SERVICE), username)
        .map_err(|_| keychain_unavailable())
}

#[cfg(test)]
fn test_passwords() -> &'static Mutex<std::collections::HashMap<String, String>> {
    static PASSWORDS: OnceLock<Mutex<std::collections::HashMap<String, String>>> = OnceLock::new();
    PASSWORDS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn save_raw_credential(username: &str, account_id: &str, value: &str) -> AppResult<()> {
    #[cfg(not(test))]
    let _ = account_id;
    #[cfg(test)]
    if consume_injected_failure(KeychainOperation::Write, account_id) {
        return Err(keychain_unavailable());
    }
    #[cfg(test)]
    {
        test_passwords()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(username.to_string(), value.to_string());
        Ok(())
    }
    #[cfg(not(test))]
    {
        let entry = keyring_entry(username)?;
        entry.set_password(value).map_err(|error| {
            let _ = error;
            keychain_unavailable()
        })
    }
}

#[cfg(test)]
pub(super) fn save_legacy_password_for_test(account_id: &str, password: &str) -> AppResult<()> {
    save_raw_credential(&keyring_username(account_id), account_id, password)
}

fn load_raw_credential(username: &str, account_id: &str) -> AppResult<Option<String>> {
    #[cfg(not(test))]
    let _ = account_id;
    #[cfg(test)]
    if consume_injected_failure(KeychainOperation::Read, account_id) {
        return Err(keychain_unavailable());
    }
    #[cfg(test)]
    {
        Ok(test_passwords()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(username)
            .cloned())
    }
    #[cfg(not(test))]
    {
        let entry = keyring_entry(username)?;
        match entry.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => {
                let _ = error;
                Err(keychain_unavailable())
            }
        }
    }
}

fn delete_raw_credential(username: &str, account_id: &str) -> AppResult<()> {
    #[cfg(not(test))]
    let _ = account_id;
    #[cfg(test)]
    if consume_injected_failure(KeychainOperation::Delete, account_id) {
        return Err(keychain_unavailable());
    }
    #[cfg(test)]
    {
        test_passwords()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(username);
        Ok(())
    }
    #[cfg(not(test))]
    {
        let entry = keyring_entry(username)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => {
                let _ = error;
                Err(keychain_unavailable())
            }
        }
    }
}

pub(super) fn delete_password_from_keyring_with_retry(account_id: &str) -> AppResult<()> {
    delete_username_with_retry(&keyring_username(account_id), account_id)
}

pub(super) fn delete_credential_ref_with_retry(
    credential_ref: &str,
    account_id: &str,
) -> AppResult<()> {
    delete_username_with_retry(credential_ref, account_id)
}

fn delete_username_with_retry(username: &str, account_id: &str) -> AppResult<()> {
    let max_attempts = 3;
    for attempt in 1..=max_attempts {
        match delete_raw_credential(username, account_id) {
            Ok(()) => return Ok(()),
            Err(error) if attempt < max_attempts => {
                warn!(
                    "[settings] Keychain delete retry {}/{} for account {}",
                    attempt,
                    max_attempts,
                    redact_account_id(account_id)
                );
                std::thread::sleep(std::time::Duration::from_millis(120));
                let _ = error;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub(super) fn save_credential_ref_with_retry(
    credential_ref: &str,
    account_id: &str,
    binding: &str,
    password: &str,
) -> AppResult<()> {
    let encoded = encode_credential(binding, password)?;
    save_username_with_retry(credential_ref, account_id, &encoded)
}

fn save_username_with_retry(username: &str, account_id: &str, value: &str) -> AppResult<()> {
    let max_attempts = 3;
    for attempt in 1..=max_attempts {
        match save_raw_credential(username, account_id, value) {
            Ok(()) => return Ok(()),
            Err(err) if attempt < max_attempts => {
                warn!(
                    "[settings] Keychain write retry {}/{} for account {}",
                    attempt,
                    max_attempts,
                    redact_account_id(account_id)
                );
                std::thread::sleep(std::time::Duration::from_millis(120));
                let _ = err;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

pub(super) fn load_password_from_keyring_with_retry(
    account_id: &str,
    binding: &str,
) -> AppResult<CredentialRead> {
    load_username_with_retry(&keyring_username(account_id), account_id).map(|value| {
        value.map_or(CredentialRead::Absent, |value| {
            decode_credential(value, binding)
        })
    })
}

pub(super) fn load_credential_ref_with_retry(
    credential_ref: &str,
    account_id: &str,
    binding: &str,
) -> AppResult<CredentialRead> {
    load_username_with_retry(credential_ref, account_id).map(|value| {
        value.map_or(CredentialRead::Absent, |value| {
            decode_credential(value, binding)
        })
    })
}

fn load_username_with_retry(username: &str, account_id: &str) -> AppResult<Option<String>> {
    let max_attempts = 3;
    for attempt in 1..=max_attempts {
        match load_raw_credential(username, account_id) {
            Ok(value) => return Ok(value),
            Err(err) if attempt < max_attempts => {
                warn!(
                    "[settings] Keychain read retry {}/{} for account {}",
                    attempt,
                    max_attempts,
                    redact_account_id(account_id)
                );
                std::thread::sleep(std::time::Duration::from_millis(120));
                let _ = err;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

pub(super) fn redact_account_id(account_id: &str) -> String {
    if account_id.is_empty() {
        "unknown".to_string()
    } else {
        "redacted".to_string()
    }
}

pub(super) fn append_keychain_recovery_note(log_path: &Path, stage: KeychainRecoveryStage) {
    let parent = log_path.parent().map(Path::to_path_buf);
    if let Some(dir) = parent {
        if let Err(e) = std::fs::create_dir_all(dir) {
            warn!("[settings] Failed to create recovery log directory: {}", e);
            return;
        }
    }

    let event = serde_json::json!({
        "timestamp": crate::timestamps::now(),
        "type": "keychain_recovery",
        "stage": stage.as_str(),
        "errorCode": "credential_store_unavailable",
        "action": "retry_or_reenter_credentials"
    });

    let line = format!("{}\n", event);
    let _guard = recovery_log_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !sanitize_recovery_file(log_path)
        || !sanitize_recovery_file(&recovery_log_backup_path(log_path))
    {
        warn!("[settings] Recovery log append blocked by unsafe retained data");
        return;
    }
    if should_rotate_recovery_log(log_path, line.len() as u64) && !rotate_recovery_log(log_path) {
        return;
    }

    match super::persistence::open_private_append(log_path) {
        Ok(mut file) => {
            if let Err(e) = file.write_all(line.as_bytes()) {
                warn!("[settings] Failed to write keychain recovery note: {}", e);
            }
        }
        Err(e) => {
            warn!("[settings] Failed to open keychain recovery log: {}", e);
        }
    }
}

pub(super) fn prepare_keychain_recovery_log(log_path: &Path) -> bool {
    let _guard = recovery_log_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    sanitize_recovery_file(log_path) && sanitize_recovery_file(&recovery_log_backup_path(log_path))
}

fn sanitize_recovery_file(path: &Path) -> bool {
    if !path.exists() || recovery_file_is_safe(path) {
        return super::persistence::harden_private_file(path).is_ok();
    }
    if let Err(error) = std::fs::remove_file(path) {
        warn!("[settings] Failed to prune unsafe keychain recovery log: {error}");
        false
    } else {
        true
    }
}

fn recovery_file_is_safe(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if metadata.len() > KEYCHAIN_RECOVERY_MAX_BYTES {
        return false;
    }
    let Ok(contents) = std::fs::read_to_string(path) else {
        return false;
    };
    contents.lines().all(|line| {
        if line.trim().is_empty() {
            return true;
        }
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
            return false;
        };
        let Some(object) = event.as_object() else {
            return false;
        };
        object.len() == 5
            && object.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "timestamp" | "type" | "stage" | "errorCode" | "action"
                )
            })
            && event.get("type").and_then(|value| value.as_str()) == Some("keychain_recovery")
            && event.get("errorCode").and_then(|value| value.as_str())
                == Some("credential_store_unavailable")
            && event.get("action").and_then(|value| value.as_str())
                == Some("retry_or_reenter_credentials")
            && event
                .get("stage")
                .and_then(|value| value.as_str())
                .is_some_and(valid_recovery_stage)
            && event
                .get("timestamp")
                .and_then(|value| value.as_str())
                .is_some_and(|timestamp| {
                    timestamp.len() <= 64 && crate::timestamps::parse_utc(timestamp).is_some()
                })
    })
}

fn valid_recovery_stage(stage: &str) -> bool {
    matches!(stage, "startup_read" | "retry_read")
}

fn recovery_log_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn should_rotate_recovery_log(log_path: &Path, next_line_bytes: u64) -> bool {
    std::fs::metadata(log_path)
        .map(|metadata| {
            metadata.len().saturating_add(next_line_bytes) > KEYCHAIN_RECOVERY_MAX_BYTES
        })
        .unwrap_or(false)
}

fn recovery_log_backup_path(log_path: &Path) -> std::path::PathBuf {
    let backup_name = log_path
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| format!("{name}.1"))
        .unwrap_or_else(|| "keychain_recovery.log.1".to_string());
    log_path.with_file_name(backup_name)
}

fn rotate_recovery_log(log_path: &Path) -> bool {
    let backup_path = recovery_log_backup_path(log_path);
    if backup_path.exists() {
        if let Err(error) = std::fs::remove_file(&backup_path) {
            warn!("[settings] Failed to prune keychain recovery log backup: {error}");
            return false;
        }
    }
    if let Err(error) = std::fs::rename(log_path, backup_path) {
        warn!("[settings] Failed to rotate keychain recovery log: {error}");
        false
    } else {
        super::persistence::harden_private_file(&recovery_log_backup_path(log_path)).is_ok()
    }
}

// Legacy password decoding (migration-only):
// Older accounts.json entries may contain plaintext or `v1:` obfuscated values.
// New writes never persist passwords to disk; keychain is required.

fn obfuscation_key() -> Vec<u8> {
    let base = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "calltrix".to_string());
    // Stretch to 32 bytes using a simple hash mix
    let mut key = Vec::with_capacity(32);
    let bytes = base.as_bytes();
    let salt: &[u8] = b"Calltrix!SIP@2025";
    for i in 0..32 {
        let b = bytes[i % bytes.len()];
        let s = salt[i % salt.len()];
        key.push(b.wrapping_add(s).wrapping_add(i as u8));
    }
    key
}

pub(super) fn decode_legacy_password_for_migration(stored: &str) -> Option<String> {
    if let Some(b64) = stored.strip_prefix("v1:") {
        if let Some(bytes) = base64_decode(b64) {
            let key = obfuscation_key();
            let decoded: Vec<u8> = bytes
                .iter()
                .enumerate()
                .map(|(i, &b)| b ^ key[i % key.len()])
                .collect();
            if let Ok(s) = String::from_utf8(decoded) {
                return Some(s);
            }
        }
        return None;
    }
    if stored.is_empty() {
        None
    } else {
        Some(stored.to_string())
    }
}

pub(super) fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let data = s.trim_end_matches('=');
    let padding = s.len() - data.len();
    if data.is_empty() || padding > 2 || (padding > 0 && !s.len().is_multiple_of(4)) {
        return None;
    }
    let mut out = Vec::new();
    let decode_char = |c: u8| -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    for chunk in data.as_bytes().chunks(4) {
        let v = chunk
            .iter()
            .map(|&c| decode_char(c))
            .collect::<Option<Vec<_>>>()?;
        if v.len() < 2 {
            return None;
        }
        out.push((v[0] << 2) | (v[1] >> 4));
        if v.len() > 2 {
            out.push((v[1] << 4) | (v[2] >> 2));
        }
        if v.len() > 3 {
            out.push((v[2] << 6) | v[3]);
        }
    }
    Some(out)
}
