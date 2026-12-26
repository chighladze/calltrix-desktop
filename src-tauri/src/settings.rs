// Settings persistence via tauri-plugin-store

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tracing::warn;

use crate::error::{AppError, AppResult};
use crate::models::{Account, AppSettings, StartupRecoveryNotice};

mod accounts;
mod keychain;
mod normalization;
mod persistence;

use keychain::{
    append_keychain_recovery_note, delete_credential_ref_with_retry,
    delete_password_from_keyring_with_retry, load_credential_ref_with_retry,
    load_password_from_keyring_with_retry, prepare_keychain_recovery_log, redact_account_id,
    save_credential_ref_with_retry, CredentialRead, KeychainRecoveryStage,
};
#[cfg(test)]
use keychain::{
    base64_decode, inject_keychain_failure, keyring_username, KeychainOperation,
    KEYCHAIN_RECOVERY_MAX_BYTES,
};
use normalization::normalize_app_settings;
pub(crate) use persistence::{atomic_create_private, atomic_write_private};
use persistence::{
    load_accounts_json, load_json_or_default, load_settings_json_or_default,
    startup_recovery_notice, AccountStorage, StoredAccount,
};
#[cfg(not(test))]
const KEYRING_SERVICE: &str = "com.calltrix.app";
#[cfg(test)]
const KEYRING_SERVICE: &str = "com.calltrix.app.tests";
const KEYRING_ACCOUNT_PREFIX: &str = "sip-account:";
const KEYCHAIN_RECOVERY_FILE: &str = "keychain_recovery.log";
const CREDENTIAL_TRANSACTION_FILE: &str = "account-credential-transaction.json";
const WINDOW_STATE_FILE: &str = "window-state.json";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PhysicalWindowPosition {
    x: i32,
    y: i32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct WindowState {
    #[serde(default)]
    notes_position: Option<PhysicalWindowPosition>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CredentialAvailability {
    /// The credential store was read successfully and contains no secret.
    Absent,
    /// A secret was loaded successfully and is available to the runtime.
    Present,
    /// Credential-store state could not be established reliably.
    Unavailable,
}

/// Manages app settings and accounts via in-memory state with JSON file persistence.
pub struct SettingsManager {
    settings: RwLock<AppSettings>,
    accounts: RwLock<Vec<Account>>,
    account_writes_blocked: bool,
    credential_availability: RwLock<HashMap<String, CredentialAvailability>>,
    credential_refs: RwLock<HashMap<String, Option<String>>>,
    window_state: RwLock<WindowState>,
    settings_path: std::path::PathBuf,
    accounts_path: std::path::PathBuf,
    window_state_path: std::path::PathBuf,
    keychain_recovery_path: std::path::PathBuf,
    credential_transaction_path: std::path::PathBuf,
    startup_recovery_notices: RwLock<Vec<StartupRecoveryNotice>>,
}

impl SettingsManager {
    pub fn new(data_dir: &std::path::Path) -> AppResult<Arc<Self>> {
        let settings_path = data_dir.join("settings.json");
        let accounts_path = data_dir.join("accounts.json");
        let window_state_path = data_dir.join(WINDOW_STATE_FILE);
        let keychain_recovery_path = data_dir.join(KEYCHAIN_RECOVERY_FILE);
        let credential_transaction_path = data_dir.join(CREDENTIAL_TRANSACTION_FILE);
        let recovery_log_safe = prepare_keychain_recovery_log(&keychain_recovery_path);
        let mut startup_recovery_notices = Vec::new();
        if !recovery_log_safe {
            startup_recovery_notices.push(startup_recovery_notice(
                "keychain",
                "warning",
                "Unsafe credential recovery diagnostics could not be removed.",
                "Close the app and repair the app-data file permissions before continuing.",
            ));
        }

        let (mut settings, mut should_resave_settings) =
            load_settings_json_or_default(&settings_path);
        if should_resave_settings {
            startup_recovery_notices.push(startup_recovery_notice(
                "settings",
                "warning",
                "Saved settings were unreadable and have been reset.",
                "Review app settings before handling calls.",
            ));
        }
        let (normalized_settings, settings_normalized) = normalize_app_settings(settings);
        settings = normalized_settings;
        should_resave_settings |= settings_normalized;

        let (accounts, account_writes_blocked, credential_availability, credential_refs): (
            Vec<Account>,
            bool,
            HashMap<String, CredentialAvailability>,
            HashMap<String, Option<String>>,
        ) = {
            let loaded = persistence::preserve_legacy_account_backups(&accounts_path)
                .and_then(|preserved| {
                    if preserved {
                        startup_recovery_notices.push(startup_recovery_notice(
                            "accounts",
                            "warning",
                            "Old SIP account backups were moved to private account-recovery folders.",
                            "These files may contain passwords. Keep them private and review them before sharing or moving the profile.",
                        ));
                    }
                    load_accounts_json(&accounts_path)
                })
                .and_then(|records| {
                    let mut raw = match records {
                        AccountStorage::Quarantined => return Ok(None),
                        AccountStorage::Missing => {
                            accounts::recover_credential_transaction(None, &credential_transaction_path)?;
                            return Ok(Some((Vec::new(), HashSet::new())));
                        }
                        AccountStorage::Committed(rows) => rows,
                    };
                    let unavailable = accounts::prepare_credentials(
                        &mut raw,
                        &accounts_path,
                        &credential_transaction_path,
                    )?;
                    Ok(Some((raw, unavailable)))
                });
            // A failed read or interrupted disk migration must never turn a
            // later add/edit into an overwrite of the original account file.
            let (mut raw, forced_unavailable, writes_blocked) = match loaded {
                Ok(Some((accounts, unavailable))) => (accounts, unavailable, false),
                Ok(None) => {
                    startup_recovery_notices.push(startup_recovery_notice(
                        "accounts",
                        "warning",
                        "SIP account storage requires recovery. Preserved originals may contain passwords.",
                        "Keep recovery folders private. Restore a trusted profile while Calltrix is closed or explicitly re-add your accounts.",
                    ));
                    (Vec::new(), HashSet::new(), false)
                }
                Err(_) => {
                    startup_recovery_notices.push(startup_recovery_notice(
                        "accounts",
                        "warning",
                        "SIP accounts are locked. Profile storage or legacy passwords could not be verified.",
                        "Profile files may contain passwords. Keep them private. Close Calltrix, check access and retry with the original user and credential vault. If legacy passwords cannot be verified, re-enter them in a fresh profile.",
                    ));
                    (Vec::new(), HashSet::new(), true)
                }
            };
            let mut migrated = Vec::with_capacity(raw.len());
            let mut availability = HashMap::with_capacity(raw.len());
            let mut refs = HashMap::with_capacity(raw.len());
            let mut keychain_read_failed = false;

            for StoredAccount {
                mut account,
                mut credential_ref,
            } in raw.drain(..)
            {
                let binding = accounts::credential_binding(&account);
                if forced_unavailable.contains(&account.id) {
                    account.password.clear();
                    availability.insert(account.id.clone(), CredentialAvailability::Unavailable);
                    refs.insert(account.id.clone(), credential_ref.take());
                    migrated.push(account);
                    keychain_read_failed = true;
                    continue;
                }
                match accounts::load_account_credential(
                    &account,
                    credential_ref.as_deref(),
                    &binding,
                ) {
                    Ok(CredentialRead::Bound(password)) => {
                        account.password = password;
                        availability.insert(account.id.clone(), CredentialAvailability::Present);
                    }
                    Ok(CredentialRead::Legacy(_) | CredentialRead::BindingMismatch) => {
                        keychain_read_failed = true;
                        account.password.clear();
                        availability
                            .insert(account.id.clone(), CredentialAvailability::Unavailable);
                    }
                    Ok(CredentialRead::Absent) => {
                        account.password.clear();
                        let status = if account.has_password {
                            keychain_read_failed = true;
                            CredentialAvailability::Unavailable
                        } else {
                            CredentialAvailability::Absent
                        };
                        availability.insert(account.id.clone(), status);
                    }
                    Err(e) => {
                        warn!(
                            "[settings] Keyring read failed for account {}",
                            redact_account_id(&account.id)
                        );
                        let _ = e;
                        append_keychain_recovery_note(
                            &keychain_recovery_path,
                            KeychainRecoveryStage::StartupRead,
                        );
                        keychain_read_failed = true;
                        account.password.clear();
                        availability
                            .insert(account.id.clone(), CredentialAvailability::Unavailable);
                    }
                }

                // Internal account metadata records that a password is expected
                // even when its vault slot cannot be read. Public getters report
                // actual availability only on the clones they return.
                account.has_password |= credential_ref.is_some() || !account.password.is_empty();
                refs.insert(account.id.clone(), credential_ref.take());
                migrated.push(account);
            }

            if keychain_read_failed {
                startup_recovery_notices.push(startup_recovery_notice(
                    "keychain",
                    "warning",
                    "One or more SIP passwords could not be loaded from the OS keychain.",
                    "Re-enter credentials before registering affected accounts.",
                ));
            }
            (migrated, writes_blocked, availability, refs)
        };

        let (window_state, should_resave_window_state) =
            load_json_or_default::<WindowState>(&window_state_path, "window-state");

        let mgr = Arc::new(Self {
            settings: RwLock::new(settings),
            accounts: RwLock::new(accounts),
            account_writes_blocked,
            credential_availability: RwLock::new(credential_availability),
            credential_refs: RwLock::new(credential_refs),
            window_state: RwLock::new(window_state),
            settings_path,
            accounts_path,
            window_state_path,
            keychain_recovery_path,
            credential_transaction_path,
            startup_recovery_notices: RwLock::new(startup_recovery_notices),
        });

        if should_resave_settings {
            if let Err(e) = mgr.update_settings(mgr.get_settings()) {
                warn!(
                    "[settings] Failed to persist recovered default settings: {}",
                    e
                );
            }
        }

        if should_resave_window_state && mgr.save_notes_window_position(None).is_err() {
            warn!("[settings] Failed to persist recovered window state");
        }

        Ok(mgr)
    }

    // ─── Settings ─────────────────────────────────────────

    pub fn get_settings(&self) -> AppSettings {
        self.settings.read().clone()
    }

    pub fn get_startup_recovery_notices(&self) -> Vec<StartupRecoveryNotice> {
        self.startup_recovery_notices.read().clone()
    }

    pub fn update_settings(&self, new_settings: AppSettings) -> AppResult<AppSettings> {
        self.update_settings_with(move |settings| {
            *settings = new_settings;
            Ok(())
        })
    }

    /// Atomically mutate, normalize, persist, and publish application settings.
    /// The write guard covers the complete read-modify-write transaction so
    /// internal runtime flows and UI patches cannot overwrite one another.
    pub fn update_settings_with<F>(&self, update: F) -> AppResult<AppSettings>
    where
        F: FnOnce(&mut AppSettings) -> AppResult<()>,
    {
        let mut current = self.settings.write();
        let mut new_settings = current.clone();
        update(&mut new_settings)?;
        let (new_settings, _) = normalize_app_settings(new_settings);
        let json = serde_json::to_vec_pretty(&new_settings)?;
        atomic_write_private(&self.settings_path, &json)?;
        // Publish only settings that were persisted successfully. Callers can
        // safely roll their optimistic UI back when this method returns Err.
        *current = new_settings.clone();
        Ok(new_settings)
    }

    pub fn patch_settings(
        &self,
        patch: serde_json::Map<String, serde_json::Value>,
    ) -> AppResult<AppSettings> {
        if patch.is_empty() {
            return Ok(self.get_settings());
        }

        self.update_settings_with(move |settings| {
            let mut serialized = serde_json::to_value(&*settings)?;
            let object = serialized.as_object_mut().ok_or_else(|| {
                AppError::General("Application settings must serialize as an object".to_string())
            })?;

            for (key, value) in patch {
                let Some(slot) = object.get_mut(&key) else {
                    return Err(AppError::InvalidArgument(format!(
                        "Unknown application setting: {key}"
                    )));
                };
                *slot = value;
            }

            *settings = serde_json::from_value(serialized)?;
            Ok(())
        })
    }

    pub(crate) fn get_notes_window_position(&self) -> Option<(i32, i32)> {
        self.window_state
            .read()
            .notes_position
            .map(|position| (position.x, position.y))
    }

    pub(crate) fn save_notes_window_position(&self, position: Option<(i32, i32)>) -> AppResult<()> {
        let mut current = self.window_state.write();
        let new_state = WindowState {
            notes_position: position.map(|(x, y)| PhysicalWindowPosition { x, y }),
        };
        let json = serde_json::to_string_pretty(&new_state)?;
        std::fs::write(&self.window_state_path, json)?;
        *current = new_state;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
