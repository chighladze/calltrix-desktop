use super::{prepare, IDENTIFIER, ID_FILE};
use crate::{
    db::Database,
    models::{AccountPayload, CallRecord, ContactPayload},
    settings::SettingsManager,
};
use std::{fs, path::PathBuf};

struct TestFolder(PathBuf);

impl TestFolder {
    fn new() -> Self {
        let base = std::env::temp_dir();
        #[cfg(unix)]
        let base = base.canonicalize().unwrap();
        let root = base.join(format!("calltrix-move-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn executable(&self) -> PathBuf {
        let folder = self.0.join("Calltrix Portable");
        fs::create_dir(&folder).unwrap();
        let executable = folder.join("Calltrix.exe");
        fs::write(&executable, b"synthetic executable").unwrap();
        executable
    }
}

impl Drop for TestFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn moving_the_closed_app_preserves_settings_contacts_and_history() {
    let temp = TestFolder::new();
    let installed = temp.0.join("installed");
    fs::create_dir(&installed).unwrap();
    let installed_settings = SettingsManager::new(&installed).unwrap();
    let installed_db = Database::open_with_recovery(&installed.join("calltrix.db")).unwrap();

    let exe = temp.executable();
    let profile = prepare(&exe).unwrap();
    let data = profile.data_directory();
    assert_eq!(
        data.canonicalize().unwrap(),
        exe.parent().unwrap().join("data").canonicalize().unwrap()
    );
    let payload: ContactPayload =
        serde_json::from_str(include_str!("../../../../tests/contract/contact.json")).unwrap();
    let record: CallRecord =
        serde_json::from_str(include_str!("../../../../tests/contract/call_record.json")).unwrap();
    let contact_id = {
        let settings = SettingsManager::new(&data).unwrap();
        let mut updated = settings.get_settings();
        updated.always_on_top = !installed_settings.get_settings().always_on_top;
        settings.update_settings(updated).unwrap();
        settings
            .save_notes_window_position(Some((-15, 34)))
            .unwrap();
        let db = Database::open_with_recovery(&data.join("calltrix.db")).unwrap();
        let contact = db.add_contact(&payload).unwrap();
        db.add_call_record(&record).unwrap();
        contact.id
    };

    let moved = temp.0.join("Moved Calltrix");
    fs::rename(exe.parent().unwrap(), &moved).unwrap();
    let reopened = prepare(&moved.join("Calltrix.exe")).unwrap();
    assert_eq!(profile.service, reopened.service);
    let relocated = reopened.data_directory();
    let settings = SettingsManager::new(&relocated).unwrap();
    assert_ne!(
        settings.get_settings().always_on_top,
        installed_settings.get_settings().always_on_top
    );
    assert_eq!(settings.get_notes_window_position(), Some((-15, 34)));
    let db = Database::open_with_recovery(&relocated.join("calltrix.db")).unwrap();
    assert!(!db.recovered_from_corruption());
    let contacts = db.get_contacts().unwrap();
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].id, contact_id);
    assert_eq!(contacts[0].name, payload.name);
    assert!(contacts[0].starred);
    let history = db.get_call_history(None).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, record.id);
    assert_eq!(history[0].call_type, record.call_type);
    assert!(!data.exists());
    assert!(installed_db.get_contacts().unwrap().is_empty());
    assert!(installed_db.get_call_history(None).unwrap().is_empty());
    assert_eq!(
        SettingsManager::new(&installed)
            .unwrap()
            .get_notes_window_position(),
        None
    );
}

#[test]
fn only_the_portable_build_opts_in_and_new_profiles_do_not_share_a_vault() {
    let installed: serde_json::Value =
        serde_json::from_str(include_str!("../../../tauri.conf.json")).unwrap();
    let portable: serde_json::Value =
        serde_json::from_str(include_str!("../../../tauri.portable.conf.json")).unwrap();
    assert_eq!(installed["identifier"], "com.calltrix.app");
    assert_eq!(portable["identifier"], IDENTIFIER);
    assert_eq!(portable["bundle"]["active"], false);

    let first = TestFolder::new();
    let second = TestFolder::new();
    let exe = first.executable();
    let profile = prepare(&exe).unwrap();
    assert!(profile.service.starts_with("com.calltrix.app.portable."));
    assert_eq!(profile.service, prepare(&exe).unwrap().service);
    assert_ne!(
        profile.service,
        prepare(&second.executable()).unwrap().service
    );
    assert!(prepare(std::path::Path::new("Calltrix.exe")).is_err());
}

#[test]
fn concurrent_first_launch_resolves_one_identity() {
    let folder = TestFolder::new();
    let exe = folder.executable();
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    prepare(&exe).unwrap().service
                })
            })
            .collect();
        let services: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        assert!(services.iter().all(|s| s == &services[0]));
    });
}

#[test]
fn existing_data_is_never_adopted_or_rekeyed_when_identity_is_lost() {
    let folder = TestFolder::new();
    let exe = folder.executable();
    let data = exe.parent().unwrap().join("data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("calltrix.db"), b"existing").unwrap();
    assert!(prepare(&exe).is_err());
    assert!(!data.join(ID_FILE).exists());
    fs::write(data.join(ID_FILE), b"bad").unwrap();
    assert!(prepare(&exe).is_err());
    assert_eq!(fs::read(data.join(ID_FILE)).unwrap(), b"bad");
    assert_eq!(fs::read(data.join("calltrix.db")).unwrap(), b"existing");
}

#[test]
fn rejects_redirected_or_unwritable_profile_files() {
    let folder = TestFolder::new();
    let exe = folder.executable();
    let data = prepare(&exe).unwrap().data_directory();
    let linked = folder.0.join("external");
    fs::write(&linked, b"preserve").unwrap();
    let settings = data.join("settings.json");
    fs::hard_link(&linked, &settings).unwrap();
    assert!(prepare(&exe).is_err());
    assert_eq!(fs::read(&linked).unwrap(), b"preserve");
    fs::remove_file(&settings).unwrap();
    fs::write(&settings, b"{}").unwrap();
    let original = fs::metadata(&settings).unwrap().permissions();
    let mut permissions = original.clone();
    permissions.set_readonly(true);
    fs::set_permissions(&settings, permissions).unwrap();
    let result = prepare(&exe);
    fs::set_permissions(&settings, original).unwrap();
    assert!(result.is_err());
    fs::write(data.join("webview"), b"invalid").unwrap();
    assert!(prepare(&exe).is_err());
}

#[cfg(unix)]
#[test]
fn rejects_a_symlink_in_place_of_the_data_directory() {
    let folder = TestFolder::new();
    let exe = folder.executable();
    std::os::unix::fs::symlink(&folder.0, exe.parent().unwrap().join("data")).unwrap();
    assert!(prepare(&exe).is_err());
    assert!(!folder.0.join(ID_FILE).exists());
}

#[cfg(unix)]
#[test]
fn rejects_redirected_ancestors_before_creating_data() {
    let folder = TestFolder::new();
    let exe = folder.executable();
    let redirected = folder.0.join("redirect");
    std::os::unix::fs::symlink(&folder.0, &redirected).unwrap();
    assert!(prepare(&redirected.join("Calltrix Portable/Calltrix.exe")).is_err());
    assert!(!exe.parent().unwrap().join("data").exists());
}

#[test]
fn portable_account_survives_a_missing_vault_entry_and_accepts_reentry() {
    let temp = TestFolder::new();
    let exe = temp.executable();
    let data = prepare(&exe).unwrap().data_directory();
    let path = data.join("accounts.json");
    let mut payload: AccountPayload = serde_json::from_str(include_str!(
        "../../../../tests/contract/account_payload.json"
    ))
    .unwrap();
    let settings = SettingsManager::new(&data).unwrap();
    let secret = uuid::Uuid::new_v4().to_string();
    payload.password = Some(secret.clone());
    let id = settings.add_account(payload.clone()).unwrap().id;
    let saved = fs::read_to_string(&path).unwrap();
    assert!(!saved.contains(&secret));

    // Simulate carrying the files to a Windows user with an empty vault.
    // Deleting this synthetic account clears only its in-memory test keyring slot.
    settings.delete_account(&id).unwrap();
    drop(settings);
    fs::write(&path, saved).unwrap();
    let reopened = SettingsManager::new(&prepare(&exe).unwrap().data_directory()).unwrap();
    let account = reopened.get_account(&id).unwrap();
    assert_eq!(account.label, payload.label);
    assert!(!account.has_password);
    assert!(account.password.is_empty());
    assert!(reopened
        .get_startup_recovery_notices()
        .iter()
        .any(|notice| notice.kind == "keychain"));

    let replacement = uuid::Uuid::new_v4().to_string();
    payload.password = Some(replacement.clone());
    reopened.update_account(&id, payload).unwrap();
    drop(reopened);
    assert!(!fs::read_to_string(path).unwrap().contains(&replacement));
    let restored = SettingsManager::new(&data).unwrap();
    let account = restored.get_account(&id).unwrap();
    assert!(account.has_password);
    assert!(account.password == replacement);
    restored.delete_account(&id).unwrap();
}
