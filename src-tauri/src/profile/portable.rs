//! Windows-only build, with no command-line or environment switch for the profile.
use super::Profile;
use crate::settings::atomic_create_private;
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read},
    path::Path,
};
use uuid::Uuid;

pub(super) const IDENTIFIER: &str = "com.calltrix.app.portable";
const ID_FILE: &str = "portable.id";
const STORAGE_ERROR: &str = "Calltrix Portable cannot use the data folder beside the application. \
Close Calltrix and copy the entire folder to a private, writable local NTFS location. \
Check file permissions and remove any links before retrying.";
const ID_ERROR: &str = "Calltrix Portable cannot identify this data folder. \
Restore the complete folder including portable.id from your backup, or extract a fresh copy elsewhere.";

pub(super) fn prepare(executable: &Path) -> Result<Profile, &'static str> {
    let root = executable
        .parent()
        .filter(|p| p.is_absolute())
        .ok_or(STORAGE_ERROR)?;
    ensure_local(root)?;
    // Resolve each component in order. A junction several levels above the
    // executable can otherwise redirect even a local drive to another volume.
    for directory in root.ancestors().collect::<Vec<_>>().into_iter().rev() {
        check_directory(directory)?;
    }
    let data = root.join("data");
    match fs::create_dir(&data) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => check_directory(&data)?,
        Err(_) => return Err(STORAGE_ERROR),
    }

    let id = profile_id(&data)?;
    // A copied profile can be readable while its new volume cannot support
    // the protected, create-once files used by the credential journal.
    let probe = data.join(format!(".probe-{}", Uuid::new_v4()));
    atomic_create_private(&probe, b"").map_err(|_| STORAGE_ERROR)?;
    fs::remove_file(probe).map_err(|_| STORAGE_ERROR)?;

    // Do not let an access error look like an empty profile to recovery code.
    for name in [
        "settings.json",
        "accounts.json",
        "window-state.json",
        "calltrix.db",
        "calltrix.db-wal",
        "calltrix.db-shm",
        "calltrix.db-journal",
        "account-credential-transaction.json",
        "accounts.recovery-required.json",
        "keychain_recovery.log",
        "keychain_recovery.log.1",
        "runtime-start.json",
        "runtime-complete.json",
    ] {
        let path = data.join(name);
        if let Some(meta) = inspect(&path)? {
            open_regular(&path, &meta)?;
        }
    }
    for name in ["webview", "logs", "logs/diagnostics"] {
        let path = data.join(name);
        if inspect(&path)?.is_some_and(|meta| !meta.is_dir()) {
            return Err(STORAGE_ERROR);
        }
    }
    Ok(Profile {
        root: root.to_path_buf(),
        service: format!("{IDENTIFIER}.{}", id.simple()),
    })
}

fn profile_id(data: &Path) -> Result<Uuid, &'static str> {
    // Another first launch can have a create-new temporary file in the
    // otherwise empty directory, or two links until its commit completes.
    // Retry only this brief initialization phase, never replace an identity.
    for _ in 0..5 {
        if let Ok(id) = initialize_id(data) {
            return Ok(id);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    initialize_id(data)
}

fn initialize_id(data: &Path) -> Result<Uuid, &'static str> {
    let path = data.join(ID_FILE);
    if inspect(&path)?.is_none() {
        // Never adopt another application's data or silently change which
        // vault a pre-existing portable profile belongs to.
        if fs::read_dir(data)
            .map_err(|_| STORAGE_ERROR)?
            .next()
            .is_none()
        {
            let id = Uuid::new_v4();
            atomic_create_private(&path, id.to_string().as_bytes()).map_err(|_| STORAGE_ERROR)?;
            return Ok(id);
        }
    }
    let meta = inspect(&path)?.ok_or(ID_ERROR)?;
    if meta.len() != 36 {
        return Err(ID_ERROR);
    }
    let mut bytes = [0; 36];
    open_regular(&path, &meta)?
        .read_exact(&mut bytes)
        .map_err(|_| STORAGE_ERROR)?;
    let id = Uuid::try_parse_ascii(&bytes).map_err(|_| ID_ERROR)?;
    if id.get_version_num() != 4 || id.get_variant() != uuid::Variant::RFC4122 {
        return Err(ID_ERROR);
    }
    Ok(id)
}

fn inspect(path: &Path) -> Result<Option<Metadata>, &'static str> {
    match fs::symlink_metadata(path) {
        Ok(meta) if redirected(&meta) => Err(STORAGE_ERROR),
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(STORAGE_ERROR),
    }
}

fn check_directory(path: &Path) -> Result<(), &'static str> {
    if inspect(path)?.is_some_and(|meta| meta.is_dir()) {
        Ok(())
    } else {
        Err(STORAGE_ERROR)
    }
}

/// Settings recovery must reject aliases before hardening or moving a file,
/// including legacy backups which are not on the list of active profile files.
pub(crate) fn open_profile_file(path: &Path) -> Result<Option<File>, &'static str> {
    inspect(path)?
        .map(|meta| open_regular(path, &meta))
        .transpose()
}

fn open_regular(path: &Path, meta: &Metadata) -> Result<File, &'static str> {
    if !meta.is_file() || meta.permissions().readonly() {
        return Err(STORAGE_ERROR);
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|_| STORAGE_ERROR)?;
    // Hard links can alias installed data even if no component is a symlink.
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
        // SAFETY: file owns a live handle. A successful call initializes info.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0
            || unsafe { info.assume_init() }.nNumberOfLinks != 1
        {
            return Err(STORAGE_ERROR);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(STORAGE_ERROR);
        }
    }
    Ok(file)
}

fn redirected(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

#[cfg(windows)]
fn ensure_local(path: &Path) -> Result<(), &'static str> {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(STORAGE_ERROR);
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return Err(STORAGE_ERROR);
    };
    let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: drive is a NUL-terminated drive root. Accept removable and fixed disks.
    match unsafe { GetDriveTypeW(drive.as_ptr()) } {
        2 | 3 => Ok(()),
        _ => Err(STORAGE_ERROR),
    }
}

#[cfg(not(windows))]
fn ensure_local(_: &Path) -> Result<(), &'static str> {
    if cfg!(test) {
        Ok(())
    } else {
        Err("Calltrix Portable requires Windows.")
    }
}

pub(super) fn configure_webview(profile: &Profile) -> Result<(), &'static str> {
    let path = profile.data_directory().join("webview");
    // WebView2 reads this process-local override for every environment,
    // including Notes and popups created after Tauri's initial windows.
    #[cfg(windows)]
    std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &path);
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").as_deref() != Some(path.as_os_str()) {
        return Err(STORAGE_ERROR);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
