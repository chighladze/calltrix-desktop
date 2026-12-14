//! Application settings and audio-device commands.

use super::prelude::*;

#[tauri::command]
pub(crate) async fn get_settings(state: State<'_, AppState>) -> Result<AppSettings, String> {
    Ok(state.settings.get_settings())
}

#[tauri::command]
pub(crate) async fn get_answer_hotkey(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let label = window.label();
    let popup_id_is_valid = label
        .strip_prefix("incoming-call-")
        .is_some_and(|value| !value.is_empty() && value.chars().all(|ch| ch.is_ascii_digit()));
    if label != "main" && !popup_id_is_valid {
        return Err("This window is not authorized to read the answer shortcut".to_string());
    }
    Ok(state.settings.get_settings().answer_hotkey)
}

#[tauri::command]
pub(crate) async fn get_startup_recovery_notices(
    state: State<'_, AppState>,
) -> Result<Vec<StartupRecoveryNotice>, String> {
    Ok(state.startup_recovery_notices.read().clone())
}

#[tauri::command]
pub(crate) async fn update_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    crate::capabilities::validate_app_settings_capabilities(&settings)?;
    let runtime_settings = state
        .settings
        .update_settings(settings)
        .map_err(|e| e.to_string())?;

    apply_runtime_settings(&app, &state, &runtime_settings);
    Ok(runtime_settings)
}

#[tauri::command]
pub(crate) async fn patch_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    patch: serde_json::Map<String, serde_json::Value>,
) -> Result<AppSettings, String> {
    crate::capabilities::validate_settings_patch_capabilities(&patch)?;
    let runtime_settings = state
        .settings
        .patch_settings(patch)
        .map_err(|e| e.to_string())?;

    apply_runtime_settings(&app, &state, &runtime_settings);
    Ok(runtime_settings)
}

fn apply_runtime_settings(
    app: &AppHandle,
    state: &State<'_, AppState>,
    runtime_settings: &AppSettings,
) {
    if let Some(window) = app.get_webview_window("main") {
        if let Err(e) = window.set_always_on_top(runtime_settings.always_on_top) {
            warn!("[APP] Failed to apply always_on_top at runtime: {}", e);
        }
    }

    state.sip.apply_audio_devices_to_active_calls(
        &runtime_settings.audio_input_device,
        &runtime_settings.audio_output_device,
    );
    state.sip.apply_audio_levels_to_active_calls(
        runtime_settings.volume_output,
        runtime_settings.volume_input,
        runtime_settings.mic_amplification,
    );

    // Sync volume levels to the mic monitor (loopback test)
    let gate = state.mic_monitor.lock().driver_gate.clone();
    let _driver = gate.lock();
    let previous = state.mic_monitor.lock().update_devices(
        &runtime_settings.audio_input_device,
        &runtime_settings.audio_output_device,
    );
    drop(previous);
    if let Some(monitor) = state.mic_monitor.lock().monitor.as_ref() {
        monitor.set_volumes(
            runtime_settings.volume_input,
            runtime_settings.volume_output,
            runtime_settings.mic_amplification,
        );
    }
}

#[tauri::command]
pub(crate) async fn get_audio_devices() -> Result<Vec<AudioDevice>, String> {
    Ok(crate::audio::get_audio_devices())
}
