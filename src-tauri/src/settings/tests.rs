use super::*;
use crate::models::{
    AccountPayload, AppSettings, AutoAnswerMode, SrtpMode, Transport, DEFAULT_MICROPHONE_VOLUME,
};
use std::path::{Path, PathBuf};

fn create_temp_test_dir(prefix: &str) -> PathBuf {
    let unique = format!(
        "{}_{}_{}",
        prefix,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time")
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn has_corrupt_backup(dir: &Path, kind: &str) -> bool {
    std::fs::read_dir(dir)
        .expect("read temp dir")
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .any(|name| name.starts_with(&format!("{kind}.corrupt-")) && name.ends_with(".bak"))
}

fn redacted_quarantines(dir: &Path, kind: &str) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("read temp dir")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with(&format!("{kind}.corrupt-"))
                        && name.ends_with(".redacted.json")
                })
        })
        .collect();
    paths.sort();
    paths
}

fn test_account_payload(password: Option<&str>) -> AccountPayload {
    AccountPayload {
        label: "Test account".to_string(),
        server: "sip.example.com".to_string(),
        port: 5060,
        username: "1001".to_string(),
        domain: "example.com".to_string(),
        auth_id: "1001".to_string(),
        password: password.map(str::to_string),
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
fn keyring_namespace_preserves_open_source_identity() {
    assert_eq!(keyring_username("account-1"), "sip-account:account-1");
    assert_eq!(KEYRING_SERVICE, "com.calltrix.app.tests");
}

#[test]
fn legacy_base64_decoder_accepts_padding() {
    assert_eq!(base64_decode("SGVsbG8="), Some(b"Hello".to_vec()));
    for malformed in ["", "=", "AA=A", "AA!!!", "AAAA=", "AA===", "A"] {
        assert!(base64_decode(malformed).is_none());
    }
}

#[test]
fn settings_persist_roundtrip() {
    let dir = create_temp_test_dir("calltrix-settings-roundtrip");
    let manager = SettingsManager::new(&dir).expect("init settings manager");
    let mut updated = manager.get_settings();
    updated.always_on_top = true;
    updated.source_port = 5070;
    updated.rport = false;
    updated.volume_input = 0.37;
    updated.answer_hotkey = "F9".to_string();
    manager
        .update_settings(updated.clone())
        .expect("update settings");

    let loaded = SettingsManager::new(&dir)
        .expect("reload settings manager")
        .get_settings();
    assert_eq!(loaded.always_on_top, updated.always_on_top);
    assert_eq!(loaded.source_port, updated.source_port);
    assert_eq!(loaded.rport, updated.rport);
    assert_eq!(loaded.volume_input, updated.volume_input);
    assert_eq!(loaded.answer_hotkey, updated.answer_hotkey);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn notes_window_position_persists_outside_public_settings() {
    let dir = create_temp_test_dir("calltrix-notes-window-position-roundtrip");
    let manager = SettingsManager::new(&dir).expect("init settings manager");
    manager
        .save_notes_window_position(Some((-1280, 42)))
        .expect("save Notes window position");

    let reloaded = SettingsManager::new(&dir).expect("reload settings manager");
    assert_eq!(reloaded.get_notes_window_position(), Some((-1280, 42)));

    let window_state =
        std::fs::read_to_string(dir.join(WINDOW_STATE_FILE)).expect("read window state");
    assert!(window_state.contains("\"notesPosition\""));
    assert!(!window_state.contains("alwaysOnTop"));
    assert!(!dir.join("settings.json").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn missing_notes_window_state_uses_no_saved_position() {
    let dir = create_temp_test_dir("calltrix-notes-window-position-missing");
    let manager = SettingsManager::new(&dir).expect("init settings manager");

    assert_eq!(manager.get_notes_window_position(), None);
    assert!(!dir.join(WINDOW_STATE_FILE).exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn corrupted_notes_window_state_recovers_with_backup() {
    let dir = create_temp_test_dir("calltrix-notes-window-position-corrupt");
    std::fs::write(dir.join(WINDOW_STATE_FILE), "{not valid json")
        .expect("write corrupted window state");

    let manager = SettingsManager::new(&dir).expect("manager should recover");

    assert_eq!(manager.get_notes_window_position(), None);
    assert!(has_corrupt_backup(&dir, "window-state"));
    let recovered: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join(WINDOW_STATE_FILE)).expect("read recovered window state"),
    )
    .expect("recovered window state is valid JSON");
    assert_eq!(recovered, serde_json::json!({ "notesPosition": null }));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn concurrent_atomic_settings_updates_preserve_unrelated_fields() {
    let dir = create_temp_test_dir("calltrix-settings-atomic-patch");
    let manager = SettingsManager::new(&dir).expect("init settings manager");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));

    let patch_manager = std::sync::Arc::clone(&manager);
    let patch_barrier = std::sync::Arc::clone(&barrier);
    let patch_thread = std::thread::spawn(move || {
        patch_barrier.wait();
        patch_manager
            .patch_settings(serde_json::Map::from_iter([(
                "volumeInput".to_string(),
                serde_json::json!(0.42),
            )]))
            .expect("patch microphone volume");
    });

    let selection_manager = std::sync::Arc::clone(&manager);
    let selection_barrier = std::sync::Arc::clone(&barrier);
    let selection_thread = std::thread::spawn(move || {
        selection_barrier.wait();
        selection_manager
            .update_settings_with(|settings| {
                settings.selected_account_id = "account-1".to_string();
                Ok(())
            })
            .expect("select account");
    });

    barrier.wait();
    patch_thread.join().expect("patch thread");
    selection_thread.join().expect("selection thread");

    let settings = manager.get_settings();
    assert_eq!(settings.volume_input, 0.42);
    assert_eq!(settings.selected_account_id, "account-1");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn settings_patch_rejects_unknown_fields_without_publishing() {
    let dir = create_temp_test_dir("calltrix-settings-invalid-patch");
    let manager = SettingsManager::new(&dir).expect("init settings manager");
    let before = manager.get_settings();
    let error = manager
        .patch_settings(serde_json::Map::from_iter([(
            "notARealSetting".to_string(),
            serde_json::json!(true),
        )]))
        .expect_err("unknown setting must fail");

    assert!(error.to_string().contains("Unknown application setting"));
    assert_eq!(manager.get_settings().volume_input, before.volume_input);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn fresh_settings_use_safe_audio_and_answer_defaults() {
    let dir = create_temp_test_dir("calltrix-safe-defaults");
    let settings = SettingsManager::new(&dir)
        .expect("init settings manager")
        .get_settings();
    assert_eq!(settings.volume_input, DEFAULT_MICROPHONE_VOLUME);
    assert!(!settings.mic_amplification);
    assert_eq!(settings.auto_answer, AutoAnswerMode::Off);
    assert_eq!(settings.answer_hotkey, "F2");
    assert_eq!(settings.audio_codecs, crate::models::DEFAULT_AUDIO_CODECS);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn settings_missing_microphone_volume_preserve_other_values() {
    let dir = create_temp_test_dir("calltrix-microphone-volume-fallback");
    let settings_path = dir.join("settings.json");
    let mut json = serde_json::to_value(AppSettings {
        always_on_top: true,
        source_port: 5077,
        ..AppSettings::default()
    })
    .expect("serialize settings");
    json.as_object_mut()
        .expect("settings object")
        .remove("volumeInput");
    std::fs::write(
        &settings_path,
        serde_json::to_string_pretty(&json).expect("serialize legacy settings"),
    )
    .expect("write legacy settings");

    let loaded = SettingsManager::new(&dir)
        .expect("load legacy settings")
        .get_settings();
    assert_eq!(loaded.volume_input, DEFAULT_MICROPHONE_VOLUME);
    assert!(loaded.always_on_top);
    assert_eq!(loaded.source_port, 5077);
    assert!(!has_corrupt_backup(&dir, "settings"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn corrupted_settings_json_uses_bounded_redacted_quarantine() {
    let dir = create_temp_test_dir("calltrix-corrupt-settings");
    let secret = "synthetic-settings-private-value";
    std::fs::write(dir.join("settings.corrupt-old.bak"), secret)
        .expect("seed legacy raw settings backup");
    for index in 0..5 {
        std::fs::write(
            dir.join("settings.json"),
            format!(r#"{{"invalid":"{secret}-{index}""#),
        )
        .expect("write corrupted settings");
        let manager = SettingsManager::new(&dir).expect("manager should recover");
        assert_eq!(
            manager.get_settings().source_port,
            AppSettings::default().source_port
        );
        assert!(manager
            .get_startup_recovery_notices()
            .iter()
            .any(|notice| notice.kind == "settings"));
    }
    assert!(!dir.join("settings.corrupt-old.bak").exists());
    assert!(!has_corrupt_backup(&dir, "settings"));
    let quarantines = redacted_quarantines(&dir, "settings");
    assert!(quarantines.len() <= 3);
    assert!(!quarantines.is_empty());
    for quarantine in quarantines {
        let contents = std::fs::read_to_string(quarantine).expect("read redacted quarantine");
        assert!(!contents.contains(secret));
        let metadata: serde_json::Value =
            serde_json::from_str(&contents).expect("parse quarantine metadata");
        assert_eq!(metadata["kind"], "settings");
        assert_eq!(metadata["reason"], "invalid_json_redacted");
        assert_eq!(metadata.as_object().expect("metadata object").len(), 5);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn oversized_settings_storage_is_bounded_before_json_parsing() {
    let dir = create_temp_test_dir("calltrix-settings-size-limit");
    let settings_path = dir.join("settings.json");
    let source_bytes = persistence::SETTINGS_STORAGE_MAX_BYTES + 1;
    std::fs::write(&settings_path, vec![b'x'; source_bytes as usize])
        .expect("seed oversized settings");

    let manager = SettingsManager::new(&dir).expect("recover oversized settings");

    assert_eq!(
        manager.get_settings().source_port,
        AppSettings::default().source_port
    );
    let quarantine = redacted_quarantines(&dir, "settings")
        .into_iter()
        .next()
        .expect("redacted settings quarantine");
    let metadata: serde_json::Value = serde_json::from_slice(
        &std::fs::read(quarantine).expect("read settings quarantine metadata"),
    )
    .expect("parse settings quarantine metadata");
    assert_eq!(metadata["sourceBytes"], source_bytes);
    assert_eq!(metadata["reason"], "size_limit_exceeded_redacted");
    let persisted: AppSettings =
        serde_json::from_slice(&std::fs::read(settings_path).expect("read recovered settings"))
            .expect("recovered settings JSON");
    assert_eq!(persisted.source_port, AppSettings::default().source_port);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn accounts_persist_roundtrip_without_password() {
    let dir = create_temp_test_dir("calltrix-accounts-roundtrip");
    let manager = SettingsManager::new(&dir).expect("init settings manager");
    let payload = AccountPayload {
        label: "  Test SIP  ".to_string(),
        server: "  sip.example.com  ".to_string(),
        port: 5060,
        username: "  1001  ".to_string(),
        domain: "  example.com  ".to_string(),
        auth_id: "  1001  ".to_string(),
        password: None,
        display_name: "  Test User  ".to_string(),
        dialing_prefix: " 9 ".to_string(),
        proxy: String::new(),
        transport: Transport::Udp,
        srtp: SrtpMode::Disabled,
        ice_enabled: false,
        stun_server: String::new(),
        keep_alive: 15,
        register_refresh: 300,
        publish_presence: false,
        enabled: true,
    };
    let created = manager.add_account(payload.clone()).expect("add account");

    let manager_reloaded = SettingsManager::new(&dir).expect("reload settings manager");
    let accounts = manager_reloaded.get_accounts();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, created.id);
    assert_eq!(accounts[0].label, "Test SIP");
    assert_eq!(accounts[0].server, "sip.example.com");
    assert_eq!(accounts[0].username, "1001");
    assert_eq!(accounts[0].domain, "example.com");
    assert_eq!(accounts[0].auth_id, "1001");
    assert_eq!(accounts[0].display_name, "Test User");
    assert_eq!(accounts[0].dialing_prefix, "9");

    let mut updated_payload = payload;
    updated_payload.dialing_prefix = " 0 ".to_string();
    updated_payload.keep_alive = 0;
    manager_reloaded
        .update_account(&created.id, updated_payload)
        .expect("update account prefix");
    let updated = SettingsManager::new(&dir)
        .expect("reload updated settings manager")
        .get_account(&created.id)
        .expect("updated account exists");
    assert_eq!(updated.dialing_prefix, "0");
    assert_eq!(updated.keep_alive, 0);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failed_account_file_writes_do_not_mutate_in_memory_accounts() {
    let dir = create_temp_test_dir("calltrix-account-write-rollback");
    let mut manager = SettingsManager::new(&dir).expect("init settings manager");
    let payload = AccountPayload {
        label: "Original account".to_string(),
        server: "sip.example.com".to_string(),
        port: 5060,
        username: "1001".to_string(),
        domain: "example.com".to_string(),
        auth_id: "1001".to_string(),
        password: None,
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
    };
    let created = manager.add_account(payload.clone()).expect("seed account");

    Arc::get_mut(&mut manager)
        .expect("settings manager has one owner")
        .accounts_path = dir.clone();

    let mut updated_payload = payload.clone();
    updated_payload.label = "Changed account".to_string();
    assert!(manager
        .update_account(&created.id, updated_payload)
        .is_err());
    assert_eq!(
        manager
            .get_account(&created.id)
            .expect("original account remains")
            .label,
        "Original account"
    );

    assert!(manager.add_account(payload).is_err());
    assert_eq!(manager.get_accounts().len(), 1);

    assert!(manager.delete_account(&created.id).is_err());
    assert!(manager.get_account(&created.id).is_some());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn changing_authentication_binding_requires_password_reentry() {
    let dir = create_temp_test_dir("calltrix-account-auth-binding");
    let manager = SettingsManager::new(&dir).expect("init settings manager");
    let mut payload = AccountPayload {
        label: "Original account".to_string(),
        server: "sip.example.com".to_string(),
        port: 5060,
        username: "1001".to_string(),
        domain: "example.com".to_string(),
        auth_id: "1001".to_string(),
        password: None,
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
    };
    let created = manager.add_account(payload.clone()).expect("seed account");
    manager
        .accounts
        .write()
        .iter_mut()
        .find(|account| account.id == created.id)
        .expect("seeded account")
        .password = "stored-secret".to_string();
    manager
        .credential_availability
        .write()
        .insert(created.id.clone(), CredentialAvailability::Present);

    let mut tls = payload.clone();
    tls.transport = crate::models::Transport::Tls;
    tls.password = None;
    let mut secured = created.clone();
    secured.transport = crate::models::Transport::Tls;
    let tls_binding = accounts::credential_binding(&secured);
    assert_ne!(tls_binding, accounts::credential_binding(&created));
    secured.srtp = crate::models::SrtpMode::Required;
    assert_ne!(tls_binding, accounts::credential_binding(&secured));
    assert!(manager.update_account(&created.id, tls).is_err());
    for transport in [Transport::Tcp, Transport::UdpTcp] {
        let mut changed = payload.clone();
        changed.transport = transport;
        changed.password = None;
        assert!(manager.update_account(&created.id, changed).is_err());
    }
    payload.server = "other.example.com".to_string();
    payload.password = Some(String::new());
    assert_eq!(
        manager
            .update_account(&created.id, payload)
            .unwrap_err()
            .to_string(),
        "SIP password must be re-entered when changing the registrar or authentication identity"
    );
    assert_eq!(
        manager
            .get_account(&created.id)
            .expect("original account remains")
            .server,
        "sip.example.com"
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn missing_legacy_password_remains_required_through_edits_and_restart() {
    let dir = create_temp_test_dir("calltrix-missing-legacy-password");
    let seed = SettingsManager::new(&dir).unwrap();
    let account = seed.add_account(test_account_payload(None)).unwrap();
    drop(seed);
    let path = dir.join("accounts.json");
    let mut rows = serde_json::json!([account]);
    rows[0]["hasPassword"] = true.into();
    std::fs::write(&path, serde_json::to_vec(&rows).unwrap()).unwrap();

    let assert_required = |manager: &SettingsManager| {
        // UI availability is false even though storage still requires a secret.
        assert!(!manager.get_account(&account.id).unwrap().has_password);
        assert!(manager.account_for_registration(&account.id).is_err());
        let mut changed = test_account_payload(None);
        changed.server = "alternative.example.com".to_string();
        assert!(manager.update_account(&account.id, changed).is_err());
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved[0]["hasPassword"], true);
        assert_eq!(saved[0]["server"], account.server);
        assert!(saved[0].get("credentialRef").is_none());
        assert!(saved[0].get("password").is_none());
    };
    let manager = SettingsManager::new(&dir).unwrap();
    assert_required(&manager);
    manager.add_account(test_account_payload(None)).unwrap();
    assert_required(&manager);
    let mut rename = test_account_payload(Some(""));
    rename.label = "Renamed".to_string();
    manager.update_account(&account.id, rename).unwrap();
    assert_required(&manager);
    drop(manager);
    let restarted = SettingsManager::new(&dir).unwrap();
    assert_eq!(restarted.get_account(&account.id).unwrap().label, "Renamed");
    assert_required(&restarted);
    restarted
        .update_account(
            &account.id,
            test_account_payload(Some("recovered-synthetic")),
        )
        .unwrap();
    assert!(
        restarted
            .account_for_registration(&account.id)
            .unwrap()
            .unwrap()
            .has_password
    );
    drop(restarted);
    let restored = SettingsManager::new(&dir).unwrap();
    assert!(
        restored
            .account_for_registration(&account.id)
            .unwrap()
            .unwrap()
            .password
            == "recovered-synthetic"
    );
    assert!(!std::fs::read_to_string(path)
        .unwrap()
        .contains("recovered-synthetic"));
    restored.delete_account(&account.id).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn transient_keychain_read_failure_cannot_rebind_an_existing_secret() {
    let dir = create_temp_test_dir("calltrix-keychain-rebind-guard");
    let manager = SettingsManager::new(&dir).expect("init settings manager");
    let created = manager
        .add_account(test_account_payload(Some("original-test-secret")))
        .expect("seed account and keychain secret");
    drop(manager);

    inject_keychain_failure(KeychainOperation::Read, &created.id, 3);
    let recovered = SettingsManager::new(&dir).expect("restart with keychain read failure");
    assert_eq!(
        recovered.credential_availability.read().get(&created.id),
        Some(&CredentialAvailability::Unavailable)
    );
    assert!(recovered.account_for_registration(&created.id).is_err());
    assert!(recovered
        .get_startup_recovery_notices()
        .iter()
        .any(|notice| notice.kind == "keychain"));

    let mut non_identity_edit = test_account_payload(Some(""));
    non_identity_edit.label = "Renamed while keychain unavailable".to_string();
    recovered
        .update_account(&created.id, non_identity_edit)
        .expect("non-identity edit does not need the unavailable secret");

    let mut changed_identity = test_account_payload(Some(""));
    changed_identity.server = "other.example.com".to_string();
    inject_keychain_failure(KeychainOperation::Read, &created.id, 3);
    assert_eq!(
        recovered
            .update_account(&created.id, changed_identity)
            .expect_err("untrusted keychain state must fail closed")
            .to_string(),
        "OS credential storage is unavailable. Retry the operation."
    );
    assert_eq!(
        recovered
            .get_account(&created.id)
            .expect("original account remains")
            .server,
        "sip.example.com"
    );
    drop(recovered);

    let restarted = SettingsManager::new(&dir).expect("restart after keychain recovery");
    let account = restarted
        .get_account(&created.id)
        .expect("account survives restart");
    assert_eq!(account.server, "sip.example.com");
    assert_eq!(account.label, "Renamed while keychain unavailable");
    assert_eq!(account.password, "original-test-secret");
    assert!(restarted
        .account_for_registration(&created.id)
        .unwrap()
        .is_some());
    restarted
        .delete_account(&created.id)
        .expect("delete test keychain secret");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn keychain_recovery_log_is_sanitized_and_rotated() {
    let dir = create_temp_test_dir("calltrix-keychain-recovery-log");
    let log_path = dir.join(KEYCHAIN_RECOVERY_FILE);
    let safe_line = format!(
        "{}\n",
        serde_json::json!({
            "timestamp": crate::timestamps::now(),
            "type": "keychain_recovery",
            "stage": "startup_read",
            "errorCode": "credential_store_unavailable",
            "action": "retry_or_reenter_credentials"
        })
    );
    let mut full_safe_log =
        safe_line.repeat(KEYCHAIN_RECOVERY_MAX_BYTES as usize / safe_line.len());
    full_safe_log.push_str(&" ".repeat(KEYCHAIN_RECOVERY_MAX_BYTES as usize - full_safe_log.len()));
    std::fs::write(&log_path, full_safe_log).expect("seed full allowlisted recovery log");

    append_keychain_recovery_note(&log_path, KeychainRecoveryStage::StartupRead);

    let backup_path = dir.join(format!("{KEYCHAIN_RECOVERY_FILE}.1"));
    assert_eq!(
        std::fs::metadata(backup_path)
            .expect("rotated recovery log")
            .len(),
        KEYCHAIN_RECOVERY_MAX_BYTES
    );
    let line = std::fs::read_to_string(&log_path).expect("read current recovery log");
    let event: serde_json::Value = serde_json::from_str(line.trim()).expect("valid JSON line");
    assert_eq!(event["type"], "keychain_recovery");
    assert_eq!(event["stage"], "startup_read");
    assert_eq!(event["errorCode"], "credential_store_unavailable");
    assert!(event.get("account").is_none());
    assert!(event.get("error").is_none());
    assert!(line.len() < 1024);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn legacy_keychain_recovery_logs_with_identifiers_are_pruned() {
    let dir = create_temp_test_dir("calltrix-legacy-keychain-recovery-log");
    let log_path = dir.join(KEYCHAIN_RECOVERY_FILE);
    let backup_path = dir.join(format!("{KEYCHAIN_RECOVERY_FILE}.1"));
    let legacy =
        r#"{"type":"keychain_recovery","account":"account-1","error":"raw backend error"}"#;
    std::fs::write(&log_path, legacy).expect("seed legacy recovery log");
    std::fs::write(&backup_path, legacy).expect("seed legacy recovery backup");

    prepare_keychain_recovery_log(&log_path);

    assert!(!log_path.exists());
    assert!(!backup_path.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn recovery_log_rejects_every_unexpected_sensitive_field() {
    let dir = create_temp_test_dir("calltrix-recovery-log-exact-schema");
    let log_path = dir.join(KEYCHAIN_RECOVERY_FILE);
    for field in ["password", "auth", "uri", "provider"] {
        let mut event = serde_json::json!({
            "timestamp": crate::timestamps::now(),
            "type": "keychain_recovery",
            "stage": "startup_read",
            "errorCode": "credential_store_unavailable",
            "action": "retry_or_reenter_credentials"
        });
        event.as_object_mut().expect("event object").insert(
            field.to_string(),
            serde_json::json!("synthetic-sensitive-value"),
        );
        std::fs::write(&log_path, format!("{event}\n")).expect("seed unsafe log");
        assert!(prepare_keychain_recovery_log(&log_path));
        assert!(!log_path.exists());
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn recovery_log_append_fails_closed_when_unsafe_path_cannot_be_pruned() {
    let dir = create_temp_test_dir("calltrix-recovery-log-prune-failure");
    let log_path = dir.join(KEYCHAIN_RECOVERY_FILE);
    std::fs::create_dir(&log_path).expect("create non-removable log-shaped directory");

    assert!(!prepare_keychain_recovery_log(&log_path));
    append_keychain_recovery_note(&log_path, KeychainRecoveryStage::StartupRead);
    assert!(log_path.is_dir());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn corrupt_account_quarantine_never_copies_password_content() {
    let dir = create_temp_test_dir("calltrix-account-redacted-quarantine");
    let secret = "synthetic-password-must-not-be-copied";
    let original = format!(r#"[{{"id":"account-1","password":"{secret}""#);
    std::fs::write(dir.join("accounts.json"), &original).expect("seed malformed account JSON");
    std::fs::write(dir.join("accounts.corrupt-old.bak"), secret).expect("seed legacy raw backup");

    let manager = SettingsManager::new(&dir).expect("recover corrupt accounts");
    assert!(manager.get_accounts().is_empty());
    assert!(!dir.join("accounts.corrupt-old.bak").exists());
    assert!(!dir.join("accounts.json").exists());
    let mut retained = 0;
    for entry in std::fs::read_dir(&dir).expect("read quarantine directory") {
        let entry = entry.expect("directory entry");
        if entry.path().is_file() {
            let contents = std::fs::read_to_string(entry.path()).expect("read text artifact");
            assert!(!contents.contains(secret));
            assert!(!contents.contains("\"password\""));
        } else {
            assert!(entry
                .file_name()
                .to_string_lossy()
                .starts_with("account-recovery-"));
            let mut files = std::fs::read_dir(entry.path()).expect("private recovery folder");
            let file = files.next().unwrap().unwrap();
            assert!(files.next().is_none());
            let body = std::fs::read_to_string(file.path()).unwrap();
            match file.file_name().to_str().unwrap() {
                "accounts.json" => assert!(body == original),
                "legacy.bak" => assert!(body == secret),
                _ => panic!("unexpected private recovery file"),
            }
            #[cfg(windows)]
            {
                assert_protected_dacl(&entry.path());
                assert_protected_dacl(&file.path());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    entry.metadata().unwrap().permissions().mode() & 0o777,
                    0o700
                );
                assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            }
            retained += 1;
        }
    }
    assert_eq!(retained, 2);
    let notices = manager.get_startup_recovery_notices();
    assert_eq!(
        notices
            .iter()
            .filter(|notice| {
                notice.kind == "accounts"
                    && (notice.action.contains("passwords") || notice.message.contains("passwords"))
            })
            .count(),
        2
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn account_quarantine_failure_keeps_original_and_blocks_unrelated_writes() {
    let dir = create_temp_test_dir("calltrix-account-preserve-failure");
    let path = dir.join("accounts.json");
    let original = b"{invalid";
    std::fs::write(&path, original).unwrap();
    std::fs::create_dir(dir.join("accounts.recovery-required.json")).unwrap();
    let manager = SettingsManager::new(&dir).unwrap();
    assert!(manager.get_accounts().is_empty());
    assert!(manager.add_account(test_account_payload(None)).is_err());
    assert_eq!(std::fs::read(path).unwrap(), original);
    assert!(!dir.join(CREDENTIAL_TRANSACTION_FILE).exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn account_recovery_rejects_aliased_inputs() {
    for name in [
        "accounts.json",
        "accounts.corrupt-old.bak",
        CREDENTIAL_TRANSACTION_FILE,
    ] {
        let dir = create_temp_test_dir("calltrix-account-recovery-alias");
        let other = dir.join("unrelated");
        std::fs::write(&other, b"unrelated").unwrap();
        std::fs::hard_link(&other, dir.join(name)).unwrap();
        let manager = SettingsManager::new(&dir).unwrap();
        assert!(manager.add_account(test_account_payload(None)).is_err());
        assert!(dir.join(name).is_file());
        assert!(!dir
            .join("account-credential-transaction.invalid.redacted.json")
            .exists());
        assert_eq!(std::fs::read(&other).unwrap(), b"unrelated");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn short_account_read_is_an_io_error_even_if_remaining_bytes_form_valid_json() {
    use std::io::{Seek, SeekFrom};
    let dir = create_temp_test_dir("calltrix-account-short-read");
    let path = dir.join("accounts.json");
    std::fs::write(&path, b"  []").unwrap();
    let mut file = std::fs::File::open(&path).unwrap();
    file.seek(SeekFrom::Start(2)).unwrap();
    assert!(matches!(
        persistence::read_bounded_file(file, persistence::ACCOUNT_STORAGE_MAX_BYTES),
        Err(persistence::BoundedReadError::Io(_))
    ));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn missing_account_file_cannot_confirm_last_removal_but_committed_empty_array_can() {
    use accounts::{CredentialAccountState as State, CredentialTransactionOperation as Op};
    let dir = create_temp_test_dir("calltrix-missing-account-commit");
    let path = dir.join("accounts.json");
    let journal_path = dir.join(CREDENTIAL_TRANSACTION_FILE);
    let manager = SettingsManager::new(&dir).unwrap();
    let account = manager
        .add_account(test_account_payload(Some("test-secret")))
        .unwrap();
    let reference = manager.credential_refs.read()[&account.id].clone().unwrap();
    drop(manager);
    let journal = accounts::new_credential_journal(
        &account.id,
        Op::Remove,
        State::PresentRef {
            credential_ref: reference.clone(),
        },
        State::AccountAbsent,
    );
    accounts::persist_journal(&journal_path, &journal).unwrap();
    let original = std::fs::read(&journal_path).unwrap();
    std::fs::rename(&path, dir.join("saved-commit")).unwrap();
    let read_secret = || {
        keychain::load_credential_ref_with_retry(
            &reference,
            &account.id,
            &accounts::credential_binding(&account),
        )
        .unwrap()
    };
    for _ in 0..2 {
        let locked = SettingsManager::new(&dir).unwrap();
        assert!(locked.account_writes_blocked);
        assert!(locked.add_account(test_account_payload(None)).is_err());
        assert!(!path.exists());
        assert_eq!(std::fs::read(&journal_path).unwrap(), original);
        assert!(matches!(read_secret(), CredentialRead::Bound(_)));
    }
    persistence::atomic_write_private(&path, b"[]").unwrap();
    let restarted = SettingsManager::new(&dir).unwrap();
    assert!(!restarted.account_writes_blocked);
    assert!(!journal_path.exists());
    assert!(matches!(read_secret(), CredentialRead::Absent));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn duplicate_top_level_or_nested_journal_fields_cannot_authorize_vault_cleanup() {
    use accounts::{CredentialAccountState as State, CredentialTransactionOperation as Op};
    for field in ["accountId", "credentialRef"] {
        let dir = create_temp_test_dir("calltrix-duplicate-journal-fields");
        let path = dir.join(CREDENTIAL_TRANSACTION_FILE);
        let id = uuid::Uuid::new_v4().to_string();
        let reference = keychain::new_credential_ref(&id);
        keychain::save_credential_ref_with_retry(&reference, &id, "test-binding", "test-value")
            .unwrap();
        let journal = accounts::new_credential_journal(
            &id,
            Op::Remove,
            State::PresentRef {
                credential_ref: reference.clone(),
            },
            State::AccountAbsent,
        );
        let body = serde_json::to_string(&journal).unwrap();
        let field_name = format!(r#""{field}":"#);
        let duplicate = body.replacen(
            &field_name,
            &format!(r#"{field_name}"ignored",{field_name}"#),
            1,
        );
        assert_ne!(body, duplicate);
        persistence::atomic_write_private(&dir.join("accounts.json"), b"[]").unwrap();
        persistence::atomic_write_private(&path, duplicate.as_bytes()).unwrap();
        let _manager = SettingsManager::new(&dir).unwrap();
        assert!(!path.exists());
        assert!(dir
            .join("account-credential-transaction.invalid.redacted.json")
            .is_file());
        assert!(matches!(
            keychain::load_credential_ref_with_retry(&reference, &id, "test-binding").unwrap(),
            CredentialRead::Bound(_)
        ));
        keychain::delete_credential_ref_with_retry(&reference, &id).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn journal_open_failure_preserves_contents_and_locks_account_writes_until_restart() {
    let dir = create_temp_test_dir("calltrix-journal-access-retry");
    let path = dir.join(CREDENTIAL_TRANSACTION_FILE);
    let id = uuid::Uuid::new_v4().to_string();
    let reference = keychain::new_credential_ref(&id);
    let journal = accounts::new_credential_journal(
        &id,
        accounts::CredentialTransactionOperation::Add,
        accounts::CredentialAccountState::AccountAbsent,
        accounts::CredentialAccountState::PresentRef {
            credential_ref: reference.clone(),
        },
    );
    accounts::persist_journal(&path, &journal).unwrap();
    let original = std::fs::read(&path).unwrap();
    keychain::save_credential_ref_with_retry(&reference, &id, "test-binding", "test-value")
        .unwrap();
    #[cfg(windows)]
    let exclusive = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap()
    };
    #[cfg(not(windows))]
    {
        let mut permissions = path.metadata().unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions).unwrap();
    }
    let locked = SettingsManager::new(&dir).unwrap();
    assert!(locked.account_writes_blocked);
    assert!(locked.add_account(test_account_payload(None)).is_err());
    assert!(!dir
        .join("account-credential-transaction.invalid.redacted.json")
        .exists());
    assert!(matches!(
        keychain::load_credential_ref_with_retry(&reference, &id, "test-binding").unwrap(),
        CredentialRead::Bound(_)
    ));
    drop(locked);
    #[cfg(windows)]
    drop(exclusive);
    #[cfg(not(windows))]
    persistence::harden_private_file(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let restarted = SettingsManager::new(&dir).unwrap();
    assert!(!restarted.account_writes_blocked);
    assert!(!path.exists());
    assert!(matches!(
        keychain::load_credential_ref_with_retry(&reference, &id, "test-binding").unwrap(),
        CredentialRead::Absent
    ));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn oversized_account_storage_is_bounded_and_quarantined_without_copying_content() {
    let dir = create_temp_test_dir("calltrix-account-size-limit");
    let accounts_path = dir.join("accounts.json");
    let source_bytes = persistence::ACCOUNT_STORAGE_MAX_BYTES + 1;
    std::fs::write(&accounts_path, vec![b'x'; source_bytes as usize])
        .expect("seed oversized account storage");

    let manager = SettingsManager::new(&dir).expect("quarantine oversized accounts");

    assert!(manager.get_accounts().is_empty());
    assert!(!accounts_path.exists());
    assert!(dir.join("accounts.recovery-required.json").exists());
    let quarantine = std::fs::read_dir(&dir)
        .expect("read quarantine directory")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with("accounts.corrupt-") && name.ends_with(".redacted.json")
                })
        })
        .expect("redacted quarantine metadata");
    let metadata: serde_json::Value =
        serde_json::from_slice(&std::fs::read(quarantine).expect("read quarantine metadata"))
            .expect("parse quarantine metadata");
    assert_eq!(metadata["sourceBytes"], source_bytes);
    assert_eq!(metadata["reason"], "size_limit_exceeded_redacted");
    assert_eq!(metadata.as_object().expect("metadata object").len(), 5);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn immutable_credential_journal_recovers_each_commit_boundary() {
    #[derive(Clone, Copy)]
    enum Boundary {
        JournalOnly,
        SlotWritten,
        JsonCommitted,
    }

    for boundary in [
        Boundary::JournalOnly,
        Boundary::SlotWritten,
        Boundary::JsonCommitted,
    ] {
        let dir = create_temp_test_dir("calltrix-credential-boundary");
        let manager = SettingsManager::new(&dir).expect("init manager");
        let created = manager
            .add_account(test_account_payload(Some("old-synthetic-secret")))
            .expect("seed immutable credential");
        let old_ref = manager
            .credential_refs
            .read()
            .get(&created.id)
            .cloned()
            .flatten()
            .expect("old immutable ref");
        let new_ref = keychain::new_credential_ref(&created.id);
        let binding = accounts::credential_binding(&created);
        let journal_path = dir.join(CREDENTIAL_TRANSACTION_FILE);
        accounts::persist_journal(
            &journal_path,
            &accounts::new_credential_journal(
                &created.id,
                accounts::CredentialTransactionOperation::Replace,
                accounts::CredentialAccountState::PresentRef {
                    credential_ref: old_ref.clone(),
                },
                accounts::CredentialAccountState::PresentRef {
                    credential_ref: new_ref.clone(),
                },
            ),
        )
        .expect("persist cleanup journal");
        if matches!(boundary, Boundary::SlotWritten | Boundary::JsonCommitted) {
            keychain::save_credential_ref_with_retry(
                &new_ref,
                &created.id,
                &binding,
                "new-synthetic-secret",
            )
            .expect("write new immutable slot");
        }
        if matches!(boundary, Boundary::JsonCommitted) {
            let mut stored_account = created.clone();
            stored_account.password.clear();
            persistence::atomic_write_private(
                &dir.join("accounts.json"),
                &serde_json::to_vec_pretty(&vec![persistence::StoredAccount {
                    account: stored_account,
                    credential_ref: Some(new_ref.clone()),
                }])
                .expect("serialize stored account"),
            )
            .expect("commit credential ref");
        }
        drop(manager);

        let restarted = SettingsManager::new(&dir).expect("restart boundary recovery");
        let account = restarted
            .get_account(&created.id)
            .expect("account remains available");
        let committed = matches!(boundary, Boundary::JsonCommitted);
        assert_eq!(
            account.password,
            if committed {
                "new-synthetic-secret"
            } else {
                "old-synthetic-secret"
            }
        );
        assert!(!journal_path.exists());
        assert!(matches!(
            keychain::load_credential_ref_with_retry(
                if committed { &old_ref } else { &new_ref },
                &created.id,
                &binding
            )
            .expect("inspect obsolete slot"),
            CredentialRead::Absent
        ));
        restarted
            .delete_account(&created.id)
            .expect("cleanup account");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn legacy_delete_journal_distinguishes_present_legacy_from_account_absence() {
    #[derive(Clone, Copy)]
    enum Boundary {
        JournalOnly,
        JsonCommitted,
    }

    for boundary in [Boundary::JournalOnly, Boundary::JsonCommitted] {
        let dir = create_temp_test_dir("calltrix-legacy-delete-boundary");
        let manager = SettingsManager::new(&dir).expect("init manager");
        let created = manager
            .add_account(test_account_payload(None))
            .expect("seed legacy account state");
        keychain::save_legacy_password_for_test(&created.id, "legacy-synthetic-secret")
            .expect("seed legacy live slot");
        drop(manager);

        let AccountStorage::Committed(stored) =
            persistence::load_accounts_json(&dir.join("accounts.json"))
                .expect("account storage readable")
        else {
            panic!("account storage must be committed")
        };
        let journal_path = dir.join(CREDENTIAL_TRANSACTION_FILE);
        accounts::persist_journal(
            &journal_path,
            &accounts::new_credential_journal(
                &created.id,
                accounts::CredentialTransactionOperation::Remove,
                accounts::CredentialAccountState::PresentLegacy,
                accounts::CredentialAccountState::AccountAbsent,
            ),
        )
        .expect("persist legacy delete journal");
        if matches!(boundary, Boundary::JsonCommitted) {
            persistence::atomic_write_private(
                &dir.join("accounts.json"),
                &serde_json::to_vec_pretty(&Vec::<persistence::StoredAccount>::new())
                    .expect("serialize empty accounts"),
            )
            .expect("commit account deletion");
            accounts::recover_credential_transaction(Some(&[]), &journal_path).unwrap();
        } else {
            accounts::recover_credential_transaction(Some(&stored), &journal_path).unwrap();
        }

        assert!(!journal_path.exists());
        let credential = keychain::load_password_from_keyring_with_retry(
            &created.id,
            &accounts::credential_binding(&created),
        )
        .expect("inspect legacy live slot");
        if matches!(boundary, Boundary::JsonCommitted) {
            assert_eq!(credential, CredentialRead::Absent);
        } else {
            assert_eq!(
                credential,
                CredentialRead::Legacy("legacy-synthetic-secret".to_string())
            );
            keychain::delete_password_from_keyring_with_retry(&created.id)
                .expect("cleanup retained legacy slot");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn active_credential_journal_cannot_be_overwritten_or_contradict_itself() {
    let dir = create_temp_test_dir("calltrix-active-journal-guard");
    let journal_path = dir.join(CREDENTIAL_TRANSACTION_FILE);
    let account_id = uuid::Uuid::new_v4().to_string();
    let first_ref = keychain::new_credential_ref(&account_id);
    let second_ref = keychain::new_credential_ref(&account_id);
    let first = accounts::new_credential_journal(
        &account_id,
        accounts::CredentialTransactionOperation::Add,
        accounts::CredentialAccountState::AccountAbsent,
        accounts::CredentialAccountState::PresentRef {
            credential_ref: first_ref,
        },
    );
    let second = accounts::new_credential_journal(
        &account_id,
        accounts::CredentialTransactionOperation::Add,
        accounts::CredentialAccountState::AccountAbsent,
        accounts::CredentialAccountState::PresentRef {
            credential_ref: second_ref,
        },
    );
    accounts::persist_journal(&journal_path, &first).expect("persist active journal");
    let original = std::fs::read(&journal_path).expect("read active journal");

    let error = accounts::persist_journal(&journal_path, &second)
        .expect_err("active journal must not be overwritten");
    assert!(error
        .to_string()
        .contains("recovery operation is still pending"));
    assert_eq!(
        std::fs::read(&journal_path).expect("reread journal"),
        original
    );

    let contradictory = accounts::new_credential_journal(
        &account_id,
        accounts::CredentialTransactionOperation::Replace,
        accounts::CredentialAccountState::PresentLegacy,
        accounts::CredentialAccountState::PresentLegacy,
    );
    persistence::remove_private_file(&journal_path).expect("remove active journal");
    assert!(accounts::persist_journal(&journal_path, &contradictory).is_err());
    assert!(!journal_path.exists());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cleanup_rejects_case_aliases_of_a_live_vault_target() {
    use accounts::{CredentialAccountState as State, CredentialTransactionOperation as Op};
    let dir = create_temp_test_dir("calltrix-case-sensitive-journal");
    let manager = SettingsManager::new(&dir).unwrap();
    let mut account = manager.add_account(test_account_payload(None)).unwrap();
    account.id = "Account-1".to_string();
    let path = dir.join(CREDENTIAL_TRANSACTION_FILE);
    let slot = |suffix: &str| State::PresentRef {
        credential_ref: format!("sip-account:Account-1:v:{suffix}"),
    };
    let suffix = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
    let replacement = accounts::new_credential_journal(
        &account.id,
        Op::Replace,
        slot(suffix),
        slot(&suffix.to_uppercase()),
    );
    assert!(accounts::persist_journal(&path, &replacement).is_err());
    let deletion = accounts::new_credential_journal(
        "account-1",
        Op::Remove,
        State::PresentLegacy,
        State::AccountAbsent,
    );
    accounts::persist_journal(&path, &deletion).unwrap();
    accounts::recover_credential_transaction(
        Some(&[StoredAccount {
            account,
            credential_ref: None,
        }]),
        &path,
    )
    .unwrap();
    assert!(dir
        .join("account-credential-transaction.invalid.redacted.json")
        .exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cleanup_failure_keeps_journal_and_new_ref_authoritative() {
    let dir = create_temp_test_dir("calltrix-credential-cleanup-retry");
    let manager = SettingsManager::new(&dir).expect("init manager");
    let created = manager
        .add_account(test_account_payload(Some("old-synthetic-secret")))
        .expect("seed credential");
    let old_ref = manager
        .credential_refs
        .read()
        .get(&created.id)
        .cloned()
        .flatten()
        .expect("old ref");
    let new_ref = keychain::new_credential_ref(&created.id);
    let binding = accounts::credential_binding(&created);
    keychain::save_credential_ref_with_retry(
        &new_ref,
        &created.id,
        &binding,
        "new-synthetic-secret",
    )
    .expect("new slot");
    let journal_path = dir.join(CREDENTIAL_TRANSACTION_FILE);
    accounts::persist_journal(
        &journal_path,
        &accounts::new_credential_journal(
            &created.id,
            accounts::CredentialTransactionOperation::Replace,
            accounts::CredentialAccountState::PresentRef {
                credential_ref: old_ref,
            },
            accounts::CredentialAccountState::PresentRef {
                credential_ref: new_ref.clone(),
            },
        ),
    )
    .expect("journal");
    let mut stored_account = created.clone();
    stored_account.password.clear();
    persistence::atomic_write_private(
        &dir.join("accounts.json"),
        &serde_json::to_vec_pretty(&vec![persistence::StoredAccount {
            account: stored_account,
            credential_ref: Some(new_ref),
        }])
        .expect("serialize"),
    )
    .expect("commit ref");
    drop(manager);

    inject_keychain_failure(KeychainOperation::Delete, &created.id, 3);
    let first_restart = SettingsManager::new(&dir).expect("restart with cleanup failure");
    assert_eq!(
        first_restart
            .get_account(&created.id)
            .expect("new ref is authoritative")
            .password,
        "new-synthetic-secret"
    );
    assert!(journal_path.exists());
    drop(first_restart);

    let second_restart = SettingsManager::new(&dir).expect("retry cleanup");
    assert!(!journal_path.exists());
    second_restart
        .delete_account(&created.id)
        .expect("cleanup account");
    let _ = std::fs::remove_dir_all(dir);
}

// Synthetic legacy input only. The production serializer always skips passwords.
fn disk_credential_fixture(dir: &Path, second_password: &str) -> (Account, Account, Vec<u8>) {
    let manager = SettingsManager::new(dir).unwrap();
    let first = manager.add_account(test_account_payload(None)).unwrap();
    let mut second_payload = test_account_payload(None);
    second_payload.username = "1002".to_string();
    second_payload.auth_id = "1002".to_string();
    let second = manager.add_account(second_payload).unwrap();
    assert!(manager
        .account_for_registration(&first.id)
        .unwrap()
        .is_some());
    drop(manager);
    let mut rows = serde_json::json!([first, second]);
    rows[0]["password"] = "first-synthetic".into();
    rows[1]["password"] = second_password.into();
    let original = serde_json::to_vec(&rows).unwrap();
    std::fs::write(dir.join("accounts.json"), &original).unwrap();
    (first, second, original)
}

#[test]
fn disk_passwords_survive_second_slot_read_or_write_failure_and_retry() {
    for operation in [KeychainOperation::Read, KeychainOperation::Write] {
        let dir = create_temp_test_dir("calltrix-legacy-disk-retry");
        let (first, second, original) = disk_credential_fixture(&dir, "second-synthetic");
        let path = dir.join("accounts.json");
        inject_keychain_failure(operation, &second.id, 3);
        let locked = SettingsManager::new(&dir).unwrap();
        assert!(locked.get_accounts().is_empty());
        assert!(locked
            .add_account(test_account_payload(Some("third")))
            .is_err());
        assert!(locked
            .update_account(&first.id, test_account_payload(None))
            .is_err());
        assert!(locked.delete_account(&second.id).is_err());
        assert!(std::fs::read(&path).unwrap() == original);
        assert!(!dir.join(CREDENTIAL_TRANSACTION_FILE).exists());
        let notices = serde_json::to_string(&locked.get_startup_recovery_notices()).unwrap();
        assert!(!notices.contains("synthetic") && !notices.contains(&first.id));
        assert!(notices.contains("locked"));
        assert!(matches!(
            keychain::load_password_from_keyring_with_retry(&first.id, &accounts::credential_binding(&first)).unwrap(),
            CredentialRead::Bound(value) if value == "first-synthetic"
        ));
        drop(locked);

        for _ in 0..2 {
            let reopened = SettingsManager::new(&dir).unwrap();
            for (account, secret) in [(&first, "first-synthetic"), (&second, "second-synthetic")] {
                let loaded = reopened
                    .account_for_registration(&account.id)
                    .unwrap()
                    .unwrap();
                assert!(loaded.has_password && loaded.password == secret);
                assert!(reopened.credential_refs.read()[&account.id].is_some());
            }
            let saved = std::fs::read_to_string(&path).unwrap();
            assert!(!saved.contains("synthetic") && !saved.contains("\"password\""));
            assert!(!dir.join(CREDENTIAL_TRANSACTION_FILE).exists());
        }
        let manager = SettingsManager::new(&dir).unwrap();
        manager.delete_account(&first.id).unwrap();
        manager.delete_account(&second.id).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn disk_passwords_survive_cleanup_interruption_after_first_commit() {
    let dir = create_temp_test_dir("calltrix-legacy-disk-cleanup");
    let (first, second, _) = disk_credential_fixture(&dir, "second-synthetic");
    inject_keychain_failure(KeychainOperation::Delete, &first.id, 3);
    let interrupted = SettingsManager::new(&dir).unwrap();
    assert!(dir.join(CREDENTIAL_TRANSACTION_FILE).exists());
    for name in ["accounts.json", CREDENTIAL_TRANSACTION_FILE] {
        let saved = std::fs::read_to_string(dir.join(name)).unwrap();
        assert!(!saved.contains("synthetic") && !saved.contains("\"password\""));
    }
    assert!(interrupted.add_account(test_account_payload(None)).is_err());
    drop(interrupted);
    let restarted = SettingsManager::new(&dir).unwrap();
    assert!(!dir.join(CREDENTIAL_TRANSACTION_FILE).exists());
    assert!(restarted.get_account(&first.id).unwrap().password == "first-synthetic");
    assert!(restarted.get_account(&second.id).unwrap().password == "second-synthetic");
    restarted.delete_account(&first.id).unwrap();
    restarted.delete_account(&second.id).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn unconfirmed_user_dependent_password_never_creates_a_vault_entry_or_rewrites_source() {
    let dir = create_temp_test_dir("calltrix-legacy-v1-recovery");
    let (first, second, original) = disk_credential_fixture(&dir, "v1:AA==");
    let path = dir.join("accounts.json");
    for _ in 0..2 {
        let manager = SettingsManager::new(&dir).unwrap();
        assert!(manager.account_writes_blocked);
        assert!(manager.get_accounts().is_empty());
        assert!(manager
            .get_startup_recovery_notices()
            .iter()
            .any(|notice| notice.action.contains("original user")
                && notice.action.contains("fresh profile")));
        assert!(manager.add_account(test_account_payload(None)).is_err());
        assert!(std::fs::read(&path).unwrap() == original);
        assert!(!dir.join(CREDENTIAL_TRANSACTION_FILE).exists());
        assert!(matches!(
            keychain::load_password_from_keyring_with_retry(
                &second.id,
                &accounts::credential_binding(&second)
            )
            .unwrap(),
            CredentialRead::Absent
        ));
    }
    keychain::delete_password_from_keyring_with_retry(&first.id).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn conflicting_or_invalid_disk_credentials_do_not_overwrite_existing_slots() {
    for password in ["v1:AA!A", "second-synthetic"] {
        let dir = create_temp_test_dir("calltrix-legacy-disk-conflict");
        let (first, second, original) = disk_credential_fixture(&dir, password);
        if !password.starts_with("v1:") {
            keychain::save_legacy_password_for_test(&second.id, "different-synthetic").unwrap();
        }
        let manager = SettingsManager::new(&dir).unwrap();
        assert!(manager.get_accounts().is_empty());
        assert!(manager.add_account(test_account_payload(None)).is_err());
        assert!(std::fs::read(dir.join("accounts.json")).unwrap() == original);
        let actual = keychain::load_password_from_keyring_with_retry(
            &second.id,
            &accounts::credential_binding(&second),
        )
        .unwrap();
        if password.starts_with("v1:") {
            assert!(matches!(actual, CredentialRead::Absent));
        } else {
            assert!(
                matches!(actual, CredentialRead::Legacy(value) if value == "different-synthetic")
            );
        }
        keychain::delete_password_from_keyring_with_retry(&first.id).unwrap();
        keychain::delete_password_from_keyring_with_retry(&second.id).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn duplicate_account_ids_cannot_select_or_create_a_shared_legacy_slot() {
    let dir = create_temp_test_dir("calltrix-ambiguous-account");
    let (first, _, original) = disk_credential_fixture(&dir, "second-synthetic");
    let mut rows: serde_json::Value = serde_json::from_slice(&original).unwrap();
    rows[1]["id"] = first.id.to_uppercase().into();
    let ambiguous = serde_json::to_vec(&rows).unwrap();
    std::fs::write(dir.join("accounts.json"), &ambiguous).unwrap();
    let locked = SettingsManager::new(&dir).unwrap();
    assert!(locked.get_accounts().is_empty());
    assert!(locked.add_account(test_account_payload(None)).is_err());
    assert!(std::fs::read(dir.join("accounts.json")).unwrap() == ambiguous);
    assert!(matches!(
        keychain::load_password_from_keyring_with_retry(
            &first.id,
            &accounts::credential_binding(&first)
        )
        .unwrap(),
        CredentialRead::Absent
    ));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn mixed_accounts_preserve_legacy_readability_and_require_a_matching_credential() {
    #[derive(serde::Deserialize, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct LegacyStoredAccount {
        #[serde(flatten)]
        account: Account,
        credential_ref: Option<String>,
    }

    let dir = create_temp_test_dir("calltrix-mixed-profile");
    let manager = SettingsManager::new(&dir).unwrap();
    let mut payload = test_account_payload(Some("synthetic"));
    payload.transport = Transport::UdpTcp;
    let mixed = manager.add_account(payload).unwrap();
    let path = manager.accounts_path.clone();
    drop(manager);
    let bytes = std::fs::read(&path).unwrap();
    let legacy: Vec<LegacyStoredAccount> = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(legacy[0].account.transport, Transport::Tcp);
    assert!(legacy[0].account.password.is_empty());
    assert!(legacy[0].credential_ref.is_some());
    let manager = SettingsManager::new(&dir).unwrap();
    let restored = manager
        .account_for_registration(&mixed.id)
        .unwrap()
        .unwrap();
    assert_eq!(restored.transport, Transport::UdpTcp);
    assert_eq!(restored.password, "synthetic");
    drop(manager);
    let mut data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(data[0]["udpForSmallRequests"], true);
    for transport in [Transport::Udp, Transport::Tls] {
        data[0]["transport"] = serde_json::to_value(transport).unwrap();
        assert!(serde_json::from_value::<persistence::StoredAccount>(data[0].clone()).is_err());
    }
    // Resaving in v0.1.0 preserves the credential reference but loses the mixed flag.
    std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let manager = SettingsManager::new(&dir).unwrap();
    assert!(manager.account_for_registration(&mixed.id).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn protected_profiles_reject_unbound_credentials_and_on_disk_mode_changes() {
    let dir = create_temp_test_dir("calltrix-tls-profile-binding");
    let manager = SettingsManager::new(&dir).unwrap();
    let mut payload = test_account_payload(None);
    payload.transport = Transport::Tls;
    payload.srtp = SrtpMode::Required;
    let created = manager.add_account(payload.clone()).unwrap();
    keychain::save_legacy_password_for_test(&created.id, "legacy-synthetic").unwrap();
    drop(manager);
    let manager = SettingsManager::new(&dir).unwrap();
    assert!(manager.account_for_registration(&created.id).is_err());
    payload.password = Some("bound-synthetic".into());
    manager.update_account(&created.id, payload).unwrap();
    drop(manager);
    let manager = SettingsManager::new(&dir).unwrap();
    let account = manager
        .account_for_registration(&created.id)
        .unwrap()
        .unwrap();
    assert_eq!(account.password, "bound-synthetic");
    let path = manager.accounts_path.clone();
    drop(manager);
    let mut data: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    data[0]["srtp"] = serde_json::to_value(SrtpMode::Disabled).unwrap();
    for transport in [
        Transport::Tls,
        Transport::Udp,
        Transport::Tcp,
        Transport::UdpTcp,
    ] {
        data[0]["transport"] = serde_json::to_value(transport).unwrap();
        std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        let manager = SettingsManager::new(&dir).unwrap();
        assert!(manager.account_for_registration(&created.id).is_err());
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn retained_migration_cleanup_journal_blocks_other_account_transactions() {
    let dir = create_temp_test_dir("calltrix-multi-account-journal-guard");
    let manager = SettingsManager::new(&dir).expect("init manager");
    let first = manager
        .add_account(test_account_payload(None))
        .expect("seed first legacy account");
    let mut second_payload = test_account_payload(None);
    second_payload.username = "1002".to_string();
    second_payload.auth_id = "1002".to_string();
    let second = manager
        .add_account(second_payload)
        .expect("seed second legacy account");
    keychain::save_legacy_password_for_test(&first.id, "first-legacy-secret")
        .expect("seed first legacy slot");
    keychain::save_legacy_password_for_test(&second.id, "second-legacy-secret")
        .expect("seed second legacy slot");
    drop(manager);

    inject_keychain_failure(KeychainOperation::Delete, &first.id, 3);
    let first_restart = SettingsManager::new(&dir).expect("restart with cleanup failure");
    let journal_path = dir.join(CREDENTIAL_TRANSACTION_FILE);
    let retained = std::fs::read(&journal_path).expect("retained first journal");
    let retained_json: serde_json::Value =
        serde_json::from_slice(&retained).expect("parse retained journal");
    assert_eq!(retained_json["accountId"], first.id);
    assert_eq!(retained_json["operation"], "migrate_legacy");

    let add_error = first_restart
        .add_account(test_account_payload(Some("third-secret")))
        .expect_err("retained journal must block another account transaction");
    assert!(add_error
        .to_string()
        .contains("recovery operation is still pending"));
    assert_eq!(
        std::fs::read(&journal_path).expect("journal remains unchanged"),
        retained
    );
    assert!(matches!(
        keychain::load_password_from_keyring_with_retry(
            &second.id,
            &accounts::credential_binding(&second)
        )
        .expect("second legacy slot remains"),
        CredentialRead::Legacy(_)
    ));
    drop(first_restart);

    let second_restart = SettingsManager::new(&dir).expect("retry retained cleanup and migration");
    assert!(!journal_path.exists());
    assert_eq!(
        second_restart
            .get_account(&first.id)
            .expect("first account")
            .password,
        "first-legacy-secret"
    );
    assert_eq!(
        second_restart
            .get_account(&second.id)
            .expect("second account")
            .password,
        "second-legacy-secret"
    );
    second_restart
        .delete_account(&first.id)
        .expect("cleanup first account");
    second_restart
        .delete_account(&second.id)
        .expect("cleanup second account");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn corrupt_accounts_never_authorize_journal_cleanup_across_restarts() {
    let dir = create_temp_test_dir("calltrix-corrupt-account-journal-guard");
    let manager = SettingsManager::new(&dir).expect("init manager");
    let created = manager
        .add_account(test_account_payload(Some("old-synthetic-secret")))
        .expect("seed account");
    let old_ref = manager
        .credential_refs
        .read()
        .get(&created.id)
        .cloned()
        .flatten()
        .expect("old ref");
    let new_ref = keychain::new_credential_ref(&created.id);
    let binding = accounts::credential_binding(&created);
    keychain::save_credential_ref_with_retry(
        &new_ref,
        &created.id,
        &binding,
        "new-synthetic-secret",
    )
    .expect("new recoverable slot");
    let journal_path = dir.join(CREDENTIAL_TRANSACTION_FILE);
    accounts::persist_journal(
        &journal_path,
        &accounts::new_credential_journal(
            &created.id,
            accounts::CredentialTransactionOperation::Replace,
            accounts::CredentialAccountState::PresentRef {
                credential_ref: old_ref.clone(),
            },
            accounts::CredentialAccountState::PresentRef {
                credential_ref: new_ref.clone(),
            },
        ),
    )
    .expect("journal");
    std::fs::write(
        dir.join("accounts.json"),
        r#"[{"credentialRef":"truncated""#,
    )
    .expect("corrupt authoritative accounts");
    drop(manager);

    for _ in 0..2 {
        let restarted = SettingsManager::new(&dir).expect("fail-closed restart");
        assert!(restarted.get_accounts().is_empty());
        assert!(journal_path.exists());
        assert!(matches!(
            keychain::load_credential_ref_with_retry(&old_ref, &created.id, &binding)
                .expect("old slot retained"),
            CredentialRead::Bound(_)
        ));
        assert!(matches!(
            keychain::load_credential_ref_with_retry(&new_ref, &created.id, &binding)
                .expect("new slot retained"),
            CredentialRead::Bound(_)
        ));
        assert!(!dir.join("accounts.json").exists());
        assert!(dir.join("accounts.recovery-required.json").exists());
        drop(restarted);
    }

    let recovery = SettingsManager::new(&dir).expect("open explicit recovery state");
    let replacement = recovery
        .add_account(test_account_payload(None))
        .expect("explicit account creation recovers storage");
    assert!(!journal_path.exists());
    assert!(!dir.join("accounts.recovery-required.json").exists());
    drop(recovery);
    assert!(SettingsManager::new(&dir)
        .expect("restart explicit recovery")
        .get_account(&replacement.id)
        .is_some());

    keychain::delete_credential_ref_with_retry(&old_ref, &created.id).expect("cleanup old");
    keychain::delete_credential_ref_with_retry(&new_ref, &created.id).expect("cleanup new");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn valid_recreated_accounts_override_an_unremovable_stale_recovery_marker() {
    let dir = create_temp_test_dir("calltrix-stale-recovery-marker");
    let marker = dir.join("accounts.recovery-required.json");
    std::fs::create_dir(&marker).expect("create unremovable marker-shaped directory");

    let recovery = SettingsManager::new(&dir).expect("open explicit recovery state");
    assert!(recovery.get_accounts().is_empty());
    let recreated = recovery
        .add_account(test_account_payload(Some("recreated-synthetic-secret")))
        .expect("recreate password-protected account");
    assert!(dir.join("accounts.json").is_file());
    assert!(marker.is_dir());
    drop(recovery);

    for _ in 0..2 {
        let restarted = SettingsManager::new(&dir).expect("load valid recreated accounts");
        let account = restarted
            .get_account(&recreated.id)
            .expect("recreated account remains authoritative");
        assert_eq!(account.password, "recreated-synthetic-secret");
        assert!(marker.is_dir());
        assert!(!restarted
            .get_startup_recovery_notices()
            .iter()
            .any(|notice| notice.kind == "accounts"));
        drop(restarted);
    }

    let final_manager = SettingsManager::new(&dir).expect("final restart");
    final_manager
        .delete_account(&recreated.id)
        .expect("cleanup recreated account");
    std::fs::remove_dir(&marker).expect("remove marker directory");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn corrupt_journal_is_redacted_without_deleting_unknown_slots() {
    let dir = create_temp_test_dir("calltrix-corrupt-credential-journal");
    let manager = SettingsManager::new(&dir).expect("init manager");
    let created = manager
        .add_account(test_account_payload(Some("old-synthetic-secret")))
        .expect("seed account");
    let old_ref = manager
        .credential_refs
        .read()
        .get(&created.id)
        .cloned()
        .flatten()
        .expect("old ref");
    let unknown_ref = keychain::new_credential_ref(&created.id);
    let binding = accounts::credential_binding(&created);
    keychain::save_credential_ref_with_retry(
        &unknown_ref,
        &created.id,
        &binding,
        "unknown-synthetic-secret",
    )
    .expect("unknown slot");
    let journal_path = dir.join(CREDENTIAL_TRANSACTION_FILE);
    let mut journal = serde_json::to_value(accounts::new_credential_journal(
        &created.id,
        accounts::CredentialTransactionOperation::Replace,
        accounts::CredentialAccountState::PresentRef {
            credential_ref: old_ref,
        },
        accounts::CredentialAccountState::PresentRef {
            credential_ref: unknown_ref.clone(),
        },
    ))
    .expect("serialize journal");
    journal.as_object_mut().expect("journal object").insert(
        "password".to_string(),
        serde_json::json!("must-not-be-quarantined"),
    );
    std::fs::write(&journal_path, journal.to_string()).expect("corrupt journal");
    drop(manager);

    let restarted = SettingsManager::new(&dir).expect("restart with corrupt journal");
    assert!(!journal_path.exists());
    let quarantine = dir.join("account-credential-transaction.invalid.redacted.json");
    let quarantine = std::fs::read_to_string(quarantine).expect("redacted quarantine");
    assert!(!quarantine.contains("password"));
    assert!(!quarantine.contains("must-not-be-quarantined"));
    assert!(matches!(
        keychain::load_credential_ref_with_retry(&unknown_ref, &created.id, &binding)
            .expect("unknown slot retained"),
        CredentialRead::Bound(_)
    ));
    restarted
        .delete_account(&created.id)
        .expect("cleanup account");
    keychain::delete_credential_ref_with_retry(&unknown_ref, &created.id)
        .expect("cleanup unknown slot");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn private_settings_artifacts_use_owner_only_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let dir = create_temp_test_dir("calltrix-private-file-mode");
    let manager = SettingsManager::new(&dir).expect("init manager");
    manager
        .add_account(test_account_payload(None))
        .expect("persist accounts");
    manager
        .update_settings(AppSettings::default())
        .expect("persist settings");
    append_keychain_recovery_note(
        &dir.join(KEYCHAIN_RECOVERY_FILE),
        KeychainRecoveryStage::StartupRead,
    );
    std::fs::write(dir.join("settings.json"), "{invalid-json").expect("corrupt private settings");
    drop(manager);
    let _recovered = SettingsManager::new(&dir).expect("quarantine private settings");
    let quarantine = redacted_quarantines(&dir, "settings")
        .into_iter()
        .next()
        .expect("settings quarantine");
    for path in [
        dir.join("accounts.json"),
        dir.join("settings.json"),
        dir.join(KEYCHAIN_RECOVERY_FILE),
        quarantine,
    ] {
        assert_eq!(
            std::fs::metadata(path)
                .expect("private file metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(windows)]
fn assert_protected_dacl(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::{
        GetFileSecurityW, GetSecurityDescriptorControl, DACL_SECURITY_INFORMATION,
        SE_DACL_PROTECTED,
    };

    let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut required = 0u32;
    // SAFETY: the path is NUL-terminated; this first call only queries size.
    unsafe {
        GetFileSecurityW(
            wide_path.as_ptr(),
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            0,
            &mut required,
        );
    }
    assert!(required > 0);
    let mut descriptor = vec![0u8; required as usize];
    // SAFETY: the descriptor buffer has the size requested by Windows.
    let loaded = unsafe {
        GetFileSecurityW(
            wide_path.as_ptr(),
            DACL_SECURITY_INFORMATION,
            descriptor.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    };
    assert_ne!(loaded, 0, "read protected file security descriptor");
    let mut control = 0u16;
    let mut revision = 0u32;
    // SAFETY: descriptor contains a security descriptor returned by Windows.
    let inspected = unsafe {
        GetSecurityDescriptorControl(descriptor.as_mut_ptr().cast(), &mut control, &mut revision)
    };
    assert_ne!(inspected, 0, "inspect security descriptor control flags");
    assert_ne!(control & SE_DACL_PROTECTED, 0);
}

#[cfg(windows)]
#[test]
fn private_settings_file_has_a_protected_dacl_and_remains_owner_accessible() {
    let dir = create_temp_test_dir("calltrix-private-windows-dacl");
    let manager = SettingsManager::new(&dir).expect("init manager");
    manager
        .update_settings(AppSettings::default())
        .expect("persist protected settings");
    let settings_path = dir.join("settings.json");
    assert_protected_dacl(&settings_path);
    let mut updated = manager.get_settings();
    updated.source_port = 5079;
    manager
        .update_settings(updated)
        .expect("owner can rewrite protected settings");
    assert!(std::fs::read(&settings_path).is_ok());
    let _ = std::fs::remove_dir_all(dir);
}
