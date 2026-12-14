const COMMANDS: &[&str] = &[
    "get_accounts",
    "add_account",
    "update_account",
    "delete_account",
    "register_account",
    "unregister_account",
    "get_registration_status",
    "make_call",
    "answer_call",
    "hangup_call",
    "hold_call",
    "mute_call",
    "set_call_output_muted",
    "transfer_call",
    "redirect_incoming_call",
    "send_dtmf",
    "get_call_history",
    "get_my_day",
    "get_completed_call_report",
    "export_completed_call_report",
    "clear_call_history",
    "delete_call_record",
    "get_active_calls",
    "get_incoming_call_details",
    "get_incoming_call_status",
    "get_call_quality_diagnostics",
    "start_recording",
    "stop_recording",
    "poll_call_events",
    "toggle_video_call",
    "get_mic_level",
    "get_speaker_level",
    "start_mic_monitor",
    "stop_mic_monitor",
    "start_mic_loopback",
    "stop_mic_loopback",
    "get_contacts",
    "add_contact",
    "update_contact",
    "delete_contact",
    "search_contacts",
    "get_settings",
    "get_answer_hotkey",
    "get_startup_recovery_notices",
    "update_settings",
    "patch_settings",
    "get_audio_devices",
    "get_log_directory",
    "open_log_directory",
    "export_diagnostics_bundle",
    "toggle_always_on_top",
    "window_minimize",
    "window_maximize",
    "window_close",
    "place_call_popup",
    "report_call_popup_lifecycle",
    "restore_main_window_position",
    "open_notes_window",
    "get_notes_window_open",
    "toggle_notes_window",
    "take_pending_operator_note_context",
    "set_notes_window_always_on_top",
    "notes_window_minimize",
    "notes_window_close",
    "get_notes_theme",
    "list_operator_notes",
    "create_operator_note",
    "update_operator_note",
    "set_operator_note_completed",
    "delete_operator_note",
    "get_operator_note_summary",
    "send_message",
    "get_messages",
    "get_message_threads",
    "delete_message_thread",
    "mark_messages_read",
    "retry_message",
    "subscribe_presence",
    "create_conference",
    "add_to_conference",
    "remove_from_conference",
    "export_contacts",
    "import_contacts",
    "export_call_history",
];

fn git_output(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout)
        .ok()
        .map(|s| s.trim().to_owned())
}

fn emit_source_revision() {
    // Follow the worktree's HEAD and branch, including repos using packed refs.
    // Source archives without Git still have the exact executable fingerprint.
    if git_output(&["rev-parse", "--show-prefix"]).as_deref() != Some("src-tauri/") {
        return;
    }
    let mut refs = vec!["HEAD".to_owned(), "packed-refs".to_owned()];
    if let Some(branch) = git_output(&["symbolic-ref", "--quiet", "HEAD"]) {
        refs.push(branch);
    }
    for reference in refs {
        if let Some(path) = git_output(&["rev-parse", "--git-path", &reference]) {
            let path = std::path::Path::new(&path);
            if path.is_file() {
                println!("cargo:rerun-if-changed={}", path.display());
            } else if reference != "packed-refs" {
                if let Some(parent) = path.parent().filter(|dir| dir.is_dir()) {
                    println!("cargo:rerun-if-changed={}", parent.display());
                }
            }
        }
    }
    if let Some(revision) = git_output(&["rev-parse", "--verify", "HEAD"]) {
        if matches!(revision.len(), 40 | 64) && revision.bytes().all(|b| b.is_ascii_hexdigit()) {
            println!("cargo:rustc-env=CALLTRIX_SOURCE_REVISION={revision}");
        }
    }
}

fn main() {
    emit_source_revision();
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("failed to build Tauri application manifest")
}
