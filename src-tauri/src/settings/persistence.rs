use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::error::{AppError, AppResult};
use crate::models::{Account, AppSettings, StartupRecoveryNotice, Transport};

pub(super) const ACCOUNT_STORAGE_MAX_BYTES: u64 = 1024 * 1024;
pub(super) const SETTINGS_STORAGE_MAX_BYTES: u64 = 256 * 1024;
const SETTINGS_QUARANTINE_RETENTION: usize = 3;

#[derive(Clone, Deserialize, Serialize)]
#[serde(try_from = "AccountRecord", into = "AccountRecord")]
pub(super) struct StoredAccount {
    pub(super) account: Account,
    pub(super) credential_ref: Option<String>,
}

// v0.1.0 can parse TCP but refuses to register it. An unknown transport
// would cause it to quarantine the entire file, including unrelated accounts.
// Only the storage format uses this flag. Restore the typed mode before
// credential binding, validation and IPC.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountRecord {
    #[serde(flatten)]
    account: Account,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credential_ref: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    udp_for_small_requests: bool,
}

impl From<StoredAccount> for AccountRecord {
    fn from(stored: StoredAccount) -> Self {
        let mut account = stored.account;
        let udp_for_small_requests = account.transport == Transport::UdpTcp;
        if udp_for_small_requests {
            account.transport = Transport::Tcp;
        }
        Self {
            account,
            credential_ref: stored.credential_ref,
            udp_for_small_requests,
        }
    }
}

impl TryFrom<AccountRecord> for StoredAccount {
    type Error = &'static str;

    fn try_from(record: AccountRecord) -> Result<Self, Self::Error> {
        let mut account = record.account;
        if record.udp_for_small_requests {
            if account.transport != Transport::Tcp {
                return Err("Invalid mixed SIP transport");
            }
            account.transport = Transport::UdpTcp;
        }
        Ok(Self {
            account,
            credential_ref: record.credential_ref,
        })
    }
}

pub(super) fn startup_recovery_notice(
    kind: &str,
    severity: &str,
    message: &str,
    action: &str,
) -> StartupRecoveryNotice {
    StartupRecoveryNotice {
        kind: kind.to_string(),
        severity: severity.to_string(),
        message: message.to_string(),
        action: action.to_string(),
    }
}

fn backup_corrupted_json(path: &Path, kind: &str) -> Option<PathBuf> {
    if !path.exists() {
        return None;
    }
    let ts = jiff::Timestamp::now().strftime("%Y%m%d%H%M%S");
    let backup_name = format!("{}.corrupt-{}.bak", kind, ts);
    let backup_path = path.with_file_name(backup_name);
    match std::fs::copy(path, &backup_path) {
        Ok(_) => Some(backup_path),
        Err(e) => {
            warn!("[settings] Failed to backup corrupted {} file: {}", kind, e);
            None
        }
    }
}

pub(super) fn load_json_or_default<T>(path: &Path, kind: &str) -> (T, bool)
where
    T: DeserializeOwned + Default,
{
    if !path.exists() {
        return (T::default(), false);
    }

    let data = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(e) => {
            warn!(
                "[settings] Failed to read {} file: {}. Using defaults.",
                kind, e
            );
            return (T::default(), false);
        }
    };

    match serde_json::from_str::<T>(&data) {
        Ok(parsed) => (parsed, false),
        Err(e) => {
            let backup = backup_corrupted_json(path, kind);
            if backup.is_some() {
                warn!(
                    "[settings] Corrupted {} JSON detected. Backup created. Using defaults.",
                    kind
                );
            } else {
                warn!(
                    "[settings] Corrupted {} JSON detected. Using defaults.",
                    kind
                );
            }
            let _ = e;
            (T::default(), true)
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PrivateQuarantineMetadata {
    version: u8,
    kind: &'static str,
    detected_at: String,
    source_bytes: u64,
    reason: &'static str,
}

pub(super) fn load_settings_json_or_default(path: &Path) -> (AppSettings, bool) {
    purge_legacy_settings_backups(path);
    if !path.exists() {
        return (AppSettings::default(), false);
    }
    let bytes = match read_bounded(path, SETTINGS_STORAGE_MAX_BYTES) {
        Ok(bytes) => bytes,
        Err(BoundedReadError::TooLarge(source_bytes)) => {
            quarantine_settings_storage(path, source_bytes, "size_limit_exceeded_redacted");
            return (AppSettings::default(), true);
        }
        Err(BoundedReadError::Io(error)) => {
            warn!("[settings] Failed to read application settings. Using defaults.");
            let _ = error;
            return (AppSettings::default(), true);
        }
    };
    let source_bytes = bytes.len() as u64;
    let data = match String::from_utf8(bytes) {
        Ok(data) => data,
        Err(_) => {
            quarantine_settings_storage(path, source_bytes, "invalid_encoding_redacted");
            return (AppSettings::default(), true);
        }
    };
    match serde_json::from_str::<AppSettings>(&data) {
        Ok(settings) => {
            if let Err(error) = harden_private_file(path) {
                warn!("[settings] Failed to harden application settings storage");
                let _ = error;
            }
            (settings, false)
        }
        Err(error) => {
            let _ = error;
            quarantine_settings_storage(path, source_bytes, "invalid_json_redacted");
            (AppSettings::default(), true)
        }
    }
}

pub(super) enum AccountStorage {
    Missing,
    // The original was preserved and the user can explicitly re-add accounts.
    Quarantined,
    Committed(Vec<StoredAccount>),
}

pub(super) fn load_accounts_json(path: &Path) -> AppResult<AccountStorage> {
    let recovery_marker = account_recovery_marker(path);
    let Some(file) =
        crate::profile::open_profile_file(path).map_err(|_| account_storage_error())?
    else {
        if recovery_marker.try_exists()? {
            return Ok(AccountStorage::Quarantined);
        }
        return Ok(AccountStorage::Missing);
    };
    harden_private_file(path)?;
    let bytes = match read_bounded_file(file, ACCOUNT_STORAGE_MAX_BYTES) {
        Ok(bytes) => bytes,
        Err(BoundedReadError::TooLarge(source_bytes)) => {
            quarantine_account_storage(path, source_bytes, "size_limit_exceeded_redacted")?;
            return Ok(AccountStorage::Quarantined);
        }
        Err(BoundedReadError::Io(error)) => return Err(error.into()),
    };
    let source_bytes = bytes.len() as u64;
    let data = match String::from_utf8(bytes) {
        Ok(content) => content,
        Err(_) => {
            quarantine_account_storage(path, source_bytes, "invalid_encoding_redacted")?;
            return Ok(AccountStorage::Quarantined);
        }
    };
    match serde_json::from_str::<Vec<StoredAccount>>(&data) {
        Ok(accounts) => {
            if recovery_marker.exists() {
                if let Err(error) = remove_private_file(&recovery_marker) {
                    warn!("[settings] Failed to clear a stale account recovery marker");
                    let _ = error;
                }
            }
            Ok(AccountStorage::Committed(accounts))
        }
        Err(error) => {
            let _ = error;
            quarantine_account_storage(path, source_bytes, "invalid_json_redacted")?;
            Ok(AccountStorage::Quarantined)
        }
    }
}

pub(super) enum BoundedReadError {
    Io(std::io::Error),
    TooLarge(u64),
}

fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, BoundedReadError> {
    let file = std::fs::File::open(path).map_err(BoundedReadError::Io)?;
    read_bounded_file(file, max_bytes)
}

pub(super) fn read_bounded_file(
    file: std::fs::File,
    max_bytes: u64,
) -> Result<Vec<u8>, BoundedReadError> {
    let source_bytes = file.metadata().map_err(BoundedReadError::Io)?.len();
    if source_bytes > max_bytes {
        return Err(BoundedReadError::TooLarge(source_bytes));
    }
    let mut bytes = Vec::with_capacity(source_bytes as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(BoundedReadError::Io)?;
    if bytes.len() as u64 != source_bytes {
        // A partial read can still parse as valid JSON (including an empty
        // list). Never use an unstable snapshot to authorize vault cleanup.
        return Err(BoundedReadError::Io(std::io::Error::other(
            "Storage size changed during read",
        )));
    }
    Ok(bytes)
}

fn quarantine_account_storage(
    path: &Path,
    source_bytes: u64,
    reason: &'static str,
) -> AppResult<()> {
    let metadata = PrivateQuarantineMetadata {
        version: 1,
        kind: "accounts",
        detected_at: crate::timestamps::now(),
        source_bytes,
        reason,
    };
    let timestamp = crate::timestamps::recovery_stamp(jiff::Timestamp::now());
    let quarantine = path.with_file_name(format!("accounts.corrupt-{timestamp}.redacted.json"));
    atomic_write_private(&quarantine, &serde_json::to_vec_pretty(&metadata)?)?;
    let marker = serde_json::json!({
        "version": 1,
        "kind": "accounts",
        "state": "explicit_recovery_required"
    });
    // A restart must see the guard before the active file disappears. Without
    // this guard a retained journal could authorize cleanup against an empty list.
    atomic_write_private(
        &account_recovery_marker(path),
        &serde_json::to_vec_pretty(&marker)?,
    )?;
    preserve_account_file(path, "accounts.json")?;
    warn!("[settings] Unreadable account storage preserved for private recovery.");
    Ok(())
}

fn quarantine_settings_storage(path: &Path, source_bytes: u64, reason: &'static str) {
    let metadata = PrivateQuarantineMetadata {
        version: 1,
        kind: "settings",
        detected_at: crate::timestamps::now(),
        source_bytes,
        reason,
    };
    let timestamp = crate::timestamps::recovery_stamp(jiff::Timestamp::now());
    let quarantine = path.with_file_name(format!("settings.corrupt-{timestamp}.redacted.json"));
    if let Ok(json) = serde_json::to_vec_pretty(&metadata) {
        if let Err(error) = atomic_write_private(&quarantine, &json) {
            warn!("[settings] Failed to write redacted settings quarantine metadata");
            let _ = error;
        } else {
            enforce_quarantine_retention(
                path,
                "settings.corrupt-",
                ".redacted.json",
                SETTINGS_QUARANTINE_RETENTION,
            );
        }
    }
    warn!("[settings] Corrupted settings JSON detected. Sensitive body was not copied.");
}

fn purge_legacy_settings_backups(settings_path: &Path) {
    let Some(parent) = settings_path.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with("settings.corrupt-") && name.ends_with(".bak") {
            if let Err(error) = remove_private_file(&entry.path()) {
                warn!("[settings] Failed to purge a legacy raw settings backup");
                let _ = error;
            }
        }
    }
}

fn enforce_quarantine_retention(source_path: &Path, prefix: &str, suffix: &str, retain: usize) {
    let Some(parent) = source_path.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let mut quarantines: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let file_type = entry.file_type().ok()?;
            if !file_type.is_file() {
                return None;
            }
            let name = entry.file_name();
            let name = name.to_str()?;
            (name.starts_with(prefix) && name.ends_with(suffix)).then(|| entry.path())
        })
        .collect();
    quarantines.sort();
    let remove_count = quarantines.len().saturating_sub(retain);
    for quarantine in quarantines.into_iter().take(remove_count) {
        if let Err(error) = remove_private_file(&quarantine) {
            warn!("[settings] Failed to enforce redacted quarantine retention");
            let _ = error;
        }
    }
}

pub(super) fn account_storage_error() -> AppError {
    AppError::General("SIP account storage requires recovery. Close Calltrix, check profile and credential storage access, then restart.".to_string())
}

// Move the original on the same volume. Never copy a credential-bearing
// body or write into an existing (possibly redirected) recovery directory.
fn preserve_account_file(source: &Path, name: &str) -> AppResult<()> {
    let parent = source.parent().ok_or_else(account_storage_error)?;
    let file = crate::profile::open_profile_file(source)
        .map_err(|_| account_storage_error())?
        .ok_or_else(account_storage_error)?;
    harden_private_file(source)?;
    drop(file);
    let folder = parent.join(format!("account-recovery-{}", uuid::Uuid::new_v4()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir(&folder)?;
    #[cfg(windows)]
    set_private_permissions(&folder)?;
    std::fs::rename(source, folder.join(name))?;
    sync_parent_directory(&folder);
    sync_parent_directory(parent);
    Ok(())
}

pub(super) fn preserve_legacy_account_backups(accounts_path: &Path) -> AppResult<bool> {
    let parent = accounts_path.parent().ok_or_else(account_storage_error)?;
    if !parent.try_exists()? {
        return Ok(false);
    }
    let mut preserved = false;
    for entry in std::fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with("accounts.corrupt-") && name.ends_with(".bak") {
            preserve_account_file(&entry.path(), "legacy.bak")?;
            preserved = true;
        }
    }
    Ok(preserved)
}

fn account_recovery_marker(accounts_path: &Path) -> PathBuf {
    accounts_path.with_file_name("accounts.recovery-required.json")
}

pub(super) fn account_recovery_required(accounts_path: &Path) -> bool {
    account_recovery_marker(accounts_path).exists()
}

pub(super) fn clear_account_recovery_marker(accounts_path: &Path) -> AppResult<()> {
    remove_private_file(&account_recovery_marker(accounts_path))
}

pub(crate) fn atomic_write_private(path: &Path, contents: &[u8]) -> AppResult<()> {
    let parent = path.parent().ok_or_else(|| {
        AppError::General("Private storage path has no parent directory".to_string())
    })?;
    std::fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("private.json");
    let temp_path = parent.join(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> AppResult<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp_path)?;
        set_private_permissions(&temp_path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        replace_file(&temp_path, path)?;
        harden_private_file(path)?;
        sync_parent_directory(parent);
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

pub(crate) fn atomic_create_private(path: &Path, contents: &[u8]) -> AppResult<()> {
    let parent = path.parent().ok_or_else(|| {
        AppError::General("Private storage path has no parent directory".to_string())
    })?;
    std::fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("private.json");
    let temp_path = parent.join(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> AppResult<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp_path)?;
        set_private_permissions(&temp_path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        std::fs::hard_link(&temp_path, path)?;
        harden_private_file(path)?;
        std::fs::remove_file(&temp_path)?;
        sync_parent_directory(parent);
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

pub(super) fn open_private_append(path: &Path) -> AppResult<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    harden_private_file(path)?;
    Ok(file)
}

pub(super) fn remove_private_file(path: &Path) -> AppResult<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                sync_parent_directory(parent);
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn harden_private_file(path: &Path) -> AppResult<()> {
    if path.exists() {
        set_private_permissions(path)?;
    }
    Ok(())
}

#[cfg(unix)]
fn set_private_permissions(path: &Path) -> AppResult<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(windows)]
fn set_private_permissions(path: &Path) -> AppResult<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        SetFileSecurityW, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR,
    };

    struct LocalDescriptor(PSECURITY_DESCRIPTOR);
    impl Drop for LocalDescriptor {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the descriptor was allocated by LocalAlloc inside
                // ConvertStringSecurityDescriptorToSecurityDescriptorW.
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    let sddl: Vec<u16> = "D:P(A;;FA;;;OW)(A;;FA;;;SY)(A;;FA;;;BA)"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: the SDDL and output pointer are valid for the duration of the call.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if converted == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let descriptor = LocalDescriptor(descriptor);
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: the path is NUL-terminated and the descriptor remains live.
    let secured = unsafe {
        SetFileSecurityW(
            path.as_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor.0,
        )
    };
    if secured == 0 {
        Err(std::io::Error::last_os_error().into())
    } else {
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
fn set_private_permissions(_path: &Path) -> AppResult<()> {
    Ok(())
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> AppResult<()> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    #[link(name = "Kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // SAFETY: both buffers are live, NUL-terminated UTF-16 paths.
    let replaced = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if replaced == 0 {
        Err(std::io::Error::last_os_error().into())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> AppResult<()> {
    std::fs::rename(source, destination)?;
    Ok(())
}

#[cfg(unix)]
fn sync_parent_directory(parent: &Path) {
    if let Ok(directory) = std::fs::File::open(parent) {
        let _ = directory.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent_directory(_parent: &Path) {}
