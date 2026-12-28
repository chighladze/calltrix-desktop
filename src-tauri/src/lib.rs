// Calltrix — Cross-platform SIP softphone
//
// Library entry point: Tauri plugin registration, command handlers, app setup.

mod audio;
mod call_history;
mod capabilities;
mod commands;
mod db;
mod error;
mod models;
mod my_day;
mod profile;
mod recording;
mod reminders;
mod rtp;
mod runtime_diagnostics;
mod settings;
mod sip;
mod timestamps;

use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, SystemTime},
};

use parking_lot::{Mutex, RwLock};
use tauri::{Emitter, Manager};
use tracing::{info, warn};

use audio::MicMonitorState;
use commands::*;
use db::Database;
#[allow(unused_imports)]
use error::AppResult;
use models::*;
use reminders::ReminderRuntime;
use settings::SettingsManager;
use sip::{SipEngine, SipEvent};

// ─── App State ────────────────────────────────────────────

pub struct AppState {
    db: Arc<Database>,
    settings: Arc<SettingsManager>,
    sip: Arc<SipEngine>,
    account_command_lock: tokio::sync::Mutex<()>,
    mic_monitor: Arc<Mutex<MicMonitorState>>,
    history_writer: Arc<call_history::HistoryWriter>,
    my_day: Arc<my_day::MyDayTracker>,
    runtime_diagnostics: Arc<runtime_diagnostics::RuntimeDiagnostics>,
    startup_recovery_notices: Arc<RwLock<Vec<StartupRecoveryNotice>>>,
    reminders: Arc<ReminderRuntime>,
    pending_operator_note_contexts: Arc<Mutex<VecDeque<OperatorNoteContext>>>,
    approved_operator_note_contexts: Arc<Mutex<VecDeque<OperatorNoteContext>>>,
    notes_window_open_lock: Arc<Mutex<()>>,
    notes_window_shutdown_started: Arc<AtomicBool>,
}

const DEFAULT_LOG_RETENTION_DAYS: u64 = 14;
const MAX_LOG_RETENTION_DAYS: u64 = 365;
const CALL_SHUTDOWN_GRACE_MS: u64 = 500;
const REGISTRATION_SHUTDOWN_GRACE_MS: u64 = 300;
const MAIN_WINDOW_LABEL: &str = "main";
const SIP_EVENT_TARGET_LABEL: &str = MAIN_WINDOW_LABEL;

const ENV_LOG_TO_FILE: &str = "CALLTRIX_LOG_TO_FILE";
const ENV_LOG_TO_STDERR: &str = "CALLTRIX_LOG_TO_STDERR";
const ENV_LOG_ERROR_FILE: &str = "CALLTRIX_LOG_ERROR_FILE";
const ENV_LOG_LEVEL: &str = "CALLTRIX_LOG_LEVEL";
const ENV_LOG_RETENTION_DAYS: &str = "CALLTRIX_LOG_RETENTION_DAYS";

fn parse_env_bool(name: &str) -> Option<bool> {
    let raw = std::env::var(name).ok()?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_env_u64(name: &str) -> Option<u64> {
    std::env::var(name)
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
}

fn resolve_default_log_level() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "info"
    }
}

fn resolve_log_level() -> String {
    let fallback = resolve_default_log_level().to_string();
    let Ok(raw) = std::env::var(ENV_LOG_LEVEL) else {
        return fallback;
    };

    match raw.trim().to_ascii_lowercase().as_str() {
        "trace" | "debug" | "info" | "warn" | "error" => raw.trim().to_ascii_lowercase(),
        _ => fallback,
    }
}

fn cleanup_old_log_files(log_dir: &std::path::Path, retention_days: u64) -> usize {
    let now = SystemTime::now();
    let retention_secs = retention_days.saturating_mul(24 * 60 * 60);
    let cutoff = now
        .checked_sub(Duration::from_secs(retention_secs))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    let Ok(entries) = std::fs::read_dir(log_dir) else {
        return 0;
    };

    let mut removed = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };

        let is_rotated_log =
            name.starts_with("calltrix.log.") || name.starts_with("calltrix-error.log.");
        if !is_rotated_log {
            continue;
        }

        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }

        let Ok(modified) = metadata.modified() else {
            continue;
        };

        if modified <= cutoff && std::fs::remove_file(entry.path()).is_ok() {
            removed = removed.saturating_add(1);
        }
    }

    removed
}

fn find_latest_log_file(log_dir: &std::path::Path, base_name: &str) -> Option<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(log_dir) else {
        return None;
    };

    let mut latest: Option<(std::path::PathBuf, SystemTime)> = None;
    let expected_prefix = format!("{base_name}.");

    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        if !file_name.starts_with(&expected_prefix) {
            continue;
        }

        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }

        let Ok(modified) = metadata.modified() else {
            continue;
        };

        match &latest {
            Some((_, current)) if modified <= *current => {}
            _ => latest = Some((entry.path(), modified)),
        }
    }

    latest.map(|(path, _)| path)
}

fn read_log_tail_lines(path: &std::path::Path, max_lines: usize) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }

    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };

    let mut tail = VecDeque::with_capacity(max_lines);
    let reader = std::io::BufReader::new(file);
    for line in std::io::BufRead::lines(reader).map_while(Result::ok) {
        if tail.len() == max_lines {
            let _ = tail.pop_front();
        }
        tail.push_back(line);
    }

    tail.into_iter().collect()
}

// ─── App Setup ────────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
enum ShutdownAction {
    Ignore,
    Cleanup,
    CleanupAndExit,
}

fn take_shutdown_action(started: &AtomicBool, destroyed_window: Option<&str>) -> ShutdownAction {
    let action = match destroyed_window {
        Some(MAIN_WINDOW_LABEL) => ShutdownAction::CleanupAndExit,
        Some(_) => return ShutdownAction::Ignore,
        None => ShutdownAction::Cleanup, // Tauri already requested exit.
    };
    if started.swap(true, Ordering::AcqRel) {
        return ShutdownAction::Ignore;
    }
    action
}

fn shutdown_main_window_state(
    app: &tauri::AppHandle,
    state: &AppState,
    destroyed_window: Option<&str>,
) {
    let action = take_shutdown_action(&state.notes_window_shutdown_started, destroyed_window);
    if action == ShutdownAction::Ignore {
        return;
    }
    state.reminders.shutdown();
    state.pending_operator_note_contexts.lock().clear();
    state.approved_operator_note_contexts.lock().clear();
    let notes_window_ready = state.notes_window_open_lock.try_lock();
    if let Some(notes_window) = app.get_webview_window("notes") {
        if notes_window_ready.is_some() {
            snapshot_notes_window_position(&notes_window, &state.settings);
        }
        if notes_window.destroy().is_err() {
            warn!("[APP] Failed to destroy Notes window during shutdown");
        }
    }

    let active_call_ids: Vec<u32> = state
        .sip
        .get_active_calls()
        .into_iter()
        .map(|call| call.call_id)
        .collect();

    if !active_call_ids.is_empty() {
        info!(
            "[APP] Ending {} active call(s) on exit",
            active_call_ids.len()
        );
        for call_id in active_call_ids {
            if state.sip.hangup_call(call_id).is_err() {
                warn!("[APP] Failed to end a call on exit");
            }
        }

        std::thread::sleep(Duration::from_millis(CALL_SHUTDOWN_GRACE_MS));
    }

    let accounts = state.settings.get_accounts();
    for account in &accounts {
        if account.enabled {
            info!("[APP] Unregistering account on exit");
            state.sip.unregister_account(&account.id);
        }
    }

    std::thread::sleep(Duration::from_millis(REGISTRATION_SHUTDOWN_GRACE_MS));
    state.sip.stop();
    state.history_writer.shutdown();
    state.history_writer.wait_for_shutdown_staging();
    state.my_day.shutdown(&state.db);
    state.runtime_diagnostics.finish_shutdown();

    if action == ShutdownAction::CleanupAndExit {
        // A hidden or still-opening incoming popup can outlive main.
        // Request normal exit without waiting for the last window.
        app.exit(0);
    }
}

fn activate_main_window(app: &tauri::AppHandle) -> bool {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return false;
    };

    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
    true
}

fn take_pending_main_window_activation(
    pending: &AtomicBool,
    startup_window_state_applied: &AtomicBool,
) -> bool {
    startup_window_state_applied.load(Ordering::Acquire) && pending.swap(false, Ordering::AcqRel)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut context = tauri::generate_context!();
    if let Err(message) = profile::initialize(&mut context) {
        profile::report_startup_error(message);
        return;
    }
    let lifecycle = Arc::new(std::sync::OnceLock::<
        Arc<runtime_diagnostics::RuntimeDiagnostics>,
    >::new());
    let lifecycle_setup = Arc::clone(&lifecycle);
    let mut builder = tauri::Builder::default();
    let pending_single_instance_activation = Arc::new(AtomicBool::new(false));
    let startup_window_state_applied = Arc::new(AtomicBool::new(false));

    #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
    {
        let pending_activation = Arc::clone(&pending_single_instance_activation);
        let window_state_applied = Arc::clone(&startup_window_state_applied);
        // Register this before every other plugin so a secondary process exits
        // before it can initialize its own SIP, media, database, or logging state.
        builder = builder.plugin(tauri_plugin_single_instance::init(
            move |app, _args, _working_directory| {
                pending_activation.store(true, Ordering::Release);
                if take_pending_main_window_activation(&pending_activation, &window_state_applied) {
                    let _ = activate_main_window(app);
                }
            },
        ));
    }

    let builder = builder
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init());
    let pending_activation = Arc::clone(&pending_single_instance_activation);
    let window_state_applied = Arc::clone(&startup_window_state_applied);

    builder
        // Graceful call/account cleanup when the user closes the window.
        .on_window_event(|window, event| {
            match event {
                tauri::WindowEvent::Destroyed => {
                    // Only run SIP shutdown cleanup when the MAIN window is destroyed.
                    // Popup windows (e.g. incoming-call-*) also fire Destroyed when
                    // they close; they must not end calls or unregister accounts.
                    if window.label() == "notes" {
                        if window.app_handle().get_webview_window("notes").is_none() {
                            if let Some(state) = window.try_state::<AppState>() {
                                state.pending_operator_note_contexts.lock().clear();
                                state.approved_operator_note_contexts.lock().clear();
                            }
                            if window
                                .app_handle()
                                .emit_to("main", NOTES_WINDOW_STATE_CHANGED_EVENT, false)
                                .is_err()
                            {
                                warn!("[APP] Failed to publish closed Notes window state");
                            }
                        }
                        return;
                    }
                    if let Some(state) = window.try_state::<AppState>() {
                        shutdown_main_window_state(window.app_handle(), &state, Some(window.label()));
                    }
                }
                _ => {}
            }
        })
        .setup(move |app| {
            // ── Data directory ──
            let app_data = profile::data_directory(app.handle())?;
            std::fs::create_dir_all(&app_data)?;
            let runtime_diagnostics = runtime_diagnostics::RuntimeDiagnostics::start(&app_data);
            let _ = lifecycle_setup.set(Arc::clone(&runtime_diagnostics));
            runtime_diagnostics.install_panic_hook();

            // ── Logging ──
            let log_dir = app_data.join("logs");
            std::fs::create_dir_all(&log_dir).expect("Failed to create log dir");

            // Persistent logs are privacy-sensitive and therefore explicit
            // opt-in only. Stderr remains available for development.
            let log_to_file = parse_env_bool(ENV_LOG_TO_FILE).unwrap_or(false);
            let requested_stderr = parse_env_bool(ENV_LOG_TO_STDERR).unwrap_or(true);
            let log_error_file = parse_env_bool(ENV_LOG_ERROR_FILE).unwrap_or(false);
            let log_to_stderr = if !log_to_file && !log_error_file && !requested_stderr {
                true
            } else {
                requested_stderr
            };
            let log_level = resolve_log_level();
            let retention_days = parse_env_u64(ENV_LOG_RETENTION_DAYS)
                .unwrap_or(DEFAULT_LOG_RETENTION_DAYS)
                .clamp(1, MAX_LOG_RETENTION_DAYS);

            let using_rust_log = std::env::var("RUST_LOG").is_ok();
            let env_filter = if using_rust_log {
                tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                    tracing_subscriber::EnvFilter::new(format!(
                        "calltrix_lib={},warn",
                        resolve_default_log_level()
                    ))
                })
            } else {
                tracing_subscriber::EnvFilter::new(format!("calltrix_lib={log_level},warn"))
            };

            use tracing_subscriber::Layer;
            use tracing_subscriber::filter::filter_fn;
            use tracing_subscriber::layer::SubscriberExt;
            use tracing_subscriber::util::SubscriberInitExt;

            let (file_layer, file_guard) = if log_to_file {
                let file_appender = tracing_appender::rolling::daily(&log_dir, "calltrix.log");
                let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
                (
                    Some(
                        tracing_subscriber::fmt::layer()
                            .with_writer(non_blocking)
                            .with_ansi(false),
                    ),
                    Some(guard),
                )
            } else {
                (None, None)
            };

            let (error_file_layer, error_file_guard) = if log_error_file {
                let error_file_appender =
                    tracing_appender::rolling::daily(&log_dir, "calltrix-error.log");
                let (non_blocking, guard) = tracing_appender::non_blocking(error_file_appender);
                (
                    Some(
                        tracing_subscriber::fmt::layer()
                            .with_writer(non_blocking)
                            .with_ansi(false)
                            .with_filter(filter_fn(|metadata| {
                                matches!(*metadata.level(), tracing::Level::WARN | tracing::Level::ERROR)
                            })),
                    ),
                    Some(guard),
                )
            } else {
                (None, None)
            };

            let stderr_layer = if log_to_stderr {
                Some(
                    tracing_subscriber::fmt::layer()
                        .with_writer(std::io::stderr)
                        .with_ansi(true),
                )
            } else {
                None
            };

            tracing_subscriber::registry()
                .with(env_filter)
                .with(file_layer)
                .with(error_file_layer)
                .with(stderr_layer)
                .init();

            if let Some(guard) = file_guard {
                Box::leak(Box::new(guard));
            }
            if let Some(guard) = error_file_guard {
                Box::leak(Box::new(guard));
            }

            let removed_logs = cleanup_old_log_files(&log_dir, retention_days);

            info!("[APP] Starting Calltrix v{}", env!("CARGO_PKG_VERSION"));
            info!("[APP] Data directory initialized");
            info!("[APP] Log directory initialized");
            info!(
                "[APP] Logging config: to_file={}, to_error_file={}, to_stderr={}, level={}, retention_days={}, rust_log_override={}",
                log_to_file,
                log_error_file,
                log_to_stderr,
                log_level,
                retention_days,
                using_rust_log
            );
            if removed_logs > 0 {
                info!(
                    "[APP] Log retention cleanup removed {} old file(s)",
                    removed_logs
                );
            }

            // ── Database ──
            let db_path = app_data.join("calltrix.db");
            let db = Arc::new(Database::open_with_recovery(&db_path)?);
            info!("[APP] Database opened");

            // ── Settings ──
            let settings_mgr =
                SettingsManager::new(&app_data).expect("Failed to initialize settings");
            info!("[APP] Settings loaded");
            let mut startup_recovery_notices = settings_mgr.get_startup_recovery_notices();
            if let Some(notice) = runtime_diagnostics.startup_notice() { startup_recovery_notices.push(notice); }
            if db.recovered_from_corruption() {
                startup_recovery_notices.push(StartupRecoveryNotice {
                    kind: "database".to_string(),
                    severity: "warning".to_string(),
                    message: "Local application data was unreadable and has been replaced."
                        .to_string(),
                    action: "A backup was kept for support review.".to_string(),
                });
            }

            let startup_settings = settings_mgr.get_settings();
            if let Some(window) = app.get_webview_window("main") {
                if let Err(e) = window.set_always_on_top(startup_settings.always_on_top) {
                    warn!("[APP] Failed to apply startup always_on_top: {}", e);
                }

                if startup_settings.start_minimized {
                    if let Err(e) = window.minimize() {
                        warn!("[APP] Failed to start minimized: {}", e);
                    }
                }
            }

            window_state_applied.store(true, Ordering::Release);
            if take_pending_main_window_activation(&pending_activation, &window_state_applied) {
                let _ = activate_main_window(app.handle());
            }

            // ── SIP Engine ──
            let mic_monitor = Arc::new(Mutex::new(MicMonitorState::default()));
            let sip_engine = SipEngine::new(Some(&startup_settings));
            sip_engine.set_settings_manager(Arc::clone(&settings_mgr));
            let mic_monitor_for_media_claim = Arc::clone(&mic_monitor);
            sip_engine.set_media_claim_hook(Arc::new(move || {
                mic_monitor_for_media_claim.lock().suspend_for_call();
            }));
            info!("[APP] SIP engine initialized");

            info!("[APP] SIP accounts start offline by default");

            // ── Operator reminder scheduler ──
            let reminder_runtime = ReminderRuntime::start(
                app.handle().clone(),
                Arc::clone(&db),
                Arc::clone(&settings_mgr),
            );

            // ── Start SIP recv loop ──
            let engine_clone = Arc::clone(&sip_engine);
            tauri::async_runtime::spawn(async move {
                engine_clone.recv_loop().await;
            });

            // ── Event bridge: SIP events → Tauri window events ──
            let app_handle = app.handle().clone();
            let event_rx = Arc::clone(sip_engine.event_rx());
            let db_for_events = Arc::clone(&db);
            let day_app = app.handle().clone();
            let my_day = my_day::MyDayTracker::start(db.clone(), sip_engine.clone(), move || {
                let _ = day_app.emit_to(MAIN_WINDOW_LABEL, "my-day-changed", ());
            });
            let day_for_events = my_day.clone();
            let registration_sip = sip_engine.clone();
            let history_app = app.handle().clone();
            let history_writer = call_history::HistoryWriter::start(Arc::clone(&db), runtime_diagnostics.launch_id(), move || {
                let _ = history_app.emit_to(SIP_EVENT_TARGET_LABEL, "call-history-updated", ());
            });
            let recovery_sip = Arc::clone(&sip_engine);
            let staged_sip = Arc::clone(&sip_engine);
            let history_intake = history_writer.start_intake(move |after| {
                let ids = recovery_sip.unstaged_completed_call_ids();
                let id = *ids.iter().filter(|id| **id > after).min().or_else(|| ids.iter().min())?;
                recovery_sip.get_completed_call_history(id).map(|history| (id, Box::new(history)))
            }, move |id| staged_sip.mark_call_history_recorded(id));
            tauri::async_runtime::spawn(async move {
                let mut rx = event_rx.lock().await;
                while let Some(event) = rx.recv().await {
                    match event {
                        SipEvent::CallState {
                            media_error,
                            media_security,
                            call_id,
                            ref state,
                            local_video_enabled,
                            remote_offered_video,
                            video_negotiated,
                            completed_history,
                        } => {
                            let payload = CallStateEvent {
                                media_error,
                                media_security,
                                call_id,
                                state: state.clone(),
                                local_video_enabled,
                                remote_offered_video,
                                video_negotiated,
                            };
                            let _ = app_handle.emit_to(
                                SIP_EVENT_TARGET_LABEL,
                                "sip-call-state",
                                &payload,
                            );

                            // Record call history when call disconnects
                            if state == "disconnected" {
                                if let Some(history) = completed_history {
                                    // Intake also revisits unstaged terminal calls when its bounded queue fills.
                                    let _ = history_intake.try_send((call_id, history));
                                }
                            }
                        }
                        SipEvent::IncomingCall {
                            call_id,
                            remote_number,
                            remote_name,
                            remote_uri,
                            remote_offered_video,
                        } => {
                            let payload = IncomingCallEvent {
                                call_id,
                                remote_number,
                                remote_name,
                                remote_uri,
                                remote_offered_video,
                            };
                            let _ = app_handle.emit_to(
                                SIP_EVENT_TARGET_LABEL,
                                "sip-incoming-call",
                                &payload,
                            );
                        }
                        SipEvent::RemoteMediaStarted { call_id } => {
                            let _ = app_handle.emit_to(SIP_EVENT_TARGET_LABEL, "sip-remote-media-started", serde_json::json!({"callId":call_id}));
                        }
                        SipEvent::RegistrationStatus {
                            account_id,
                            status,
                            message,
                        } => {
                            day_for_events.observe(&registration_sip);
                            let payload = RegStatusEvent {
                                account_id,
                                status,
                                message,
                            };
                            let _ = app_handle.emit_to(
                                SIP_EVENT_TARGET_LABEL,
                                "sip-reg-status",
                                &payload,
                            );
                        }
                        SipEvent::IncomingMessage {
                            message_id,
                            registration_id,
                            remote_number,
                            remote_name,
                            content,
                            account_id,
                            persistence_ack,
                        } => {
                            // Never wait for a registrar transaction on the event
                            // bridge. A changing account gets a retryable 503.
                            let Some(state) = app_handle.try_state::<AppState>() else {
                                let _ = persistence_ack.send(false);
                                continue;
                            };
                            let Ok(_command) = state.account_command_lock.try_lock() else {
                                let _ = persistence_ack.send(false);
                                continue;
                            };
                            if !state.sip.message_binding_active(&account_id, &registration_id) {
                                let _ = persistence_ack.send(false);
                                continue;
                            }
                            let payload = IncomingMessageEvent {
                                id: message_id,
                                remote_number: remote_number.clone(),
                                remote_name: remote_name.clone(),
                                content: content.clone(),
                                timestamp: crate::timestamps::now(),
                                account_id,
                            };
                            let persisted = match db_for_events.store_incoming_message(&payload) {
                                Ok(db::IncomingMessageStoreOutcome::Inserted) => {
                                    let _ = app_handle.emit_to(
                                        SIP_EVENT_TARGET_LABEL,
                                        "sip-incoming-message",
                                        &payload,
                                    );
                                    true
                                }
                                Ok(db::IncomingMessageStoreOutcome::AlreadyExists) => true,
                                Ok(db::IncomingMessageStoreOutcome::StorageQuotaExceeded) => {
                                    tracing::warn!(
                                        "[APP] Incoming SIP message storage quota reached"
                                    );
                                    false
                                }
                                Err(_) => {
                                    tracing::error!(
                                        "[APP] Failed to persist an incoming SIP message"
                                    );
                                    false
                                }
                            };
                            let _ = persistence_ack.send(persisted);
                        }
                        SipEvent::MessageDelivered { message_id } => {
                            let _ = db_for_events.update_message_status(&message_id, "delivered");
                            let payload = models::MessageStatusEvent {
                                id: message_id,
                                status: models::MessageStatus::Delivered,
                            };
                            let _ = app_handle.emit_to(
                                SIP_EVENT_TARGET_LABEL,
                                "sip-message-status",
                                &payload,
                            );
                        }
                        SipEvent::MessageFailed { message_id, reason } => {
                            let _ = db_for_events.update_message_status(&message_id, "failed");
                            let payload = models::MessageStatusEvent {
                                id: message_id,
                                status: models::MessageStatus::Failed,
                            };
                            tracing::warn!("[APP] Message delivery failed: {reason}");
                            let _ = app_handle.emit_to(
                                SIP_EVENT_TARGET_LABEL,
                                "sip-message-status",
                                &payload,
                            );
                        }
                    }
                }
            });

            // ── Store state ──
            app.manage(AppState {
                db,
                settings: settings_mgr,
                sip: sip_engine,
                account_command_lock: tokio::sync::Mutex::new(()),
                mic_monitor,
                history_writer,
                my_day,
                runtime_diagnostics,
                startup_recovery_notices: Arc::new(RwLock::new(startup_recovery_notices)),
                reminders: reminder_runtime,
                pending_operator_note_contexts: Arc::new(Mutex::new(VecDeque::new())),
                approved_operator_note_contexts: Arc::new(Mutex::new(VecDeque::new())),
                notes_window_open_lock: Arc::new(Mutex::new(())),
                notes_window_shutdown_started: Arc::new(AtomicBool::new(false)),
            });

            info!("[APP] Setup complete");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Account
            get_accounts,
            add_account,
            update_account,
            delete_account,
            register_account,
            unregister_account,
            get_registration_status,
            // Call
            make_call,
            answer_call,
            hangup_call,
            hold_call,
            mute_call,
            set_call_output_muted,
            transfer_call,
            redirect_incoming_call,
            send_dtmf,
            get_call_history,
            get_my_day,
            get_completed_call_report,
            export_completed_call_report,
            clear_call_history,
            delete_call_record,
            get_active_calls,
            get_incoming_call_details,
            get_incoming_call_status,
            get_call_quality_diagnostics,
            start_recording,
            stop_recording,
            poll_call_events,
            toggle_video_call,
            get_mic_level,
            get_speaker_level,
            start_mic_monitor,
            stop_mic_monitor,
            start_mic_loopback,
            stop_mic_loopback,
            // Contact
            get_contacts,
            add_contact,
            update_contact,
            delete_contact,
            search_contacts,
            // Settings
            get_settings,
            get_answer_hotkey,
            get_startup_recovery_notices,
            update_settings,
            patch_settings,
            get_audio_devices,
            get_log_directory,
            open_log_directory,
            export_diagnostics_bundle,
            // Window
            toggle_always_on_top,
            window_minimize,
            window_maximize,
            window_close,
            place_call_popup,
            report_call_popup_lifecycle,
            restore_main_window_position,
            open_notes_window,
            get_notes_window_open,
            toggle_notes_window,
            take_pending_operator_note_context,
            set_notes_window_always_on_top,
            notes_window_minimize,
            notes_window_close,
            get_notes_theme,
            // Operator notes and reminders
            list_operator_notes,
            create_operator_note,
            update_operator_note,
            set_operator_note_completed,
            delete_operator_note,
            get_operator_note_summary,
            // Messaging
            send_message,
            get_messages,
            get_message_threads,
            delete_message_thread,
            mark_messages_read,
            retry_message,
            // Presence
            subscribe_presence,
            // Conference
            create_conference,
            add_to_conference,
            remove_from_conference,
            // Import/Export
            export_contacts,
            import_contacts,
            export_call_history,
        ])
        .build(context)
        .expect("error while building tauri application")
        .run(move |app, event| {
            if matches!(event, tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit) {
                if let Some(state) = app.try_state::<AppState>() { shutdown_main_window_state(app, &state, None); }
            }
            if matches!(event, tauri::RunEvent::Exit) {
                if let Some(runtime) = lifecycle.get() { runtime.complete_exit(); }
            }
        });
}

#[cfg(test)]
mod event_target_tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::{
        take_pending_main_window_activation, take_shutdown_action, ShutdownAction,
        MAIN_WINDOW_LABEL, SIP_EVENT_TARGET_LABEL,
    };

    #[test]
    fn only_main_destruction_requests_exit_once() {
        use ShutdownAction::{CleanupAndExit, Ignore};

        let started = AtomicBool::new(false);
        for (window, expected) in [
            (Some("incoming-call-42"), Ignore),
            (Some("notes"), Ignore),
            (Some("other"), Ignore),
            (Some("main"), CleanupAndExit),
            (None, Ignore),
            (Some("main"), Ignore),
        ] {
            assert_eq!(take_shutdown_action(&started, window), expected);
        }
    }

    #[test]
    fn exit_before_main_destruction_does_not_request_exit_again() {
        use ShutdownAction::{Cleanup, Ignore};

        let started = AtomicBool::new(false);
        assert_eq!(take_shutdown_action(&started, None), Cleanup);
        assert_eq!(take_shutdown_action(&started, Some("main")), Ignore);
        assert_eq!(take_shutdown_action(&started, None), Ignore);
    }

    #[test]
    fn sip_event_bridge_is_scoped_to_the_main_window() {
        assert_eq!(SIP_EVENT_TARGET_LABEL, "main");
        assert_eq!(SIP_EVENT_TARGET_LABEL, MAIN_WINDOW_LABEL);
    }

    #[test]
    fn single_instance_activation_waits_for_startup_window_state() {
        let pending = AtomicBool::new(true);
        let window_state_applied = AtomicBool::new(false);

        assert!(!take_pending_main_window_activation(
            &pending,
            &window_state_applied
        ));
        assert!(pending.load(Ordering::Acquire));

        window_state_applied.store(true, Ordering::Release);

        assert!(take_pending_main_window_activation(
            &pending,
            &window_state_applied
        ));
        assert!(!pending.load(Ordering::Acquire));
    }

    #[test]
    fn single_instance_activation_is_taken_immediately_after_startup() {
        let pending = AtomicBool::new(true);
        let window_state_applied = AtomicBool::new(true);

        assert!(take_pending_main_window_activation(
            &pending,
            &window_state_applied
        ));
        assert!(!pending.load(Ordering::Acquire));
    }
}
