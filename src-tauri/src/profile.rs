//! Select storage and single-instance identity before creating any windows.
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};
use tauri::Manager;

mod portable;
pub(crate) use portable::open_profile_file;

static PROFILE: OnceLock<Profile> = OnceLock::new();
struct Profile {
    root: PathBuf,
    service: String,
}

impl Profile {
    fn data_directory(&self) -> PathBuf {
        self.root.join("data")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    kind: String,
    id: uuid::Uuid,
}

fn resolve(root: Option<&Path>, debug: bool) -> Result<Option<Profile>, &'static str> {
    if !debug {
        return Ok(None);
    }
    let Some(root) = root else { return Ok(None) };
    if !root.is_absolute() || !root.is_dir() {
        return Err("Development profile must be an existing absolute directory");
    }
    let path = root.join("profile.json");
    let meta =
        std::fs::symlink_metadata(&path).map_err(|_| "Development profile marker is missing")?;
    if !meta.is_file() || meta.len() > 4096 {
        return Err("Invalid development profile marker");
    }
    let bytes = std::fs::read(path).map_err(|_| "Unable to read development profile")?;
    let marker: Marker =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid development profile marker")?;
    if marker.kind != "calltrix-development-v1"
        || marker.id.get_version_num() != 4
        || !root.join("data").is_dir()
    {
        return Err("Invalid development profile identity or data directory");
    }
    let root = root
        .canonicalize()
        .map_err(|_| "Unable to resolve development profile")?;
    let data = root.join("data");
    let data_meta =
        std::fs::symlink_metadata(&data).map_err(|_| "Unable to inspect development data")?;
    if data_meta.file_type().is_symlink()
        || !data
            .canonicalize()
            .map_err(|_| "Unable to resolve development data")?
            .starts_with(&root)
    {
        return Err("Development data must remain inside its profile");
    }
    Ok(Some(Profile {
        root,
        service: format!("com.calltrix.app.development.{}", marker.id.simple()),
    }))
}

fn development_profile() -> Result<Option<Profile>, &'static str> {
    let root = if cfg!(debug_assertions) {
        std::env::var_os("CALLTRIX_DEVELOPMENT_PROFILE").map(PathBuf::from)
    } else {
        None
    };
    resolve(root.as_deref(), cfg!(debug_assertions))
}

pub(crate) fn initialize(context: &mut tauri::Context<tauri::Wry>) -> Result<(), &'static str> {
    // Only the embedded build configuration opts in, never the EXE name,
    // the working directory, or a file adjacent to an installed executable.
    let profile = if context.config().identifier == portable::IDENTIFIER {
        let executable = std::env::current_exe().map_err(|_| "Cannot locate Calltrix Portable.")?;
        let profile = portable::prepare(&executable)?;
        portable::configure_webview(&profile)?;
        Some(profile)
    } else {
        let development = development_profile()?;
        if let Some(profile) = &development {
            for window in &mut context.config_mut().app.windows {
                window.data_directory = Some(profile.root.join("webview"));
            }
        }
        development
    };
    if let Some(profile) = profile {
        context.config_mut().identifier = profile.service.clone();
        PROFILE
            .set(profile)
            .map_err(|_| "Calltrix profile already initialized")?;
    }
    Ok(())
}

pub(crate) fn data_directory(app: &tauri::AppHandle) -> Result<PathBuf, &'static str> {
    match PROFILE.get() {
        Some(profile) => Ok(profile.data_directory()),
        None => app
            .path()
            .app_data_dir()
            .map_err(|_| "Local data directory unavailable"),
    }
}

pub(crate) fn keyring_service(normal: &str) -> &str {
    PROFILE.get().map(|p| p.service.as_str()).unwrap_or(normal)
}

pub(crate) fn report_startup_error(message: &'static str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
        // SAFETY: the two NUL-terminated strings outlive this synchronous
        // dialog. There is no parent window before Tauri starts.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                windows_sys::w!("Calltrix"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    #[cfg(not(windows))]
    eprintln!("{message}");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_ignores_profiles_and_normal_launch_preserves_identity() {
        assert!(resolve(Some(Path::new("missing")), false)
            .unwrap()
            .is_none());
        assert!(resolve(None, true).unwrap().is_none());
        assert_eq!(keyring_service("existing"), "existing");
    }
    #[test]
    fn profile_requires_explicit_marker_and_uses_its_own_credential_namespace() {
        let root = std::env::temp_dir().join(format!("calltrix-profile-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("data")).unwrap();
        assert!(resolve(Some(&root), true).is_err());
        std::fs::write(
            root.join("profile.json"),
            serde_json::to_vec(
                &serde_json::json!({"kind":"calltrix-development-v1","id":uuid::Uuid::new_v4()}),
            )
            .unwrap(),
        )
        .unwrap();
        let profile = resolve(Some(&root), true).unwrap().unwrap();
        assert!(profile.service.starts_with("com.calltrix.app.development."));
        assert_eq!(profile.root, root.canonicalize().unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }
}
