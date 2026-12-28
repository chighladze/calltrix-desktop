use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::warn;

use super::persistence::{
    account_recovery_required, account_storage_error, atomic_create_private, atomic_write_private,
    clear_account_recovery_marker, harden_private_file, read_bounded_file, remove_private_file,
    BoundedReadError, StoredAccount, ACCOUNT_STORAGE_MAX_BYTES,
};
use super::{
    append_keychain_recovery_note, delete_credential_ref_with_retry,
    delete_password_from_keyring_with_retry, load_credential_ref_with_retry,
    load_password_from_keyring_with_retry, redact_account_id, save_credential_ref_with_retry,
    CredentialAvailability, CredentialRead, KeychainRecoveryStage, SettingsManager,
};
use crate::error::{AppError, AppResult};
use crate::models::{Account, AccountPayload};

const CREDENTIAL_JOURNAL_VERSION: u8 = 1;
const CREDENTIAL_JOURNAL_MAX_BYTES: u64 = 16 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CredentialTransactionOperation {
    Add,
    Replace,
    Remove,
    MigrateLegacy,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CredentialAccountState {
    AccountAbsent,
    PresentLegacy,
    PresentRef {
        #[serde(rename = "credentialRef")]
        credential_ref: String,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CredentialTransactionPhase {
    CleanupPending,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CredentialTransactionJournal {
    pub(super) version: u8,
    pub(super) transaction_id: String,
    pub(super) account_id: String,
    pub(super) operation: CredentialTransactionOperation,
    pub(super) expected_before: CredentialAccountState,
    pub(super) expected_after: CredentialAccountState,
    pub(super) phase: CredentialTransactionPhase,
}

pub(super) fn credential_binding(account: &Account) -> String {
    use crate::models::{SrtpMode, Transport};
    // Keep the existing binding byte-for-byte for legacy UDP accounts.
    let profile = match (&account.transport, &account.srtp) {
        (Transport::Udp, SrtpMode::Disabled) => "v1",
        (Transport::Tcp, SrtpMode::Disabled) => "v2-tcp-rtp",
        (Transport::UdpTcp, SrtpMode::Disabled) => "v2-udp-tcp-rtp",
        (Transport::Tls, SrtpMode::Required) => "v2-tls-srtp",
        (Transport::Tls, SrtpMode::Disabled) => "v2-tls-rtp",
        _ => "v2-unsupported",
    };
    fingerprint(
        format!(
            "{profile}\0{}\0{}\0{}\0{}\0{}",
            account.server, account.port, account.username, account.domain, account.auth_id
        )
        .as_bytes(),
    )
}

fn fingerprint(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    format!("{:x}", digest.finalize())
}

pub(super) fn persist_journal(
    path: &Path,
    journal: &CredentialTransactionJournal,
) -> AppResult<()> {
    if !valid_journal(journal) {
        return Err(AppError::InvalidArgument(
            "Invalid credential transaction journal".to_string(),
        ));
    }
    let contents = serde_json::to_vec_pretty(journal)?;
    if path.try_exists()? {
        return Err(pending_credential_recovery_error());
    }
    match atomic_create_private(path, &contents) {
        Ok(()) => Ok(()),
        Err(AppError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(pending_credential_recovery_error())
        }
        Err(error) => Err(error),
    }
}

pub(super) fn recover_credential_transaction(
    committed: Option<&[StoredAccount]>,
    journal_path: &Path,
) -> AppResult<()> {
    let Some(file) = open_journal(journal_path)? else {
        return Ok(());
    };
    let journal = read_bounded_journal(file)?.and_then(|contents| {
        let value = serde_json::from_slice::<serde_json::Value>(&contents).ok()?;
        if !journal_shape_is_exact(&value) {
            return None;
        }
        // Value collapses duplicate fields. Deserialize from the original
        // bytes so duplicates in either the journal or a reference fail.
        serde_json::from_slice::<CredentialTransactionJournal>(&contents).ok()
    });
    let Some(journal) = journal else {
        quarantine_invalid_journal(journal_path);
        return Ok(());
    };
    if !valid_journal(&journal) {
        quarantine_invalid_journal(journal_path);
        return Ok(());
    }
    // A first Add can be interrupted before accounts.json ever existed.
    // Every other operation requires the actual commit file, even if its
    // committed contents would be an empty array after removing a last account.
    let accounts = match committed {
        Some(rows) => rows,
        None if journal.operation == CredentialTransactionOperation::Add => &[],
        None => return Err(pending_credential_recovery_error()),
    };
    let Some(authoritative_state) = authoritative_credential_state(accounts, &journal.account_id)
    else {
        quarantine_invalid_journal(journal_path);
        return Ok(());
    };
    let obsolete_state = if authoritative_state == journal.expected_after {
        &journal.expected_before
    } else if authoritative_state == journal.expected_before {
        &journal.expected_after
    } else {
        quarantine_invalid_journal(journal_path);
        return Ok(());
    };
    if cleanup_obsolete_state(obsolete_state, &journal.account_id).is_err() {
        return Ok(());
    }
    let _ = remove_private_file(journal_path);
    Ok(())
}

fn pending_credential_recovery_error() -> AppError {
    AppError::General("A credential recovery operation is still pending".to_string())
}

fn open_journal(path: &Path) -> AppResult<Option<std::fs::File>> {
    let file =
        crate::profile::open_profile_file(path).map_err(|_| pending_credential_recovery_error())?;
    if file.is_some() {
        harden_private_file(path)?;
    }
    Ok(file)
}

// Only invalid content may be quarantined. Access errors and short reads
// preserve the journal and block further writes until a safe restart.
fn read_bounded_journal(file: std::fs::File) -> AppResult<Option<Vec<u8>>> {
    match read_bounded_file(file, CREDENTIAL_JOURNAL_MAX_BYTES) {
        Ok(contents) => Ok(Some(contents)),
        Err(BoundedReadError::TooLarge(_)) => Ok(None),
        Err(BoundedReadError::Io(error)) => Err(error.into()),
    }
}

fn journal_shape_is_exact(value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    object.len() == 7
        && object.keys().all(|key| {
            matches!(
                key.as_str(),
                "version"
                    | "transactionId"
                    | "accountId"
                    | "operation"
                    | "expectedBefore"
                    | "expectedAfter"
                    | "phase"
            )
        })
        && object
            .get("expectedBefore")
            .is_some_and(credential_state_shape_is_exact)
        && object
            .get("expectedAfter")
            .is_some_and(credential_state_shape_is_exact)
}

fn credential_state_shape_is_exact(value: &serde_json::Value) -> bool {
    if value
        .as_str()
        .is_some_and(|state| matches!(state, "account_absent" | "present_legacy"))
    {
        return true;
    }
    let Some(object) = value.as_object() else {
        return false;
    };
    if object.len() != 1 {
        return false;
    }
    let Some(reference) = object.get("present_ref") else {
        return false;
    };
    let Some(reference) = reference.as_object() else {
        return false;
    };
    reference.len() == 1
        && reference
            .get("credentialRef")
            .is_some_and(serde_json::Value::is_string)
}

fn valid_journal(journal: &CredentialTransactionJournal) -> bool {
    if journal.version != CREDENTIAL_JOURNAL_VERSION
        || uuid::Uuid::parse_str(&journal.transaction_id).is_err()
        || !valid_journal_token(&journal.account_id, 128)
        || journal.expected_before == journal.expected_after
        // Windows treats case variants as the same vault target. An update
        // must never qualify its authoritative credential for cleanup.
        || matches!(
            (&journal.expected_before, &journal.expected_after),
            (
                CredentialAccountState::PresentRef { credential_ref: old },
                CredentialAccountState::PresentRef { credential_ref: new }
            ) if old.eq_ignore_ascii_case(new)
        )
        || !valid_credential_state(&journal.expected_before, &journal.account_id)
        || !valid_credential_state(&journal.expected_after, &journal.account_id)
    {
        return false;
    }
    matches!(
        (
            journal.operation,
            &journal.expected_before,
            &journal.expected_after
        ),
        (
            CredentialTransactionOperation::Add,
            CredentialAccountState::AccountAbsent,
            CredentialAccountState::PresentRef { .. }
        ) | (
            CredentialTransactionOperation::Replace,
            CredentialAccountState::PresentLegacy | CredentialAccountState::PresentRef { .. },
            CredentialAccountState::PresentRef { .. }
        ) | (
            CredentialTransactionOperation::Remove,
            CredentialAccountState::PresentLegacy | CredentialAccountState::PresentRef { .. },
            CredentialAccountState::AccountAbsent
        ) | (
            CredentialTransactionOperation::MigrateLegacy,
            CredentialAccountState::PresentLegacy,
            CredentialAccountState::PresentRef { .. }
        )
    )
}

fn valid_credential_state(state: &CredentialAccountState, account_id: &str) -> bool {
    match state {
        CredentialAccountState::AccountAbsent | CredentialAccountState::PresentLegacy => true,
        CredentialAccountState::PresentRef { credential_ref } => {
            valid_credential_ref(Some(credential_ref), account_id)
        }
    }
}

fn authoritative_credential_state(
    accounts: &[StoredAccount],
    account_id: &str,
) -> Option<CredentialAccountState> {
    let mut matches = accounts
        .iter()
        .filter(|stored| stored.account.id.eq_ignore_ascii_case(account_id));
    let state = match matches.next() {
        None => CredentialAccountState::AccountAbsent,
        Some(stored) if stored.account.id != account_id => return None,
        Some(stored) => match &stored.credential_ref {
            Some(credential_ref) => CredentialAccountState::PresentRef {
                credential_ref: credential_ref.clone(),
            },
            None => CredentialAccountState::PresentLegacy,
        },
    };
    matches.next().is_none().then_some(state)
}

fn cleanup_obsolete_state(state: &CredentialAccountState, account_id: &str) -> AppResult<()> {
    match state {
        CredentialAccountState::AccountAbsent => Ok(()),
        CredentialAccountState::PresentLegacy => {
            delete_password_from_keyring_with_retry(account_id)
        }
        CredentialAccountState::PresentRef { credential_ref } => {
            delete_credential_ref_with_retry(credential_ref, account_id)
        }
    }
}

fn valid_credential_ref(reference: Option<&str>, account_id: &str) -> bool {
    reference.is_none_or(|reference| {
        let prefix = format!("{0}{account_id}:v:", super::KEYRING_ACCOUNT_PREFIX);
        reference
            .strip_prefix(&prefix)
            .is_some_and(|suffix| suffix.len() == 36 && uuid::Uuid::parse_str(suffix).is_ok())
    })
}

fn valid_journal_token(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

fn quarantine_invalid_journal(path: &Path) {
    let quarantine = path.with_file_name("account-credential-transaction.invalid.redacted.json");
    let metadata = serde_json::json!({
        "version": 1,
        "kind": "credential_transaction",
        "reason": "invalid_redacted"
    });
    if let Ok(contents) = serde_json::to_vec_pretty(&metadata) {
        if atomic_write_private(&quarantine, &contents).is_ok() {
            let _ = remove_private_file(path);
        }
    }
}

fn permits_legacy_secret(account: &Account) -> bool {
    account.transport == crate::models::Transport::Udp
        && account.srtp == crate::models::SrtpMode::Disabled
}

pub(super) fn load_account_credential(
    account: &Account,
    credential_ref: Option<&str>,
    binding: &str,
) -> AppResult<CredentialRead> {
    match credential_ref {
        Some(reference) if valid_credential_ref(Some(reference), &account.id) => {
            match load_credential_ref_with_retry(reference, &account.id, binding)? {
                CredentialRead::Absent | CredentialRead::Legacy(_) => {
                    Ok(CredentialRead::BindingMismatch)
                }
                value => Ok(value),
            }
        }
        Some(_) => Ok(CredentialRead::BindingMismatch),
        None => match load_password_from_keyring_with_retry(&account.id, binding)? {
            CredentialRead::Legacy(_) if !permits_legacy_secret(account) => {
                Ok(CredentialRead::BindingMismatch)
            }
            value => Ok(value),
        },
    }
}

/// A metadata write strips passwords for *every* row. Before the first such
/// write, all disk secrets need a durable, recoverable slot. Only populate a
/// vacant legacy slot, using its existing identity and a bound envelope. On a
/// retry an identical slot is harmless. A conflict never authorizes replacement.
pub(super) fn prepare_credentials(
    accounts: &mut [StoredAccount],
    accounts_path: &Path,
    journal_path: &Path,
) -> AppResult<HashSet<String>> {
    let mut identities = HashSet::new();
    for stored in accounts.iter() {
        let id = &stored.account.id;
        // Windows credential names are case-insensitive. Reject an ambiguous
        // commit point before the journal or keychain can act on any account.
        if !valid_journal_token(id, 128) || !identities.insert(id.to_ascii_lowercase()) {
            return Err(account_storage_error());
        }
    }
    recover_credential_transaction(Some(accounts), journal_path)?;
    if accounts.iter().any(|row| !row.account.password.is_empty()) {
        if journal_path.try_exists()? {
            return Err(pending_credential_recovery_error());
        }
        for stored in accounts
            .iter_mut()
            .filter(|row| !row.account.password.is_empty())
        {
            let account = &mut stored.account;
            let binding = credential_binding(account);
            let reference = stored.credential_ref.as_deref();
            let mut read = load_account_credential(account, reference, &binding)?;
            // The old v1 format depends on the Windows user. Even valid UTF-8
            // can decode to a different password after moving a profile. Only
            // a pre-existing identity-bound vault value can confirm it.
            if account.password.starts_with("v1:") && !matches!(read, CredentialRead::Bound(_)) {
                return Err(account_storage_error());
            }
            let password = super::keychain::decode_legacy_password_for_migration(&account.password)
                .filter(|value| !value.is_empty())
                .ok_or_else(account_storage_error)?;
            if matches!(read, CredentialRead::Absent)
                && reference.is_none()
                && permits_legacy_secret(account)
            {
                let slot = super::keychain::keyring_username(&account.id);
                save_credential_ref_with_retry(&slot, &account.id, &binding, &password)?;
                read = load_account_credential(account, reference, &binding)?;
            }
            match read {
                CredentialRead::Bound(value) | CredentialRead::Legacy(value)
                    if value == password => {}
                _ => return Err(account_storage_error()),
            }
            account.password.clear();
            account.has_password = true;
        }
        // If any slot failed, the original file is still authoritative
        // and no mutation can run in this process. Once this write succeeds,
        // the standard per-account journal can migrate slots independently.
        persist_stored_accounts(accounts_path, accounts)?;
    }
    Ok(migrate_legacy_credential_refs(
        accounts,
        accounts_path,
        journal_path,
    ))
}

fn migrate_legacy_credential_refs(
    accounts: &mut [StoredAccount],
    accounts_path: &Path,
    journal_path: &Path,
) -> HashSet<String> {
    let mut unavailable = HashSet::new();
    if journal_path.exists() {
        return unavailable;
    }
    for index in 0..accounts.len() {
        if journal_path.exists() {
            break;
        }
        if accounts[index].credential_ref.is_some() {
            continue;
        }
        let account = accounts[index].account.clone();
        let binding = credential_binding(&account);
        let password = match load_account_credential(&account, None, &binding) {
            Ok(CredentialRead::Legacy(password) | CredentialRead::Bound(password)) => password,
            Ok(CredentialRead::Absent) => continue,
            Ok(CredentialRead::BindingMismatch) | Err(_) => {
                unavailable.insert(account.id);
                continue;
            }
        };
        let new_ref = super::keychain::new_credential_ref(&account.id);
        let journal = CredentialTransactionJournal {
            version: CREDENTIAL_JOURNAL_VERSION,
            transaction_id: uuid::Uuid::new_v4().to_string(),
            account_id: account.id.clone(),
            operation: CredentialTransactionOperation::MigrateLegacy,
            expected_before: CredentialAccountState::PresentLegacy,
            expected_after: CredentialAccountState::PresentRef {
                credential_ref: new_ref.clone(),
            },
            phase: CredentialTransactionPhase::CleanupPending,
        };
        if persist_journal(journal_path, &journal).is_err()
            || save_credential_ref_with_retry(&new_ref, &account.id, &binding, &password).is_err()
        {
            unavailable.insert(account.id);
            break;
        }
        accounts[index].credential_ref = Some(new_ref);
        if persist_stored_accounts(accounts_path, accounts).is_err() {
            accounts[index].credential_ref = None;
            unavailable.insert(account.id);
            break;
        }
        if delete_password_from_keyring_with_retry(&account.id).is_ok() {
            let _ = remove_private_file(journal_path);
        } else {
            break;
        }
    }
    unavailable
}

fn persist_stored_accounts(path: &Path, accounts: &[StoredAccount]) -> AppResult<()> {
    let sanitized: Vec<StoredAccount> = accounts
        .iter()
        .cloned()
        .map(|mut stored| {
            stored.account.password.clear();
            stored
        })
        .collect();
    let contents = serde_json::to_vec_pretty(&sanitized)?;
    if contents.len() as u64 > ACCOUNT_STORAGE_MAX_BYTES {
        return Err(AppError::General(
            "SIP account storage limit exceeded".to_string(),
        ));
    }
    atomic_write_private(path, &contents)?;
    if let Err(error) = clear_account_recovery_marker(path) {
        warn!("[settings] Failed to clear a stale account recovery marker");
        let _ = error;
    }
    Ok(())
}

fn account_with_password_presence(mut account: Account) -> Account {
    account.has_password = !account.password.is_empty();
    account
}

enum CredentialMutation<'a> {
    Preserve,
    Replace { binding: String, password: &'a str },
    Remove,
}

impl SettingsManager {
    // ─── Accounts ─────────────────────────────────────────

    pub fn get_accounts(&self) -> Vec<Account> {
        self.accounts
            .read()
            .iter()
            .cloned()
            .map(account_with_password_presence)
            .collect()
    }

    pub fn add_account(&self, mut payload: AccountPayload) -> AppResult<Account> {
        crate::sip::validation::normalize_account_payload(&mut payload)
            .map_err(AppError::General)?;
        crate::sip::validation::validate_account_payload(&payload).map_err(AppError::General)?;
        let password = payload.password.unwrap_or_default();
        let account = Account {
            id: uuid::Uuid::new_v4().to_string(),
            label: payload.label,
            server: payload.server,
            port: payload.port,
            username: payload.username,
            domain: payload.domain,
            auth_id: payload.auth_id,
            password: password.clone(),
            has_password: !password.is_empty(),
            display_name: payload.display_name,
            dialing_prefix: payload.dialing_prefix,
            proxy: payload.proxy,
            transport: payload.transport,
            srtp: payload.srtp,
            ice_enabled: payload.ice_enabled,
            stun_server: payload.stun_server,
            keep_alive: payload.keep_alive,
            register_refresh: payload.register_refresh,
            publish_presence: payload.publish_presence,
            enabled: payload.enabled,
            registration_status: None,
        };
        let mut accs = self.accounts.write();
        let mut next_accounts = accs.clone();
        next_accounts.push(account.clone());
        let mutation = if password.is_empty() {
            CredentialMutation::Preserve
        } else {
            CredentialMutation::Replace {
                binding: credential_binding(&account),
                password: &password,
            }
        };
        let next_refs = self.commit_account_records(&next_accounts, &account.id, mutation)?;
        *accs = next_accounts;
        *self.credential_refs.write() = next_refs;
        self.credential_availability.write().insert(
            account.id.clone(),
            if password.is_empty() {
                CredentialAvailability::Absent
            } else {
                CredentialAvailability::Present
            },
        );
        Ok(account)
    }

    pub fn update_account(&self, id: &str, mut payload: AccountPayload) -> AppResult<()> {
        crate::sip::validation::normalize_account_payload(&mut payload)
            .map_err(AppError::General)?;
        crate::sip::validation::validate_account_payload(&payload).map_err(AppError::General)?;
        let replacement_password_supplied = payload
            .password
            .as_deref()
            .is_some_and(|password| !password.is_empty());
        let mut accs = self.accounts.write();
        let mut next_accounts = accs.clone();
        let mut previous_account = next_accounts
            .iter()
            .find(|account| account.id == id)
            .cloned()
            .ok_or_else(|| crate::error::AppError::NotFound("Account not found".to_string()))?;

        let authentication_binding_changed = previous_account.server != payload.server
            || previous_account.transport != payload.transport
            || previous_account.srtp != payload.srtp
            || previous_account.port != payload.port
            || previous_account.username != payload.username
            || previous_account.domain != payload.domain
            || previous_account.auth_id != payload.auth_id;
        let mut credential_availability = self
            .credential_availability
            .read()
            .get(id)
            .copied()
            .unwrap_or(CredentialAvailability::Unavailable);
        if credential_availability == CredentialAvailability::Unavailable
            && authentication_binding_changed
            && !replacement_password_supplied
        {
            credential_availability =
                self.resolve_credential_availability(&mut previous_account)?;
            if let Some(account) = next_accounts.iter_mut().find(|account| account.id == id) {
                account.password = previous_account.password.clone();
                account.has_password = credential_availability == CredentialAvailability::Present;
            }
        }
        if authentication_binding_changed
            && credential_availability != CredentialAvailability::Absent
            && !replacement_password_supplied
        {
            return Err(AppError::General(
                "SIP password must be re-entered when changing the registrar or authentication identity"
                    .to_string(),
            ));
        }

        if let Some(acc) = next_accounts.iter_mut().find(|a| a.id == id) {
            acc.label = payload.label;
            acc.server = payload.server;
            acc.port = payload.port;
            acc.username = payload.username;
            acc.domain = payload.domain;
            acc.auth_id = payload.auth_id;
            if let Some(password) = payload.password.filter(|password| !password.is_empty()) {
                acc.password = password;
            }
            acc.has_password |= !acc.password.is_empty();
            acc.display_name = payload.display_name;
            acc.dialing_prefix = payload.dialing_prefix;
            acc.proxy = payload.proxy;
            acc.transport = payload.transport;
            acc.srtp = payload.srtp;
            acc.ice_enabled = payload.ice_enabled;
            acc.stun_server = payload.stun_server;
            acc.keep_alive = payload.keep_alive;
            acc.register_refresh = payload.register_refresh;
            acc.publish_presence = payload.publish_presence;
            acc.enabled = payload.enabled;
        }

        let next_password = next_accounts
            .iter()
            .find(|account| account.id == id)
            .map(|account| account.password.clone())
            .unwrap_or_default();
        let mutation = if replacement_password_supplied {
            let next_account = next_accounts
                .iter()
                .find(|account| account.id == id)
                .ok_or_else(|| AppError::NotFound("Account not found".to_string()))?;
            CredentialMutation::Replace {
                binding: credential_binding(next_account),
                password: &next_password,
            }
        } else {
            CredentialMutation::Preserve
        };
        let next_refs = self.commit_account_records(&next_accounts, id, mutation)?;

        *accs = next_accounts;
        *self.credential_refs.write() = next_refs;
        self.credential_availability.write().insert(
            id.to_string(),
            if next_password.is_empty() {
                credential_availability
            } else {
                CredentialAvailability::Present
            },
        );
        Ok(())
    }

    pub fn delete_account(&self, id: &str) -> AppResult<()> {
        let mut accs = self.accounts.write();
        let mut next_accounts = accs.clone();
        next_accounts.retain(|a| a.id != id);
        let next_refs =
            self.commit_account_records(&next_accounts, id, CredentialMutation::Remove)?;
        *accs = next_accounts;
        *self.credential_refs.write() = next_refs;
        self.credential_availability.write().remove(id);
        Ok(())
    }

    pub fn get_account(&self, id: &str) -> Option<Account> {
        self.accounts
            .read()
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .map(account_with_password_presence)
    }

    pub(crate) fn account_for_registration(&self, id: &str) -> AppResult<Option<Account>> {
        let accounts = self.accounts.read();
        let Some(account) = accounts.iter().find(|account| account.id == id) else {
            return Ok(None);
        };
        match self.credential_availability.read().get(id) {
            Some(CredentialAvailability::Absent | CredentialAvailability::Present) => {
                Ok(Some(account_with_password_presence(account.clone())))
            }
            _ => Err(AppError::General(
                "SIP password unavailable. Restart Calltrix or re-enter the password before connecting.".to_string(),
            )),
        }
    }

    fn note_keychain_recovery(&self, stage: KeychainRecoveryStage) {
        append_keychain_recovery_note(&self.keychain_recovery_path, stage);
    }

    fn resolve_credential_availability(
        &self,
        account: &mut Account,
    ) -> AppResult<CredentialAvailability> {
        let binding = credential_binding(account);
        let reference = self
            .credential_refs
            .read()
            .get(&account.id)
            .cloned()
            .flatten();
        match load_account_credential(account, reference.as_deref(), &binding)? {
            CredentialRead::Bound(password) | CredentialRead::Legacy(password) => {
                account.password = password;
                account.has_password = true;
                Ok(CredentialAvailability::Present)
            }
            CredentialRead::Absent if !account.has_password => {
                account.password.clear();
                Ok(CredentialAvailability::Absent)
            }
            CredentialRead::Absent | CredentialRead::BindingMismatch => {
                warn!(
                    "[settings] Keyring state remains unavailable for account {}",
                    redact_account_id(&account.id)
                );
                self.note_keychain_recovery(KeychainRecoveryStage::RetryRead);
                Err(AppError::General(
                    "OS credential storage is unavailable. Retry the operation.".to_string(),
                ))
            }
        }
    }

    fn persist_accounts(
        &self,
        accounts: &[Account],
        refs: &std::collections::HashMap<String, Option<String>>,
    ) -> AppResult<()> {
        let stored: Vec<StoredAccount> = accounts
            .iter()
            .cloned()
            .map(|account| StoredAccount {
                credential_ref: refs.get(&account.id).cloned().flatten(),
                account,
            })
            .collect();
        persist_stored_accounts(&self.accounts_path, &stored)
    }

    fn commit_account_records(
        &self,
        accounts: &[Account],
        account_id: &str,
        mutation: CredentialMutation<'_>,
    ) -> AppResult<std::collections::HashMap<String, Option<String>>> {
        if self.account_writes_blocked {
            return Err(account_storage_error());
        }
        if self.credential_transaction_path.try_exists()?
            && self.credential_refs.read().is_empty()
            && account_recovery_required(&self.accounts_path)
        {
            if let Some(file) = open_journal(&self.credential_transaction_path)? {
                let _ = read_bounded_journal(file)?;
            }
            quarantine_invalid_journal(&self.credential_transaction_path);
        }
        if self.credential_transaction_path.try_exists()? {
            return Err(pending_credential_recovery_error());
        }
        let mut refs = self.credential_refs.read().clone();
        let expected_before = match refs.get(account_id) {
            None => CredentialAccountState::AccountAbsent,
            Some(None) => CredentialAccountState::PresentLegacy,
            Some(Some(credential_ref)) => CredentialAccountState::PresentRef {
                credential_ref: credential_ref.clone(),
            },
        };
        if matches!(mutation, CredentialMutation::Preserve) {
            refs.entry(account_id.to_string()).or_insert(None);
            self.persist_accounts(accounts, &refs)?;
            return Ok(refs);
        }

        let (operation, new_ref) = match mutation {
            CredentialMutation::Replace { binding, password } => {
                let reference = super::keychain::new_credential_ref(account_id);
                let operation = if expected_before == CredentialAccountState::AccountAbsent {
                    CredentialTransactionOperation::Add
                } else {
                    CredentialTransactionOperation::Replace
                };
                let expected_after = CredentialAccountState::PresentRef {
                    credential_ref: reference.clone(),
                };
                let journal = new_credential_journal(
                    account_id,
                    operation,
                    expected_before.clone(),
                    expected_after.clone(),
                );
                persist_journal(&self.credential_transaction_path, &journal)?;
                save_credential_ref_with_retry(&reference, account_id, &binding, password)?;
                (operation, Some(reference))
            }
            CredentialMutation::Remove => {
                if expected_before == CredentialAccountState::AccountAbsent {
                    return Err(AppError::NotFound("Account not found".to_string()));
                }
                let expected_after = CredentialAccountState::AccountAbsent;
                let journal = new_credential_journal(
                    account_id,
                    CredentialTransactionOperation::Remove,
                    expected_before.clone(),
                    expected_after.clone(),
                );
                persist_journal(&self.credential_transaction_path, &journal)?;
                (CredentialTransactionOperation::Remove, None)
            }
            CredentialMutation::Preserve => {
                return Err(AppError::General(
                    "Invalid credential mutation state".to_string(),
                ));
            }
        };
        match operation {
            CredentialTransactionOperation::Remove => {
                refs.remove(account_id);
            }
            CredentialTransactionOperation::Add
            | CredentialTransactionOperation::Replace
            | CredentialTransactionOperation::MigrateLegacy => {
                refs.insert(account_id.to_string(), new_ref);
            }
        }
        self.persist_accounts(accounts, &refs)?;

        if cleanup_obsolete_state(&expected_before, account_id).is_err() {
            return Ok(refs);
        }
        let _ = remove_private_file(&self.credential_transaction_path);
        Ok(refs)
    }
}

pub(super) fn new_credential_journal(
    account_id: &str,
    operation: CredentialTransactionOperation,
    expected_before: CredentialAccountState,
    expected_after: CredentialAccountState,
) -> CredentialTransactionJournal {
    CredentialTransactionJournal {
        version: CREDENTIAL_JOURNAL_VERSION,
        transaction_id: uuid::Uuid::new_v4().to_string(),
        account_id: account_id.to_string(),
        operation,
        expected_before,
        expected_after,
        phase: CredentialTransactionPhase::CleanupPending,
    }
}
