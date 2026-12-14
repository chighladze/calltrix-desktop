//! Call control, recording, and audio-level commands.

use super::prelude::*;
use crate::audio::MicMonitor;
use crate::sip::validation::{
    apply_dialing_prefix, normalize_dial_target, normalize_transfer_target, validate_dtmf_digits,
};
use crate::sip::EndCallRequest;
use tauri::Emitter;

fn build_standalone_mic_monitor(settings: &AppSettings) -> Result<MicMonitor, String> {
    let input_device_id =
        (!settings.audio_input_device.is_empty()).then_some(settings.audio_input_device.as_str());
    let output_device_id =
        (!settings.audio_output_device.is_empty()).then_some(settings.audio_output_device.as_str());

    MicMonitor::start(
        input_device_id,
        output_device_id,
        settings.volume_input,
        settings.volume_output,
        settings.mic_amplification,
    )
}

/// Drop the standalone monitor outside its mutex so cpal teardown cannot hold
/// the shared AppState lock.
fn drop_standalone_mic_monitor(state: &AppState) -> bool {
    let gate = std::sync::Arc::clone(&state.mic_monitor.lock().driver_gate);
    let _driver = gate.lock();
    let monitor = state.mic_monitor.lock().stop();
    let was_running = monitor.is_some();
    drop(monitor);
    was_running
}

/// Called with the monitor state locked after all driver opens have completed.
/// Stopping loopback only changes an atomic; rejected monitors are dropped by
/// the caller after releasing the state lock.
fn prepare_standalone_monitor_commit<M>(
    state: &mut crate::audio::MicMonitorState,
    generation: u64,
    call_owns_audio: bool,
    monitor: &mut M,
    stop_loopback: impl FnOnce(&mut M),
) -> bool {
    if !state.complete_open(generation, call_owns_audio) {
        return false;
    }
    // stop_mic_loopback can run while a replacement monitor is still local to
    // the worker. The earlier request snapshot cannot authorize playback now.
    if !state.loopback_requested {
        stop_loopback(monitor);
    }
    state.opened();
    true
}

fn recover_standalone_mic_monitor(
    sip: &crate::sip::SipEngine,
    settings: &crate::settings::SettingsManager,
    monitor_state: &parking_lot::Mutex<crate::audio::MicMonitorState>,
) -> Result<(), String> {
    let gate = std::sync::Arc::clone(&monitor_state.lock().driver_gate);
    let Some(_driver) = gate.try_lock() else {
        return Ok(());
    };
    let call_owns_audio =
        || sip.is_call_media_setup_in_progress() || sip.has_call_media_ownership();
    let settings = settings.get_settings();
    let now = std::time::Instant::now();
    let (selection_stale, probe_defaults) = {
        let mut state = monitor_state.lock();
        if call_owns_audio() {
            let stale = state.stop();
            drop(state);
            drop(stale);
            return Ok(());
        }
        let stale =
            state.update_devices(&settings.audio_input_device, &settings.audio_output_device);
        let probe = state.default_device_probe(
            now,
            &settings.audio_input_device,
            &settings.audio_output_device,
        );
        (stale, probe)
    };
    let defaults = probe_defaults.map(|(watch_input, watch_output)| {
        let (input, output) = crate::audio::current_default_device_names(watch_input, watch_output);
        (input, output, watch_input, watch_output)
    });
    let (generation, default_stale, unhealthy) = {
        let mut state = monitor_state.lock();
        if call_owns_audio() {
            (None, state.stop(), None)
        } else {
            let default_stale = defaults.and_then(|(input, output, watch_input, watch_output)| {
                state.update_default_devices(input, output, watch_input, watch_output)
            });
            let generation = state.begin_open(now, false);
            let unhealthy = if generation.is_some() {
                state.monitor.take()
            } else {
                None
            };
            (generation, default_stale, unhealthy)
        }
    };
    // Device construction and destruction hold only the dedicated driver gate.
    // The shared state mutex and all SIP locks are released first.
    drop(selection_stale);
    drop(default_stale);
    drop(unhealthy);
    let Some(generation) = generation else {
        return Ok(());
    };
    let result = build_standalone_mic_monitor(&settings);
    let mut state = monitor_state.lock();
    if !state.complete_open(generation, call_owns_audio()) {
        drop(state);
        drop(result);
        return Ok(());
    }
    let loopback_requested = state.loopback_requested;
    drop(state);
    match result {
        Ok(mut monitor) => {
            if loopback_requested {
                if let Err(error) = monitor.start_loopback() {
                    monitor_state.lock().recovery_pending = true;
                    return Err(error);
                }
            }
            let mut state = monitor_state.lock();
            // The driver gate fences stop/reconfigure/media claim through commit.
            if !prepare_standalone_monitor_commit(
                &mut state,
                generation,
                call_owns_audio(),
                &mut monitor,
                MicMonitor::stop_loopback,
            ) {
                drop(state);
                drop(monitor);
                return Ok(());
            }
            state.monitor = Some(monitor);
            Ok(())
        }
        Err(error) => {
            monitor_state.lock().recovery_pending = true;
            Err(error)
        }
    }
}

async fn recover_standalone_monitor(state: &AppState) -> Result<(), String> {
    let sip = std::sync::Arc::clone(&state.sip);
    let settings = std::sync::Arc::clone(&state.settings);
    let monitor = std::sync::Arc::clone(&state.mic_monitor);
    tauri::async_runtime::spawn_blocking(move || {
        recover_standalone_mic_monitor(&sip, &settings, &monitor)
    })
    .await
    .map_err(|_| "Microphone control worker failed".to_string())?
}

async fn ensure_standalone_mic_monitor(state: &AppState) -> Result<(), String> {
    state.mic_monitor.lock().request();
    recover_standalone_monitor(state).await
}

fn resolve_mic_level<F>(rtp_level: Option<f32>, standalone_level: F) -> f32
where
    F: FnOnce() -> Option<f32>,
{
    rtp_level.or_else(standalone_level).unwrap_or(0.0)
}

#[tauri::command]
pub(crate) async fn make_call(
    state: State<'_, AppState>,
    number: String,
    account_id: String,
    enable_video: Option<bool>,
) -> Result<u32, String> {
    if enable_video.unwrap_or(false) {
        return Err(crate::capabilities::WINDOWS_ALPHA_VIDEO_ERROR.to_string());
    }
    validate_account_id(&account_id)?;
    let number = normalize_dial_target(&number)?;
    let account = state
        .settings
        .get_account(&account_id)
        .ok_or_else(account_not_found_error)?;
    let number = apply_dialing_prefix(&number, &account.dialing_prefix)?;
    let settings = state.settings.get_settings();
    if settings.single_call_mode
        && (state.sip.is_call_media_setup_in_progress() || state.sip.has_call_media_ownership())
    {
        return Err("Single-call mode does not allow another active call".to_string());
    }
    let had_standalone_monitor = drop_standalone_mic_monitor(state.inner());
    let result = state
        .sip
        .make_call(&number, &account, &settings, false)
        .await;
    if result.is_err() && had_standalone_monitor {
        if let Err(error) = ensure_standalone_mic_monitor(state.inner()).await {
            let _ = error;
            warn!("[AUDIO] Microphone monitor recovery is pending after call setup failure");
        }
    }
    result
}

fn control_window_source(window: &WebviewWindow, call_id: u32) -> Result<CallActionSource, String> {
    ensure_window_can_control_call(window, call_id)?;
    Ok(if window.label() == "main" {
        CallActionSource::MainWindow
    } else {
        CallActionSource::IncomingWindow
    })
}

// Only the kind of input can be supplied by a renderer. Window identity is
// derived from the authenticated Tauri caller; peer and auto-answer are native.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AnswerTrigger {
    Hotkey,
}

fn hangup_request(
    window_source: CallActionSource,
    trigger: Option<HangupTrigger>,
) -> Result<EndCallRequest, String> {
    use CallActionSource::{Application, IncomingWindow, MainWindow};
    match (window_source, trigger) {
        (MainWindow, Some(HangupTrigger::Application)) => Ok(EndCallRequest::Hangup(Application)),
        (MainWindow, None) => Ok(EndCallRequest::Hangup(MainWindow)),
        // A popup only owns Decline, even for an older renderer without a hint.
        (IncomingWindow, None) | (IncomingWindow | MainWindow, Some(HangupTrigger::Decline)) => {
            Ok(EndCallRequest::Decline(window_source))
        }
        _ => Err("This window cannot end the requested call".into()),
    }
}

#[tauri::command]
pub(crate) async fn answer_call(
    window: WebviewWindow,
    state: State<'_, AppState>,
    call_id: u32,
    enable_video: Option<bool>,
    source: Option<AnswerTrigger>,
    audio: Option<AnswerAudioPreferences>,
) -> Result<(), String> {
    let window_source = control_window_source(&window, call_id)?;
    if enable_video.unwrap_or(false) {
        return Err(crate::capabilities::WINDOWS_ALPHA_VIDEO_ERROR.to_string());
    }
    if state.sip.incoming_answer_completed(call_id)? {
        return Ok(());
    }
    let source = match source {
        Some(AnswerTrigger::Hotkey) => CallActionSource::Hotkey,
        None => window_source,
    };
    let settings = state.settings.get_settings();
    if settings.single_call_mode && state.sip.has_other_call_media_ownership(call_id) {
        return Err("Single-call mode does not allow another active call".to_string());
    }
    let had_standalone_monitor = drop_standalone_mic_monitor(state.inner());
    let result = state
        .sip
        .answer_call(call_id, &settings, false, source, audio.unwrap_or_default())
        .await;
    if result.is_err() && had_standalone_monitor {
        if let Err(error) = ensure_standalone_mic_monitor(state.inner()).await {
            let _ = error;
            warn!("[AUDIO] Microphone monitor recovery is pending after answer failure");
        }
    }
    result
}

#[tauri::command]
pub(crate) async fn hangup_call(
    window: WebviewWindow,
    state: State<'_, AppState>,
    call_id: u32,
    source: Option<HangupTrigger>,
) -> Result<(), String> {
    let request = hangup_request(control_window_source(&window, call_id)?, source)?;
    state.sip.end_call(call_id, request)
}

#[tauri::command]
pub(crate) async fn hold_call(
    state: State<'_, AppState>,
    call_id: u32,
    hold: bool,
) -> Result<(), String> {
    state.sip.hold_call(call_id, hold).await
}

#[tauri::command]
pub(crate) async fn mute_call(
    state: State<'_, AppState>,
    call_id: u32,
    muted: bool,
) -> Result<(), String> {
    state.sip.mute_call(call_id, muted)
}

#[tauri::command]
pub(crate) async fn set_call_output_muted(
    state: State<'_, AppState>,
    call_id: u32,
    muted: bool,
) -> Result<(), String> {
    state.sip.set_call_output_muted(call_id, muted)
}

#[tauri::command]
pub(crate) async fn transfer_call(
    state: State<'_, AppState>,
    mut payload: TransferPayload,
) -> Result<(), String> {
    if payload.attended {
        return Err("Attended transfer is not supported".to_string());
    }
    payload.target_number = normalize_transfer_target(&payload.target_number)?;
    state.sip.transfer_call(&payload).await
}

#[tauri::command]
pub(crate) async fn redirect_incoming_call(
    window: WebviewWindow,
    state: State<'_, AppState>,
    mut payload: IncomingRedirectPayload,
) -> Result<(), String> {
    let source = control_window_source(&window, payload.call_id)?;
    payload.target_number = normalize_transfer_target(&payload.target_number)?;
    state.sip.redirect_incoming_call(&payload, source)
}

#[tauri::command]
pub(crate) async fn send_dtmf(
    state: State<'_, AppState>,
    payload: DtmfPayload,
) -> Result<(), String> {
    validate_dtmf_digits(&payload.digits)?;
    state.sip.send_dtmf(&payload)
}

#[tauri::command]
pub(crate) async fn get_call_history(
    state: State<'_, AppState>,
    limit: Option<u32>,
) -> Result<Vec<CallRecord>, String> {
    state.db.get_call_history(limit).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn clear_call_history(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    state.history_writer.clear().await?;
    let _ = app.emit_to("main", "call-history-updated", ());
    Ok(())
}

#[tauri::command]
pub(crate) async fn delete_call_record(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    state.history_writer.delete(id).await?;
    let _ = app.emit_to("main", "call-history-updated", ());
    Ok(())
}

#[tauri::command]
pub(crate) async fn get_active_calls(
    state: State<'_, AppState>,
) -> Result<Vec<ActiveCall>, String> {
    Ok(state.sip.get_active_calls())
}

#[tauri::command]
pub(crate) async fn get_incoming_call_details(
    window: WebviewWindow,
    state: State<'_, AppState>,
    call_id: u32,
) -> Result<IncomingCallEvent, String> {
    ensure_window_can_control_call(&window, call_id)?;
    state
        .sip
        .get_incoming_call_details(call_id)
        .ok_or_else(|| "Incoming call is no longer available".to_string())
}

#[tauri::command]
pub(crate) async fn get_incoming_call_status(
    window: WebviewWindow,
    state: State<'_, AppState>,
    call_id: u32,
) -> Result<Option<IncomingCallStatus>, String> {
    ensure_window_can_control_call(&window, call_id)?;
    validate_incoming_call_status_id(call_id)?;
    Ok(state.sip.get_incoming_call_status(call_id))
}

#[tauri::command]
pub(crate) async fn get_call_quality_diagnostics(
    state: State<'_, AppState>,
) -> Result<Vec<CallQualityDiagnostics>, String> {
    Ok(state.sip.get_call_quality_diagnostics())
}

#[tauri::command]
pub(crate) async fn start_recording(
    state: State<'_, AppState>,
    call_id: u32,
) -> Result<String, String> {
    crate::capabilities::ensure_local_recording_available()?;
    let settings = state.settings.get_settings();
    let recording_format = settings.recording_format.clone();
    let mut path = settings.recording_path.clone();
    if path.is_empty() {
        // Default to app data dir / recordings
        if let Ok(data_dir) = std::env::var("APPDATA") {
            path = format!("{data_dir}\\calltrix\\recordings");
        } else {
            path = "recordings".to_string();
        }
    }
    state.sip.start_recording(call_id, &path, recording_format)
}

#[tauri::command]
pub(crate) async fn stop_recording(state: State<'_, AppState>, call_id: u32) -> Result<(), String> {
    state.sip.stop_recording(call_id)
}

#[tauri::command]
pub(crate) async fn poll_call_events(
    state: State<'_, AppState>,
) -> Result<Vec<CallStateEvent>, String> {
    Ok(state.sip.poll_events())
}

#[tauri::command]
pub(crate) async fn toggle_video_call(
    _state: State<'_, AppState>,
    _call_id: u32,
    _enable: bool,
) -> Result<(), String> {
    Err(crate::capabilities::WINDOWS_ALPHA_VIDEO_ERROR.to_string())
}

#[tauri::command]
pub(crate) async fn get_mic_level(state: State<'_, AppState>) -> Result<f32, String> {
    if let Some(level) = state.sip.get_active_mic_level() {
        return Ok(level);
    }
    // Recovery is bounded by MicMonitorState and never starts after stop.
    let _ = recover_standalone_monitor(state.inner()).await;
    Ok(resolve_mic_level(state.sip.get_active_mic_level(), || {
        state
            .mic_monitor
            .lock()
            .monitor
            .as_ref()
            .map(MicMonitor::get_level)
    }))
}

#[tauri::command]
pub(crate) async fn get_speaker_level(state: State<'_, AppState>) -> Result<f32, String> {
    Ok(state.sip.get_speaker_level())
}

#[tauri::command]
pub(crate) async fn start_mic_monitor(state: State<'_, AppState>) -> Result<(), String> {
    ensure_standalone_mic_monitor(state.inner()).await
}

#[tauri::command]
pub(crate) async fn stop_mic_monitor(state: State<'_, AppState>) -> Result<(), String> {
    // Cancel immediately before waiting for a possibly pending driver open.
    let generation = state.mic_monitor.lock().cancel_request();
    let monitor = std::sync::Arc::clone(&state.mic_monitor);
    tauri::async_runtime::spawn_blocking(move || {
        let gate = std::sync::Arc::clone(&monitor.lock().driver_gate);
        let _driver = gate.lock();
        let stale = monitor.lock().finish_cancel(generation);
        drop(stale);
    })
    .await
    .map_err(|_| "Microphone control worker failed".to_string())?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn start_mic_loopback(state: State<'_, AppState>) -> Result<(), String> {
    if state.sip.is_call_media_setup_in_progress() || state.sip.has_call_media_ownership() {
        drop_standalone_mic_monitor(state.inner());
        return Err("Microphone test is unavailable during an active call".to_string());
    }
    let request = state.mic_monitor.lock().request_loopback();
    if let Err(error) = ensure_standalone_mic_monitor(state.inner()).await {
        state
            .mic_monitor
            .lock()
            .cancel_failed_loopback_request(request);
        return Err(error);
    }
    let sip = std::sync::Arc::clone(&state.sip);
    let monitor_state = std::sync::Arc::clone(&state.mic_monitor);
    let result = tauri::async_runtime::spawn_blocking(move || {
        let gate = std::sync::Arc::clone(&monitor_state.lock().driver_gate);
        let _driver = gate.lock();
        if sip.is_call_media_setup_in_progress() || sip.has_call_media_ownership() {
            let monitor = monitor_state.lock().stop();
            drop(monitor);
            return Err("Microphone test is unavailable during an active call".to_string());
        }
        let mut state = monitor_state.lock();
        if !state.has_loopback_request(request) {
            return Ok(());
        }
        let mut monitor = state
            .monitor
            .take()
            .ok_or_else(|| "Microphone monitor is not available".to_string())?;
        drop(state);
        let result = monitor.start_loopback();
        let mut state = monitor_state.lock();
        if !state.has_loopback_request(request) {
            monitor.stop_loopback();
        }
        state.monitor = Some(monitor);
        result
    })
    .await
    .map_err(|_| "Microphone control worker failed".to_string())
    .and_then(|result| result);
    if result.is_err() {
        state
            .mic_monitor
            .lock()
            .cancel_failed_loopback_request(request);
    }
    result
}

#[tauri::command]
pub(crate) async fn stop_mic_loopback(state: State<'_, AppState>) -> Result<(), String> {
    let mut monitor_state = state.mic_monitor.lock();
    monitor_state.cancel_loopback();
    Ok(())
}

fn validate_incoming_call_status_id(call_id: u32) -> Result<(), String> {
    if call_id == 0 {
        Err("Invalid call identifier".to_string())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{
        prepare_standalone_monitor_commit, resolve_mic_level, validate_incoming_call_status_id,
    };
    use crate::commands::window_label_can_control_call;

    #[test]
    fn call_control_accepts_only_hints_available_to_that_renderer() {
        use super::{hangup_request, AnswerTrigger, EndCallRequest, HangupTrigger};
        use crate::models::CallActionSource::{Application, IncomingWindow, MainWindow};

        assert!(serde_json::from_str::<AnswerTrigger>(r#""hotkey""#).is_ok());
        assert!(serde_json::from_str::<HangupTrigger>(r#""application""#).is_ok());
        for reserved in ["autoAnswer", "remotePeer", "incomingWindow", "mainWindow"] {
            let value = serde_json::Value::from(reserved);
            assert!(serde_json::from_value::<AnswerTrigger>(value.clone()).is_err());
            assert!(serde_json::from_value::<HangupTrigger>(value).is_err());
        }
        assert_eq!(
            hangup_request(IncomingWindow, None),
            Ok(EndCallRequest::Decline(IncomingWindow))
        );
        assert_eq!(
            hangup_request(MainWindow, None),
            Ok(EndCallRequest::Hangup(MainWindow))
        );
        for source in [MainWindow, IncomingWindow] {
            assert_eq!(
                hangup_request(source, Some(HangupTrigger::Decline)),
                Ok(EndCallRequest::Decline(source))
            );
        }
        assert_eq!(
            hangup_request(MainWindow, Some(HangupTrigger::Application)),
            Ok(EndCallRequest::Hangup(Application))
        );
        assert!(hangup_request(IncomingWindow, Some(HangupTrigger::Application)).is_err());
    }

    #[test]
    fn loopback_stop_during_recovery_open_keeps_the_committed_monitor_silent() {
        struct Playback {
            audible: bool,
        }
        let mut state = crate::audio::MicMonitorState::default();
        state.request();
        state.loopback_requested = true;
        let generation = state.begin_open(std::time::Instant::now(), false).unwrap();
        assert!(state.complete_open(generation, false));
        let requested_before_driver_open = state.loopback_requested;

        // The opening worker owns the replacement locally; stop cannot find
        // it in the shared state. Driver completion still reflects the old
        // request, just as when stop arrives during a blocking device open.
        assert!(state.monitor.is_none());
        state.loopback_requested = false;
        let mut replacement = Playback {
            audible: requested_before_driver_open,
        };
        assert!(prepare_standalone_monitor_commit(
            &mut state,
            generation,
            false,
            &mut replacement,
            |playback| playback.audible = false,
        ));
        assert!(!replacement.audible);
    }

    #[test]
    fn recovery_commit_preserves_requested_loopback_and_rejects_retired_generation() {
        let mut state = crate::audio::MicMonitorState::default();
        state.request();
        state.loopback_requested = true;
        let generation = state.begin_open(std::time::Instant::now(), false).unwrap();
        let mut audible = true;
        assert!(prepare_standalone_monitor_commit(
            &mut state,
            generation,
            false,
            &mut audible,
            |value| *value = false,
        ));
        assert!(audible);
        state.cancel_request();
        assert!(!prepare_standalone_monitor_commit(
            &mut state,
            generation,
            false,
            &mut audible,
            |_| panic!("retired open cannot commit"),
        ));
    }

    #[test]
    fn active_rtp_zero_level_does_not_read_standalone_monitor() {
        let fallback_read = Cell::new(false);
        let level = resolve_mic_level(Some(0.0), || {
            fallback_read.set(true);
            Some(0.8)
        });

        assert_eq!(level, 0.0);
        assert!(!fallback_read.get());
    }

    #[test]
    fn standalone_level_is_used_only_without_active_rtp() {
        assert_eq!(resolve_mic_level(None, || Some(0.42)), 0.42);
        assert_eq!(resolve_mic_level(None, || None), 0.0);
    }

    #[test]
    fn incoming_call_status_rejects_zero_call_id() {
        assert_eq!(
            validate_incoming_call_status_id(0),
            Err("Invalid call identifier".to_string())
        );
        assert!(validate_incoming_call_status_id(1).is_ok());
    }

    #[test]
    fn incoming_call_status_uses_exact_window_label_ownership() {
        assert!(window_label_can_control_call("incoming-call-42", 42));
        assert!(!window_label_can_control_call("incoming-call-41", 42));
        assert!(!window_label_can_control_call("untrusted", 42));

        // The shared handler policy permits the main window, but the command
        // remains absent from the main capability permission below.
        assert!(window_label_can_control_call("main", 42));
    }

    #[test]
    fn incoming_call_status_permission_is_popup_only() {
        let popup_permission = include_str!("../../permissions/incoming-call-commands.toml");
        let main_permission = include_str!("../../permissions/main-commands.toml");
        let popup_capability: serde_json::Value =
            serde_json::from_str(include_str!("../../capabilities/incoming-call.json"))
                .expect("incoming-call capability");

        assert!(popup_permission.contains("get_incoming_call_status"));
        assert!(!popup_permission.contains("get_active_calls"));
        assert!(!main_permission.contains("get_incoming_call_status"));
        assert_eq!(
            popup_capability["windows"],
            serde_json::json!(["incoming-call-*"])
        );
        assert!(popup_capability["permissions"]
            .as_array()
            .expect("permissions array")
            .contains(&serde_json::json!("incoming-call-commands")));
    }

    #[test]
    fn main_permission_denies_recording_start_but_preserves_cleanup() {
        let main_permission = include_str!("../../permissions/main-commands.toml");

        assert!(!main_permission.contains("\"start_recording\""));
        assert!(main_permission.contains("\"stop_recording\""));
    }

    #[test]
    fn no_window_capability_directly_grants_recording_start() {
        let capabilities_dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");

        for entry in std::fs::read_dir(capabilities_dir).expect("read Tauri capabilities directory")
        {
            let path = entry.expect("read Tauri capability entry").path();
            if path.extension().and_then(std::ffi::OsStr::to_str) != Some("json") {
                continue;
            }

            let capability =
                std::fs::read_to_string(&path).expect("read Tauri capability JSON file");
            assert!(
                !capability.contains("allow-start-recording")
                    && !capability.contains("\"start_recording\""),
                "{} directly grants local recording start",
                path.display()
            );
        }
    }
}
