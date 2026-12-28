//! Main-window control commands.

use super::prelude::*;
use crate::settings::SettingsManager;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use tauri::Emitter;

const MAX_PENDING_OPERATOR_NOTE_CONTEXTS: usize = 8;
const NOTES_WINDOW_ENTRY: &str = "index.html#/notes";
const NOTES_WINDOW_GAP_LOGICAL_PX: f64 = 12.0;
pub(crate) const NOTES_WINDOW_CLOSE_REQUESTED_EVENT: &str = "notes-window-close-requested";
pub(crate) const NOTES_WINDOW_STATE_CHANGED_EVENT: &str = "notes-window-state-changed";

fn popup_call_id(label: &str) -> Result<u32, String> {
    let value = label
        .strip_prefix("incoming-call-")
        .ok_or("Invalid call window")?;
    let id = value.parse::<u32>().map_err(|_| "Invalid call window")?;
    if id == 0 || label != format!("incoming-call-{id}") {
        return Err("Invalid call window".to_string());
    }
    Ok(id)
}

fn call_popup_lifecycle_event(
    label: &str,
    status: CallPopupLifecycleStatus,
) -> Result<(&'static str, serde_json::Value), String> {
    popup_call_id(label)?;
    let mut payload = serde_json::json!({"label":label,"kind":"incomingCall"});
    let event = if status == CallPopupLifecycleStatus::Ready {
        "call-popup-ui-ready"
    } else {
        payload["reason"] = serde_json::to_value(status).map_err(|_| "Invalid popup status")?;
        "call-popup-ui-error"
    };
    Ok((event, payload))
}

#[tauri::command]
pub(crate) async fn report_call_popup_lifecycle(
    window: WebviewWindow,
    app: AppHandle,
    status: CallPopupLifecycleStatus,
) -> Result<(), String> {
    // The renderer supplies no label, event name, destination or arbitrary data.
    let (event, payload) = call_popup_lifecycle_event(window.label(), status)?;
    app.emit_to("main", event, payload)
        .map_err(|_| "Unable to report popup state".to_string())
}

fn monitor_areas(window: &WebviewWindow) -> Result<Vec<MonitorWorkArea>, String> {
    Ok(window
        .available_monitors()
        .map_err(|_| "Unable to read monitor layout")?
        .iter()
        .map(|monitor| {
            let area = monitor.work_area();
            MonitorWorkArea {
                x: i64::from(area.position.x),
                y: i64::from(area.position.y),
                width: i64::from(area.size.width),
                height: i64::from(area.size.height),
                scale_factor: monitor.scale_factor(),
            }
        })
        .filter(|area| {
            area.width > 0
                && area.height > 0
                && area.scale_factor.is_finite()
                && area.scale_factor > 0.0
        })
        .collect())
}

fn window_rect(window: &WebviewWindow) -> Result<PhysicalRect, String> {
    let position = window
        .outer_position()
        .map_err(|_| "Unable to read window position")?;
    let size = window
        .outer_size()
        .map_err(|_| "Unable to read window size")?;
    Ok(PhysicalRect {
        x: i64::from(position.x),
        y: i64::from(position.y),
        width: i64::from(size.width),
        height: i64::from(size.height),
    })
}

#[tauri::command]
pub(crate) async fn restore_main_window_position(
    window: WebviewWindow,
    position: Option<PopupPhysicalPosition>,
) -> Result<(), String> {
    ensure_main_window(window.label())?;
    let rect = window_rect(&window)?;
    let monitors = monitor_areas(&window)?;
    let size = PhysicalExtent {
        width: rect.width,
        height: rect.height,
    };
    let point = position.map(|p| PhysicalPoint {
        x: i64::from(p.x),
        y: i64::from(p.y),
    });
    let target = restore_visible_position(point, size, rect, &monitors)
        .ok_or("Unable to restore window position")?;
    let x = i32::try_from(target.x).map_err(|_| "Invalid window position")?;
    let y = i32::try_from(target.y).map_err(|_| "Invalid window position")?;
    window
        .set_position(tauri::PhysicalPosition::new(x, y))
        .map_err(|_| "Unable to restore window position".to_string())
}

fn restore_visible_position(
    saved: Option<PhysicalPoint>,
    size: PhysicalExtent,
    current: PhysicalRect,
    monitors: &[MonitorWorkArea],
) -> Option<PhysicalPoint> {
    if size.width <= 0 || size.height <= 0 {
        return None;
    }
    if let Some(point) = saved.filter(|p| p.x > -30_000 && p.y > -30_000) {
        let rect = PhysicalRect::at(point, size);
        if let Some(monitor) = monitors
            .iter()
            .max_by_key(|m| intersection_area(m.rect(), rect))
            .filter(|m| intersection_area(m.rect(), rect) > 0)
        {
            return Some(clamp_to_monitor(point, size, monitor.rect()));
        }
    }
    let monitor = monitors
        .iter()
        .max_by_key(|m| intersection_area(m.rect(), current))?;
    Some(clamp_to_monitor(
        PhysicalPoint {
            x: monitor.x + (monitor.width - size.width).max(0) / 2,
            y: monitor.y + (monitor.height - size.height).max(0) / 2,
        },
        size,
        monitor.rect(),
    ))
}

fn resolve_call_popup_position(
    saved: Option<PhysicalPoint>,
    logical_size: tauri::LogicalSize<f64>,
    main: Option<PhysicalRect>,
    monitors: &[MonitorWorkArea],
    obstacles: &[PhysicalRect],
    randomize: bool,
) -> Option<PhysicalPoint> {
    let mut occupied: Vec<_> = main.into_iter().chain(obstacles.iter().copied()).collect();
    occupied.sort_by_key(|rect| rect.x);
    let mut areas: Vec<_> = monitors
        .iter()
        .filter_map(|monitor| {
            // A WebView keeps its logical size when Windows moves it to another DPI.
            let physical = logical_size.to_physical::<u32>(monitor.scale_factor);
            let size = PhysicalExtent {
                width: physical.width.into(),
                height: physical.height.into(),
            };
            let bounds = monitor.rect();
            (size.width > 0
                && size.height > 0
                && size.width <= bounds.width
                && size.height <= bounds.height)
                .then_some((monitor, bounds, size))
        })
        .collect();
    if let Some(main) = main {
        areas.sort_by_key(|(_, bounds, _)| std::cmp::Reverse(intersection_area(*bounds, main)));
    }
    let is_clear = |rect: PhysicalRect| {
        occupied
            .iter()
            .all(|other| intersection_area(rect, *other) == 0)
    };
    if let Some(saved) = saved {
        if areas.iter().any(|(_, bounds, size)| {
            let rect = PhysicalRect::at(saved, *size);
            contains(*bounds, rect) && is_clear(rect)
        }) {
            return Some(saved);
        }
    }

    let mut candidates = Vec::new();
    for &(monitor, bounds, size) in &areas {
        let gap = (12.0 * monitor.scale_factor).round().clamp(1.0, 192.0) as i64;
        let mut add = |x, y| {
            let point = clamp_to_monitor(PhysicalPoint { x, y }, size, bounds);
            if is_clear(PhysicalRect::at(point, size)) {
                candidates.push(point);
            }
        };
        if let Some(main) = main {
            add(main.right() + gap, main.y);
            add(main.x - size.width - gap, main.y);
            add(main.x, main.bottom() + gap);
            add(main.x, main.y - size.height - gap);
        }
        for y in [bounds.y + gap, bounds.bottom() - size.height - gap] {
            add(bounds.x + gap, y);
            add(bounds.right() - size.width - gap, y);
        }
    }
    if !candidates.is_empty() {
        use rand::seq::SliceRandom;
        return if randomize {
            candidates.choose(&mut rand::thread_rng()).copied()
        } else {
            candidates.first().copied()
        };
    }

    // Any free rectangle can slide up to the monitor top or the bottom of an
    // occupied window. At each such row, sweep right to the first fitting gap.
    for (_, bounds, size) in areas {
        for y in std::iter::once(bounds.y).chain(occupied.iter().map(|rect| rect.bottom())) {
            if y < bounds.y || y + size.height > bounds.bottom() {
                continue;
            }
            let mut x = bounds.x;
            for other in &occupied {
                if other.x >= x + size.width {
                    break;
                }
                if other.y < y + size.height && other.bottom() > y {
                    x = x.max(other.right());
                }
            }
            if x + size.width <= bounds.right() {
                return Some(PhysicalPoint { x, y });
            }
        }
    }
    None
}

fn visible_main_rect(window: &WebviewWindow) -> Option<PhysicalRect> {
    if window.is_visible().ok()? && !window.is_minimized().ok()? {
        return window_rect(window).ok();
    }
    None
}

fn call_popup_fits(
    rect: PhysicalRect,
    main: Option<PhysicalRect>,
    monitors: &[MonitorWorkArea],
    obstacles: &[PhysicalRect],
) -> bool {
    rect.width > 0
        && rect.height > 0
        && monitors
            .iter()
            .any(|monitor| contains(monitor.rect(), rect))
        && main.is_none_or(|main| intersection_area(main, rect) == 0)
        && obstacles
            .iter()
            .all(|other| intersection_area(*other, rect) == 0)
}

#[derive(Debug, PartialEq, Eq)]
enum CallPopupTarget {
    Keep(PhysicalRect),
    Move {
        point: PhysicalPoint,
        allow_main_overlap: bool,
    },
}

fn plan_call_popup(
    current: Option<PhysicalRect>,
    saved: Option<PhysicalPoint>,
    logical_size: tauri::LogicalSize<f64>,
    main: Option<PhysicalRect>,
    monitors: &[MonitorWorkArea],
    obstacles: &[PhysicalRect],
    randomize: bool,
) -> Option<CallPopupTarget> {
    // Search every display before overlapping main. A visible card stays put
    // when there is no better spot. Other calls and work areas remain mandatory.
    let try_place = |avoid: Option<PhysicalRect>| {
        if let Some(rect) = current.filter(|r| call_popup_fits(*r, avoid, monitors, obstacles)) {
            return Some(CallPopupTarget::Keep(rect));
        }
        resolve_call_popup_position(saved, logical_size, avoid, monitors, obstacles, randomize).map(
            |point| CallPopupTarget::Move {
                point,
                allow_main_overlap: main.is_some() && avoid.is_none(),
            },
        )
    };
    try_place(main).or_else(|| main.and_then(|_| try_place(None)))
}

#[tauri::command]
pub(crate) async fn place_call_popup(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    request: CallPopupPlacementRequest,
) -> Result<Option<PopupPhysicalPosition>, String> {
    ensure_main_window(window.label())?;
    let call_id = popup_call_id(&request.label)?;
    let popup = app
        .get_webview_window(&request.label)
        .ok_or("Call window is unavailable")?;
    let sip = state.sip.clone();
    // Serialize layout and reveal on the window's owning thread. Keep the
    // original window handle even if a retry reuses the same label.
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        if !tx.is_closed() {
            let _ = tx.send(place_ready_call_popup(&window, &popup, &request, || {
                awaiting_incoming_answer(sip.get_incoming_call_status(call_id))
            }));
        }
    })
    .map_err(|_| "Unable to schedule call window placement")?;
    rx.await.map_err(|_| "Call window placement interrupted")?
}

fn awaiting_incoming_answer(call: Option<IncomingCallStatus>) -> bool {
    matches!(
        call,
        Some(IncomingCallStatus {
            direction: CallDirection::Incoming,
            state: CallState::Ringing | CallState::Connecting,
            ..
        })
    )
}

fn place_ready_call_popup(
    window: &WebviewWindow,
    popup: &WebviewWindow,
    request: &CallPopupPlacementRequest,
    awaiting_answer: impl Fn() -> bool,
) -> Result<Option<PopupPhysicalPosition>, String> {
    if !awaiting_answer() {
        return Err("Incoming call is no longer available".into());
    }
    // A minimized window can still report visible. Restore its real bounds
    // before placement so the shell's minimized coordinates are never used.
    if popup
        .is_minimized()
        .map_err(|_| "Unable to read call window state")?
    {
        restore_call_popup(popup)?;
    }
    let already_visible = popup
        .is_visible()
        .map_err(|_| "Unable to read call window visibility")?;
    let position =
        position_call_popup(window, window.app_handle(), popup, request, already_visible);
    if !awaiting_answer() {
        let _ = popup.destroy();
        return Err("Incoming call is no longer available".into());
    }
    let Some(rect) = position? else {
        return Ok(None);
    };
    let focus = !already_visible && request.focus;
    present_call_popup(popup, already_visible, focus)?;
    if !popup
        .is_visible()
        .map_err(|_| "Unable to read call window visibility")?
    {
        return Err("Call window is not visible".into());
    }
    if focus {
        // Windows may deny focus even though the popup is already usable.
        let _ = popup.set_focus();
    }
    Ok(Some(PopupPhysicalPosition {
        x: i32::try_from(rect.x).map_err(|_| "Invalid call window position")?,
        y: i32::try_from(rect.y).map_err(|_| "Invalid call window position")?,
    }))
}

#[cfg(windows)]
fn restore_call_popup(popup: &WebviewWindow) -> Result<(), String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
    let hwnd = popup
        .hwnd()
        .map_err(|_| "Unable to read call window handle")?
        .0;
    // SAFETY: The handle belongs to this popup and is used synchronously on
    // its owning thread. Tauri's unminimize uses SW_RESTORE, which activates it.
    unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    if popup
        .is_minimized()
        .map_err(|_| "Unable to read call window state")?
    {
        return Err("Unable to restore call window".into());
    }
    Ok(())
}

#[cfg(windows)]
fn popup_position_flags(visible: bool, extended_style: u32) -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW, WS_EX_TOPMOST,
    };
    (!visible || extended_style & WS_EX_TOPMOST == 0)
        .then_some(SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW)
}

#[cfg(windows)]
fn present_call_popup(popup: &WebviewWindow, visible: bool, focus: bool) -> Result<(), String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST,
    };
    // Tauri's show can activate a previously hidden window. Only use it
    // for a requested initial focus. Its topmost flag is cached by Tao.
    if focus {
        popup.show().map_err(|_| "Unable to show call window")?;
    }
    let hwnd = popup
        .hwnd()
        .map_err(|_| "Unable to read call window handle")?
        .0;
    // SAFETY: Read and update only this live popup on the UI thread. No
    // renderer-supplied handle is accepted or retained across dispatches.
    let style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if let Some(flags) = popup_position_flags(visible, style) {
        if unsafe { SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags) } == 0 {
            return Err("Unable to show call window above other windows".into());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn restore_call_popup(popup: &WebviewWindow) -> Result<(), String> {
    popup
        .unminimize()
        .map_err(|_| "Unable to restore call window".into())
}

#[cfg(not(windows))]
fn present_call_popup(popup: &WebviewWindow, visible: bool, _focus: bool) -> Result<(), String> {
    if !visible {
        popup.show().map_err(|_| "Unable to show call window")?;
    }
    if !popup
        .is_always_on_top()
        .map_err(|_| "Unable to read call window state")?
    {
        popup
            .set_always_on_top(true)
            .map_err(|_| "Unable to keep call window on top")?;
    }
    Ok(())
}

fn position_call_popup(
    window: &WebviewWindow,
    app: &AppHandle,
    popup: &WebviewWindow,
    request: &CallPopupPlacementRequest,
    already_visible: bool,
) -> Result<Option<PhysicalRect>, String> {
    if request.bring_main_to_front {
        // Main restoration can finish after the popup. Its move/resize event
        // triggers a layout recheck, so it need not delay the ringing card.
        let _ = window.show();
        let _ = window.unminimize();
    }
    let mut preferred_position = request.saved_position.map(|p| PhysicalPoint {
        x: i64::from(p.x),
        y: i64::from(p.y),
    });
    // Windows may relocate and resize a WebView on its first move across
    // display scales. On a mismatch, reapply the position once at the settled DPI.
    for attempt in 0..2 {
        let main = visible_main_rect(window);
        let monitors = monitor_areas(window)?;
        let obstacles: Vec<_> = app
            .webview_windows()
            .values()
            .filter(|w| {
                w.label() != request.label
                    && popup_call_id(w.label()).is_ok()
                    && w.is_visible().unwrap_or(false)
            })
            .take(128)
            .filter_map(|w| window_rect(w).ok())
            .collect();
        let current = already_visible.then(|| window_rect(popup)).transpose()?;
        let size = popup
            .outer_size()
            .map_err(|_| "Unable to read call window size")?;
        let scale = popup
            .scale_factor()
            .map_err(|_| "Unable to read call window scale")?;
        let (point, allow_main_overlap) = match plan_call_popup(
            current,
            preferred_position,
            size.to_logical::<f64>(scale),
            main,
            &monitors,
            &obstacles,
            request.randomize,
        ) {
            None => return Ok(None),
            Some(CallPopupTarget::Keep(rect)) => return Ok(Some(rect)),
            Some(CallPopupTarget::Move {
                point,
                allow_main_overlap,
            }) => (point, allow_main_overlap),
        };
        popup
            .set_position(tauri::PhysicalPosition::new(
                i32::try_from(point.x).map_err(|_| "Invalid call window position")?,
                i32::try_from(point.y).map_err(|_| "Invalid call window position")?,
            ))
            .map_err(|_| "Unable to position call window")?;
        let actual = window_rect(popup)?;
        // If main moves under the card twice, preserve the on-screen popup.
        let avoid = if allow_main_overlap || attempt == 1 {
            None
        } else {
            visible_main_rect(window)
        };
        if call_popup_fits(actual, avoid, &monitors, &obstacles) {
            return Ok(Some(actual));
        }
        preferred_position = Some(point);
    }
    Ok(None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PhysicalPoint {
    x: i64,
    y: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PhysicalExtent {
    width: i64,
    height: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MonitorWorkArea {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    scale_factor: f64,
}

impl MonitorWorkArea {
    fn rect(self) -> PhysicalRect {
        PhysicalRect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PhysicalRect {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

impl PhysicalRect {
    fn at(position: PhysicalPoint, size: PhysicalExtent) -> Self {
        Self {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
        }
    }

    fn right(self) -> i64 {
        self.x.saturating_add(self.width)
    }

    fn bottom(self) -> i64 {
        self.y.saturating_add(self.height)
    }
}

#[tauri::command]
pub(crate) async fn toggle_always_on_top(app: AppHandle) -> Result<bool, String> {
    let window = app
        .get_webview_window("main")
        .ok_or("Main window not found")?;
    let current = window.is_always_on_top().map_err(|e| e.to_string())?;
    let new_state = !current;
    window
        .set_always_on_top(new_state)
        .map_err(|e| e.to_string())?;
    Ok(new_state)
}

#[tauri::command]
pub(crate) async fn window_minimize(app: AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or("Main window not found")?;
    window.minimize().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn window_maximize(app: AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or("Main window not found")?;
    if window.is_maximized().map_err(|e| e.to_string())? {
        window.unmaximize().map_err(|e| e.to_string())?;
    } else {
        window.maximize().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn window_close(app: AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or("Main window not found")?;
    window.close().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
// Keep this command async: on Windows, WebView2 can remain at about:blank when
// WebviewWindowBuilder runs from a synchronous Tauri command.
pub(crate) async fn open_notes_window(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    context: Option<OperatorNoteContext>,
) -> Result<(), String> {
    ensure_main_window(window.label())?;
    if state.notes_window_shutdown_started.load(Ordering::Acquire) {
        return Err("Unable to open Notes while the application is closing".to_string());
    }
    let _open_guard = state.notes_window_open_lock.lock();
    if state.notes_window_shutdown_started.load(Ordering::Acquire) {
        return Err("Unable to open Notes while the application is closing".to_string());
    }
    open_notes_window_locked(&window, &app, state.inner(), context)
}

#[tauri::command]
pub(crate) async fn get_notes_window_open(
    window: WebviewWindow,
    app: AppHandle,
) -> Result<bool, String> {
    ensure_main_window(window.label())?;
    Ok(app.get_webview_window("notes").is_some())
}

#[tauri::command]
pub(crate) async fn toggle_notes_window(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    ensure_main_window(window.label())?;
    if state.notes_window_shutdown_started.load(Ordering::Acquire) {
        return Err("Unable to toggle Notes while the application is closing".to_string());
    }
    let _open_guard = state.notes_window_open_lock.lock();
    if state.notes_window_shutdown_started.load(Ordering::Acquire) {
        return Err("Unable to toggle Notes while the application is closing".to_string());
    }

    if let Some(notes_window) = app.get_webview_window("notes") {
        notes_window
            .show()
            .map_err(|_| "Unable to show Notes before closing".to_string())?;
        notes_window
            .unminimize()
            .map_err(|_| "Unable to restore Notes before closing".to_string())?;
        notes_window
            .set_focus()
            .map_err(|_| "Unable to focus Notes before closing".to_string())?;
        app.emit_to("notes", NOTES_WINDOW_CLOSE_REQUESTED_EVENT, ())
            .map_err(|_| "Unable to request closing the Notes window".to_string())?;
        return Ok(());
    }

    open_notes_window_locked(&window, &app, state.inner(), None)?;
    Ok(())
}

fn open_notes_window_locked(
    window: &WebviewWindow,
    app: &AppHandle,
    state: &AppState,
    context: Option<OperatorNoteContext>,
) -> Result<(), String> {
    let context = match context {
        Some(context) => Some(super::operator_notes::canonicalize_operator_note_context(
            state, context,
        )?),
        None => None,
    };
    let has_compose_context = context.is_some();
    if let Some(context) = context {
        enqueue_pending_context(&state.pending_operator_note_contexts, context)?;
    } else {
        state.pending_operator_note_contexts.lock().clear();
        state.approved_operator_note_contexts.lock().clear();
    }

    if let Some(notes_window) = app.get_webview_window("notes") {
        remove_newest_pending_on_error(
            notes_window.show(),
            &state.pending_operator_note_contexts,
            has_compose_context,
            "Unable to show the Notes window",
        )?;
        remove_newest_pending_on_error(
            notes_window.unminimize(),
            &state.pending_operator_note_contexts,
            has_compose_context,
            "Unable to restore the Notes window",
        )?;
        remove_newest_pending_on_error(
            notes_window.set_focus(),
            &state.pending_operator_note_contexts,
            has_compose_context,
            "Unable to focus the Notes window",
        )?;
        if has_compose_context
            && app
                .emit_to("notes", "operator-note-compose-requested", true)
                .is_err()
        {
            remove_newest_pending_context(
                &state.pending_operator_note_contexts,
                has_compose_context,
            );
            return Err("Unable to prepare the operator note context".to_string());
        }
        publish_notes_window_state(app, true);
        return Ok(());
    }

    let notes_window = tauri::WebviewWindowBuilder::new(
        app,
        "notes",
        tauri::WebviewUrl::App(NOTES_WINDOW_ENTRY.into()),
    )
    .title("Calltrix Notes")
    .inner_size(440.0, 680.0)
    .min_inner_size(360.0, 480.0)
    .resizable(true)
    .decorations(false)
    .visible(false)
    .build()
    .map_err(|_| {
        remove_newest_pending_context(&state.pending_operator_note_contexts, has_compose_context);
        "Unable to open the Notes window".to_string()
    })?;
    if state.notes_window_shutdown_started.load(Ordering::Acquire) {
        remove_newest_pending_context(&state.pending_operator_note_contexts, has_compose_context);
        if notes_window.destroy().is_err() {
            warn!("[window] Unable to destroy hidden Notes window during shutdown");
        }
        return Err("Unable to open Notes while the application is closing".to_string());
    }
    place_new_notes_window(&notes_window, window, &state.settings);
    if notes_window.show().is_err() {
        remove_newest_pending_context(&state.pending_operator_note_contexts, has_compose_context);
        if notes_window.destroy().is_err() {
            warn!("[window] Unable to destroy Notes window after show failure");
        }
        return Err("Unable to show the Notes window".to_string());
    }
    remove_newest_pending_on_error(
        notes_window.set_focus(),
        &state.pending_operator_note_contexts,
        has_compose_context,
        "Unable to focus the Notes window",
    )?;
    publish_notes_window_state(app, true);
    Ok(())
}

fn publish_notes_window_state(app: &AppHandle, is_open: bool) {
    if app
        .emit_to("main", NOTES_WINDOW_STATE_CHANGED_EVENT, is_open)
        .is_err()
    {
        warn!("[window] Unable to publish Notes window state");
    }
}

#[tauri::command]
pub(crate) async fn take_pending_operator_note_context(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Option<OperatorNoteContext>, String> {
    ensure_notes_window(window.label())?;
    Ok(take_pending_context_for_notes(
        &state.pending_operator_note_contexts,
        &state.approved_operator_note_contexts,
    ))
}

#[tauri::command]
pub(crate) async fn set_notes_window_always_on_top(
    window: WebviewWindow,
    enabled: bool,
) -> Result<(), String> {
    ensure_notes_window(window.label())?;
    window
        .set_always_on_top(enabled)
        .map_err(|_| "Unable to change the Notes window pin state".to_string())
}

#[tauri::command]
pub(crate) async fn notes_window_minimize(window: WebviewWindow) -> Result<(), String> {
    ensure_notes_window(window.label())?;
    window
        .minimize()
        .map_err(|_| "Unable to minimize the Notes window".to_string())
}

#[tauri::command]
pub(crate) async fn notes_window_close(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), String> {
    ensure_notes_window(window.label())?;
    let _open_guard = state.notes_window_open_lock.lock();
    snapshot_notes_window_position(&window, &state.settings);
    window
        .destroy()
        .map_err(|_| "Unable to close the Notes window".to_string())
}

#[tauri::command]
pub(crate) async fn get_notes_theme(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Theme, String> {
    ensure_notes_window(window.label())?;
    Ok(state.settings.get_settings().theme)
}

pub(super) fn ensure_main_window(label: &str) -> Result<(), String> {
    if label == "main" {
        Ok(())
    } else {
        Err("This command is available only to the main window".to_string())
    }
}

fn ensure_notes_window(label: &str) -> Result<(), String> {
    if label == "notes" {
        Ok(())
    } else {
        Err("This command is available only to the Notes window".to_string())
    }
}

fn enqueue_pending_context(
    pending: &parking_lot::Mutex<VecDeque<OperatorNoteContext>>,
    context: OperatorNoteContext,
) -> Result<(), String> {
    let mut pending = pending.lock();
    if pending.len() >= MAX_PENDING_OPERATOR_NOTE_CONTEXTS {
        return Err("Too many pending operator note requests".to_string());
    }
    pending.push_back(context);
    Ok(())
}

fn take_pending_context_for_notes(
    pending: &parking_lot::Mutex<VecDeque<OperatorNoteContext>>,
    approved: &parking_lot::Mutex<VecDeque<OperatorNoteContext>>,
) -> Option<OperatorNoteContext> {
    let context = pending.lock().pop_front();
    if let Some(context) = context.as_ref() {
        super::operator_notes::remember_approved_operator_note_context(approved, context.clone());
    }
    context
}

fn remove_newest_pending_context(
    pending: &parking_lot::Mutex<VecDeque<OperatorNoteContext>>,
    context_was_enqueued: bool,
) {
    if context_was_enqueued {
        let _ = pending.lock().pop_back();
    }
}

fn remove_newest_pending_on_error<T, E>(
    result: Result<T, E>,
    pending: &parking_lot::Mutex<VecDeque<OperatorNoteContext>>,
    context_was_enqueued: bool,
    message: &str,
) -> Result<T, String> {
    result.map_err(|_| {
        remove_newest_pending_context(pending, context_was_enqueued);
        message.to_string()
    })
}

fn place_new_notes_window(
    notes_window: &WebviewWindow,
    main_window: &WebviewWindow,
    settings: &SettingsManager,
) {
    let placement = (|| {
        let notes_size = notes_window.outer_size().ok()?;
        let main_position = main_window.outer_position().ok()?;
        let main_size = main_window.outer_size().ok()?;
        let monitors = main_window.available_monitors().ok()?;
        let work_areas: Vec<MonitorWorkArea> = monitors
            .iter()
            .map(|monitor| {
                let work_area = monitor.work_area();
                MonitorWorkArea {
                    x: i64::from(work_area.position.x),
                    y: i64::from(work_area.position.y),
                    width: i64::from(work_area.size.width),
                    height: i64::from(work_area.size.height),
                    scale_factor: monitor.scale_factor(),
                }
            })
            .collect();

        let saved_position = settings
            .get_notes_window_position()
            .map(|(x, y)| PhysicalPoint {
                x: i64::from(x),
                y: i64::from(y),
            });
        resolve_notes_window_position(
            saved_position,
            PhysicalExtent {
                width: i64::from(notes_size.width),
                height: i64::from(notes_size.height),
            },
            PhysicalRect {
                x: i64::from(main_position.x),
                y: i64::from(main_position.y),
                width: i64::from(main_size.width),
                height: i64::from(main_size.height),
            },
            &work_areas,
        )
    })();

    let Some(position) = placement else {
        warn!("[window] Unable to determine Notes window placement; using platform default");
        return;
    };
    let Ok(x) = i32::try_from(position.x) else {
        warn!("[window] Notes window placement was outside platform coordinate limits");
        return;
    };
    let Ok(y) = i32::try_from(position.y) else {
        warn!("[window] Notes window placement was outside platform coordinate limits");
        return;
    };
    if notes_window
        .set_position(tauri::PhysicalPosition::new(x, y))
        .is_err()
    {
        warn!("[window] Unable to position Notes window; using platform default");
        return;
    }
    revalidate_notes_window_position(notes_window, main_window);
}

fn revalidate_notes_window_position(notes_window: &WebviewWindow, main_window: &WebviewWindow) {
    let corrected_position = (|| {
        let notes_position = notes_window.outer_position().ok()?;
        let notes_size = notes_window.outer_size().ok()?;
        let main_position = main_window.outer_position().ok()?;
        let main_size = main_window.outer_size().ok()?;
        let monitors = main_window.available_monitors().ok()?;
        let work_areas: Vec<MonitorWorkArea> = monitors
            .iter()
            .map(|monitor| {
                let work_area = monitor.work_area();
                MonitorWorkArea {
                    x: i64::from(work_area.position.x),
                    y: i64::from(work_area.position.y),
                    width: i64::from(work_area.size.width),
                    height: i64::from(work_area.size.height),
                    scale_factor: monitor.scale_factor(),
                }
            })
            .collect();
        let current = PhysicalPoint {
            x: i64::from(notes_position.x),
            y: i64::from(notes_position.y),
        };
        let corrected = resolve_notes_window_position(
            Some(current),
            PhysicalExtent {
                width: i64::from(notes_size.width),
                height: i64::from(notes_size.height),
            },
            PhysicalRect {
                x: i64::from(main_position.x),
                y: i64::from(main_position.y),
                width: i64::from(main_size.width),
                height: i64::from(main_size.height),
            },
            &work_areas,
        )?;
        (corrected != current).then_some(corrected)
    })();

    let Some(position) = corrected_position else {
        return;
    };
    let (Ok(x), Ok(y)) = (i32::try_from(position.x), i32::try_from(position.y)) else {
        warn!("[window] Notes window DPI correction exceeded platform coordinate limits");
        return;
    };
    if notes_window
        .set_position(tauri::PhysicalPosition::new(x, y))
        .is_err()
    {
        warn!("[window] Unable to apply Notes window DPI correction");
    }
}

pub(crate) fn snapshot_notes_window_position(
    notes_window: &WebviewWindow,
    settings: &SettingsManager,
) {
    let Ok(position) = notes_window.outer_position() else {
        warn!("[window] Unable to query Notes window position for persistence");
        return;
    };
    if settings
        .save_notes_window_position(Some((position.x, position.y)))
        .is_err()
    {
        warn!("[window] Unable to persist Notes window position");
    }
}

fn resolve_notes_window_position(
    saved_position: Option<PhysicalPoint>,
    notes_size: PhysicalExtent,
    main_window: PhysicalRect,
    monitors: &[MonitorWorkArea],
) -> Option<PhysicalPoint> {
    if notes_size.width <= 0 || notes_size.height <= 0 || monitors.is_empty() {
        return None;
    }

    if let Some(saved_position) = saved_position {
        let saved_window = PhysicalRect::at(saved_position, notes_size);
        if monitors
            .iter()
            .any(|monitor| contains(monitor.rect(), saved_window))
        {
            return Some(saved_position);
        }

        if let Some(monitor) = monitors
            .iter()
            .map(|monitor| (monitor, intersection_area(monitor.rect(), saved_window)))
            .filter(|(_, intersection)| *intersection > 0)
            .max_by_key(|(_, intersection)| *intersection)
            .map(|(monitor, _)| monitor)
        {
            return Some(clamp_to_monitor(saved_position, notes_size, monitor.rect()));
        }
    }

    let main_monitor = monitors
        .iter()
        .max_by_key(|monitor| intersection_area(monitor.rect(), main_window))?;
    let gap = (NOTES_WINDOW_GAP_LOGICAL_PX * main_monitor.scale_factor)
        .round()
        .max(1.0) as i64;
    let left = PhysicalPoint {
        x: main_window
            .x
            .saturating_sub(gap)
            .saturating_sub(notes_size.width),
        y: main_window.y,
    };
    if monitors
        .iter()
        .any(|monitor| contains(monitor.rect(), PhysicalRect::at(left, notes_size)))
    {
        return Some(left);
    }

    let right = PhysicalPoint {
        x: main_window.right().saturating_add(gap),
        y: main_window.y,
    };
    if monitors
        .iter()
        .any(|monitor| contains(monitor.rect(), PhysicalRect::at(right, notes_size)))
    {
        return Some(right);
    }

    Some(clamp_to_monitor(left, notes_size, main_monitor.rect()))
}

fn contains(container: PhysicalRect, candidate: PhysicalRect) -> bool {
    candidate.x >= container.x
        && candidate.y >= container.y
        && candidate.right() <= container.right()
        && candidate.bottom() <= container.bottom()
}

fn intersection_area(left: PhysicalRect, right: PhysicalRect) -> i64 {
    let width = left
        .right()
        .min(right.right())
        .saturating_sub(left.x.max(right.x))
        .max(0);
    let height = left
        .bottom()
        .min(right.bottom())
        .saturating_sub(left.y.max(right.y))
        .max(0);
    width.saturating_mul(height)
}

fn clamp_to_monitor(
    position: PhysicalPoint,
    size: PhysicalExtent,
    monitor: PhysicalRect,
) -> PhysicalPoint {
    let max_x = monitor.right().saturating_sub(size.width).max(monitor.x);
    let max_y = monitor.bottom().saturating_sub(size.height).max(monitor.y);
    PhysicalPoint {
        x: position.x.clamp(monitor.x, max_x),
        y: position.y.clamp(monitor.y, max_y),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        enqueue_pending_context, ensure_main_window, ensure_notes_window,
        remove_newest_pending_on_error, resolve_notes_window_position,
        take_pending_context_for_notes, MonitorWorkArea, PhysicalExtent, PhysicalPoint,
        PhysicalRect, MAX_PENDING_OPERATOR_NOTE_CONTEXTS, NOTES_WINDOW_CLOSE_REQUESTED_EVENT,
        NOTES_WINDOW_ENTRY, NOTES_WINDOW_STATE_CHANGED_EVENT,
    };
    use crate::models::OperatorNoteContext;
    use parking_lot::Mutex;
    use std::collections::VecDeque;

    #[test]
    fn notes_window_commands_are_label_scoped() {
        assert!(ensure_notes_window("notes").is_ok());
        assert!(ensure_notes_window("main").is_err());
        assert!(ensure_notes_window("incoming-call-42").is_err());

        assert!(ensure_main_window("main").is_ok());
        assert!(ensure_main_window("notes").is_err());
        assert!(ensure_main_window("incoming-call-42").is_err());
    }

    #[test]
    fn notes_window_entry_loads_the_frontend_before_selecting_the_hash_route() {
        assert_eq!(NOTES_WINDOW_ENTRY, "index.html#/notes");
        assert!(!NOTES_WINDOW_ENTRY.starts_with('/'));
        assert!(!NOTES_WINDOW_ENTRY.contains('?'));
        assert_eq!(
            NOTES_WINDOW_CLOSE_REQUESTED_EVENT,
            "notes-window-close-requested"
        );
        assert_eq!(
            NOTES_WINDOW_STATE_CHANGED_EVENT,
            "notes-window-state-changed"
        );
    }

    #[test]
    fn pending_context_queue_is_fifo_and_bounded() {
        let pending = Mutex::new(VecDeque::new());
        for index in 0..MAX_PENDING_OPERATOR_NOTE_CONTEXTS {
            enqueue_pending_context(
                &pending,
                OperatorNoteContext {
                    subject_name: Some(format!("Synthetic {index}")),
                    ..OperatorNoteContext::default()
                },
            )
            .expect("queue context");
        }
        assert!(enqueue_pending_context(&pending, OperatorNoteContext::default()).is_err());
        assert_eq!(pending.lock().len(), MAX_PENDING_OPERATOR_NOTE_CONTEXTS);

        for index in 0..MAX_PENDING_OPERATOR_NOTE_CONTEXTS {
            let context = pending.lock().pop_front().expect("queued context");
            assert_eq!(context.subject_name, Some(format!("Synthetic {index}")));
        }
    }

    #[test]
    fn failed_window_action_removes_only_newest_context() {
        let pending = Mutex::new(VecDeque::from([
            OperatorNoteContext {
                subject_name: Some("Earlier".to_string()),
                ..OperatorNoteContext::default()
            },
            OperatorNoteContext {
                subject_name: Some("Newest".to_string()),
                ..OperatorNoteContext::default()
            },
        ]));

        let result: Result<(), String> =
            remove_newest_pending_on_error::<(), _>(Err(()), &pending, true, "synthetic error");

        assert_eq!(result.unwrap_err(), "synthetic error");
        let pending = pending.lock();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].subject_name.as_deref(), Some("Earlier"));
    }

    #[test]
    fn taking_pending_context_moves_it_to_the_bounded_approval_queue() {
        let context = OperatorNoteContext {
            subject_name: Some("Synthetic".to_string()),
            ..OperatorNoteContext::default()
        };
        let pending = Mutex::new(VecDeque::from([context.clone()]));
        let approved = Mutex::new(VecDeque::new());

        let taken = take_pending_context_for_notes(&pending, &approved).expect("pending context");
        assert!(taken == context);
        assert!(pending.lock().is_empty());
        assert!(approved
            .lock()
            .front()
            .is_some_and(|approved| approved == &context));
        assert!(take_pending_context_for_notes(&pending, &approved).is_none());
    }

    fn monitor(x: i64, y: i64, width: i64, height: i64) -> MonitorWorkArea {
        MonitorWorkArea {
            x,
            y,
            width,
            height,
            scale_factor: 1.0,
        }
    }

    #[test]
    fn notes_window_defaults_to_left_of_main_window() {
        let position = resolve_notes_window_position(
            None,
            PhysicalExtent {
                width: 400,
                height: 600,
            },
            PhysicalRect {
                x: 800,
                y: 100,
                width: 800,
                height: 600,
            },
            &[monitor(0, 0, 1920, 1080)],
        );

        assert_eq!(position, Some(PhysicalPoint { x: 388, y: 100 }));
    }

    #[test]
    fn notes_window_gap_uses_main_monitor_scale_factor() {
        let position = resolve_notes_window_position(
            None,
            PhysicalExtent {
                width: 400,
                height: 600,
            },
            PhysicalRect {
                x: 800,
                y: 100,
                width: 800,
                height: 600,
            },
            &[MonitorWorkArea {
                scale_factor: 1.5,
                ..monitor(0, 0, 1920, 1080)
            }],
        );

        assert_eq!(position, Some(PhysicalPoint { x: 382, y: 100 }));
    }

    #[test]
    fn notes_window_uses_adjacent_monitor_on_the_left() {
        let position = resolve_notes_window_position(
            None,
            PhysicalExtent {
                width: 400,
                height: 600,
            },
            PhysicalRect {
                x: 1920,
                y: 100,
                width: 800,
                height: 600,
            },
            &[monitor(0, 0, 1920, 1080), monitor(1920, 0, 1920, 1080)],
        );

        assert_eq!(position, Some(PhysicalPoint { x: 1508, y: 100 }));
    }

    #[test]
    fn notes_window_uses_right_when_left_cannot_fit() {
        let position = resolve_notes_window_position(
            None,
            PhysicalExtent {
                width: 400,
                height: 600,
            },
            PhysicalRect {
                x: 100,
                y: 100,
                width: 800,
                height: 600,
            },
            &[monitor(0, 0, 1920, 1080)],
        );

        assert_eq!(position, Some(PhysicalPoint { x: 912, y: 100 }));
    }

    #[test]
    fn notes_window_clamps_when_neither_side_can_fit() {
        let position = resolve_notes_window_position(
            None,
            PhysicalExtent {
                width: 400,
                height: 600,
            },
            PhysicalRect {
                x: 200,
                y: 100,
                width: 600,
                height: 600,
            },
            &[monitor(0, 0, 1000, 1080)],
        );

        assert_eq!(position, Some(PhysicalPoint { x: 0, y: 100 }));
    }

    #[test]
    fn fully_valid_saved_notes_position_is_preserved_exactly() {
        let saved = PhysicalPoint { x: 1300, y: 240 };
        let position = resolve_notes_window_position(
            Some(saved),
            PhysicalExtent {
                width: 400,
                height: 600,
            },
            PhysicalRect {
                x: 200,
                y: 100,
                width: 800,
                height: 600,
            },
            &[monitor(0, 0, 1920, 1080)],
        );

        assert_eq!(position, Some(saved));
    }

    #[test]
    fn partially_visible_saved_notes_position_is_clamped_onscreen() {
        let position = resolve_notes_window_position(
            Some(PhysicalPoint { x: 1800, y: 900 }),
            PhysicalExtent {
                width: 400,
                height: 300,
            },
            PhysicalRect {
                x: 200,
                y: 100,
                width: 800,
                height: 600,
            },
            &[monitor(0, 0, 1920, 1080)],
        );

        assert_eq!(position, Some(PhysicalPoint { x: 1520, y: 780 }));
    }

    #[test]
    fn fully_offscreen_saved_notes_position_uses_main_window_fallback() {
        let position = resolve_notes_window_position(
            Some(PhysicalPoint { x: 5000, y: 5000 }),
            PhysicalExtent {
                width: 400,
                height: 600,
            },
            PhysicalRect {
                x: 800,
                y: 100,
                width: 800,
                height: 600,
            },
            &[monitor(0, 0, 1920, 1080)],
        );

        assert_eq!(position, Some(PhysicalPoint { x: 388, y: 100 }));
    }

    #[test]
    fn notes_window_placement_supports_negative_monitor_coordinates() {
        let position = resolve_notes_window_position(
            None,
            PhysicalExtent {
                width: 400,
                height: 500,
            },
            PhysicalRect {
                x: -800,
                y: -100,
                width: 700,
                height: 600,
            },
            &[monitor(-1920, -200, 1920, 1080)],
        );

        assert_eq!(position, Some(PhysicalPoint { x: -1212, y: -100 }));
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    #[test]
    fn popup_recovery_only_applies_to_live_unanswered_incoming_calls() {
        let status = |direction, state| {
            Some(IncomingCallStatus {
                call_id: 42,
                direction,
                state,
            })
        };
        for state in [CallState::Ringing, CallState::Connecting] {
            assert!(awaiting_incoming_answer(status(
                CallDirection::Incoming,
                state.clone()
            )));
            assert!(!awaiting_incoming_answer(status(
                CallDirection::Outgoing,
                state
            )));
        }
        for state in [
            CallState::Connected,
            CallState::OnHold,
            CallState::Transferring,
            CallState::Disconnected,
        ] {
            assert!(!awaiting_incoming_answer(status(
                CallDirection::Incoming,
                state
            )));
        }
        assert!(!awaiting_incoming_answer(None));
    }

    #[cfg(windows)]
    #[test]
    fn popup_repairs_visibility_and_topmost_without_activating_or_moving() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        };
        let topmost = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        assert_eq!(popup_position_flags(true, topmost), None);
        for (visible, style) in [
            (false, topmost),
            (false, WS_EX_TOOLWINDOW),
            (true, WS_EX_TOOLWINDOW),
        ] {
            assert_eq!(
                popup_position_flags(visible, style),
                Some(SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW)
            );
        }
    }

    #[test]
    fn lifecycle_reporting_derives_identity_and_cannot_forge_other_events() {
        let (event, payload) =
            call_popup_lifecycle_event("incoming-call-42", CallPopupLifecycleStatus::Ready)
                .unwrap();
        assert_eq!(event, "call-popup-ui-ready");
        assert_eq!(
            payload,
            serde_json::json!({"label":"incoming-call-42","kind":"incomingCall"})
        );
        let (event, payload) =
            call_popup_lifecycle_event("incoming-call-42", CallPopupLifecycleStatus::RuntimeError)
                .unwrap();
        assert_eq!(event, "call-popup-ui-error");
        assert_eq!(payload["reason"], "runtime_error");
        for label in ["main", "notes", "incoming-call-042", "incoming-call-0"] {
            assert!(call_popup_lifecycle_event(label, CallPopupLifecycleStatus::Ready).is_err());
        }
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../../capabilities/incoming-call.json")).unwrap();
        assert!(capability["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "incoming-call-commands"));
        assert!(!capability["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "core:event:allow-emit-to"));
        assert!(
            include_str!("../../permissions/incoming-call-commands.toml")
                .contains("\"report_call_popup_lifecycle\"")
        );
        assert!(!include_str!("../../permissions/main-commands.toml")
            .contains("\"report_call_popup_lifecycle\""));
    }
    fn monitors() -> Vec<MonitorWorkArea> {
        vec![
            MonitorWorkArea {
                x: -1920,
                y: 0,
                width: 1920,
                height: 1040,
                scale_factor: 1.0,
            },
            MonitorWorkArea {
                x: 0,
                y: 0,
                width: 2560,
                height: 1400,
                scale_factor: 1.5,
            },
        ]
    }
    #[test]
    fn call_labels_are_exact_and_cannot_target_other_windows() {
        assert_eq!(popup_call_id("incoming-call-42").unwrap(), 42);
        for label in [
            "main",
            "notes",
            "incoming-call-0",
            "incoming-call-042",
            "incoming-call--1",
            "incoming-call-4294967296",
        ] {
            assert!(popup_call_id(label).is_err());
        }
    }
    #[test]
    fn restoration_preserves_negative_monitor_coordinates_and_recovers_missing_monitors() {
        let size = PhysicalExtent {
            width: 400,
            height: 600,
        };
        let main = PhysicalRect {
            x: 20,
            y: 20,
            width: 400,
            height: 600,
        };
        let saved = PhysicalPoint { x: -1800, y: 100 };
        assert_eq!(
            restore_visible_position(Some(saved), size, main, &monitors()),
            Some(saved)
        );
        for saved in [
            PhysicalPoint {
                x: -32000,
                y: -32000,
            },
            PhysicalPoint { x: 9000, y: 9000 },
        ] {
            let point = restore_visible_position(Some(saved), size, main, &monitors()).unwrap();
            assert!(monitors()
                .iter()
                .any(|m| contains(m.rect(), PhysicalRect::at(point, size))));
        }
        assert!(restore_visible_position(None, size, main, &[]).is_none());
    }
    #[test]
    fn popup_placement_avoids_existing_popups_and_taskbar_at_mixed_dpi() {
        let main = PhysicalRect {
            x: 100,
            y: 100,
            width: 400,
            height: 700,
        };
        let size = PhysicalExtent {
            width: 360,
            height: 400,
        };
        let logical_size = tauri::PhysicalSize::new(360u32, 400u32).to_logical(1.5);
        let first =
            resolve_call_popup_position(None, logical_size, Some(main), &monitors(), &[], false)
                .unwrap();
        assert_eq!(first.x, 518);
        let obstacle = PhysicalRect::at(first, size);
        let next = resolve_call_popup_position(
            Some(first),
            logical_size,
            Some(main),
            &monitors(),
            &[obstacle],
            false,
        )
        .unwrap();
        assert_eq!(intersection_area(obstacle, PhysicalRect::at(next, size)), 0);
        assert!(monitors()
            .iter()
            .any(|m| contains(m.rect(), PhysicalRect::at(next, size))));
    }

    #[test]
    fn saved_call_popup_position_over_main_is_ignored() {
        let displays = [MonitorWorkArea {
            x: 0,
            y: 0,
            width: 1200,
            height: 1000,
            scale_factor: 1.0,
        }];
        let main = PhysicalRect {
            x: 120,
            y: 80,
            width: 500,
            height: 900,
        };
        let size = PhysicalExtent {
            width: 320,
            height: 430,
        };
        let saved = PhysicalPoint { x: 100, y: 100 };
        for randomize in [false, true] {
            let point = resolve_call_popup_position(
                Some(saved),
                tauri::LogicalSize::new(320.0, 430.0),
                Some(main),
                &displays,
                &[],
                randomize,
            )
            .unwrap();
            assert_eq!(intersection_area(main, PhysicalRect::at(point, size)), 0);
        }
        let safe = PhysicalPoint { x: 700, y: 270 };
        assert_eq!(
            resolve_call_popup_position(
                Some(safe),
                tauri::LogicalSize::new(320.0, 430.0),
                Some(main),
                &displays,
                &[],
                true
            ),
            Some(safe)
        );
    }

    #[test]
    fn maximized_main_with_no_second_display_keeps_the_popup_on_screen() {
        let displays = monitors();
        let display = &displays[..1];
        let size = tauri::LogicalSize::new(320.0, 430.0);
        let main = Some(display[0].rect());
        let Some(CallPopupTarget::Move {
            point,
            allow_main_overlap: true,
        }) = plan_call_popup(None, None, size, main, display, &[], false)
        else {
            panic!("a maximized main window must not block a separate popup");
        };
        let extent = PhysicalExtent {
            width: 320,
            height: 430,
        };
        assert!(contains(display[0].rect(), PhysicalRect::at(point, extent)));
        assert!(resolve_call_popup_position(None, size, None, display, &[], false).is_some());
        let current = PhysicalRect::at(point, extent);
        assert_eq!(
            plan_call_popup(Some(current), None, size, main, display, &[], true),
            Some(CallPopupTarget::Keep(current))
        );
        // A second display with free space takes priority over main overlap.
        let Some(CallPopupTarget::Move {
            point,
            allow_main_overlap: false,
        }) = plan_call_popup(
            Some(current),
            Some(point),
            size,
            main,
            &displays,
            &[],
            false,
        )
        else {
            panic!("expected relocation onto the second display");
        };
        let scaled = PhysicalExtent {
            width: 480,
            height: 645,
        };
        assert!(contains(
            displays[1].rect(),
            PhysicalRect::at(point, scaled)
        ));
    }

    #[test]
    fn overlapping_main_does_not_allow_covering_another_call_or_the_taskbar() {
        let display = MonitorWorkArea {
            x: 0,
            y: 0,
            width: 960,
            height: 645,
            scale_factor: 1.5,
        };
        let main = Some(PhysicalRect {
            x: 150,
            width: 660,
            ..display.rect()
        });
        let size = tauri::LogicalSize::new(320.0, 430.0);
        let sibling = PhysicalRect {
            width: 480,
            ..display.rect()
        };
        let saved = PhysicalPoint { x: 0, y: 0 };
        for randomize in [true, false] {
            assert_eq!(
                plan_call_popup(
                    Some(sibling),
                    Some(saved),
                    size,
                    main,
                    &[display],
                    &[sibling],
                    randomize
                ),
                Some(CallPopupTarget::Move {
                    point: PhysicalPoint { x: 480, y: 0 },
                    allow_main_overlap: true,
                }),
            );
        }
        let blocked = PhysicalRect {
            width: 481,
            ..sibling
        };
        assert_eq!(
            plan_call_popup(None, None, size, main, &[display], &[blocked], false),
            None
        );
        let too_short = MonitorWorkArea {
            height: 644,
            ..display
        };
        assert_eq!(
            plan_call_popup(None, None, size, main, &[too_short], &[], false),
            None
        );
    }

    #[test]
    fn a_visible_card_only_needs_relocation_when_the_restored_main_covers_it() {
        let display = MonitorWorkArea {
            x: 0,
            y: 0,
            width: 1200,
            height: 800,
            scale_factor: 1.0,
        };
        let size = PhysicalExtent {
            width: 320,
            height: 430,
        };
        let current = PhysicalRect::at(PhysicalPoint { x: 300, y: 80 }, size);
        let previous_main = PhysicalRect {
            x: 0,
            y: 0,
            width: 300,
            height: 800,
        };
        let restored_main = PhysicalRect {
            width: 550,
            ..previous_main
        };
        assert!(call_popup_fits(current, None, &[display], &[]));
        assert!(call_popup_fits(
            current,
            Some(previous_main),
            &[display],
            &[]
        ));
        assert!(!call_popup_fits(
            current,
            Some(restored_main),
            &[display],
            &[]
        ));
        let point = resolve_call_popup_position(
            None,
            tauri::LogicalSize::new(320.0, 430.0),
            Some(restored_main),
            &[display],
            &[],
            false,
        )
        .unwrap();
        assert!(call_popup_fits(
            PhysicalRect::at(point, size),
            Some(restored_main),
            &[display],
            &[]
        ));
        assert!(!call_popup_fits(
            PhysicalRect::at(point, size),
            Some(display.rect()),
            &[display],
            &[]
        ));
    }

    #[test]
    fn call_popup_fits_exactly_between_main_and_another_call() {
        let display = MonitorWorkArea {
            x: 0,
            y: 0,
            width: 1000,
            height: 700,
            scale_factor: 1.0,
        };
        let main = PhysicalRect {
            x: 0,
            y: 0,
            width: 240,
            height: 700,
        };
        let other_call = PhysicalRect {
            x: 560,
            y: 0,
            width: 440,
            height: 700,
        };
        assert_eq!(
            resolve_call_popup_position(
                None,
                tauri::LogicalSize::new(320.0, 430.0),
                Some(main),
                &[display],
                &[other_call],
                false
            ),
            Some(PhysicalPoint { x: 240, y: 0 })
        );
        assert_eq!(
            resolve_call_popup_position(
                None,
                tauri::LogicalSize::new(321.0, 430.0),
                Some(main),
                &[display],
                &[other_call],
                false
            ),
            None
        );
    }

    #[test]
    fn call_popup_uses_its_size_on_the_destination_display() {
        let displays = [
            MonitorWorkArea {
                x: 0,
                y: 0,
                width: 1200,
                height: 800,
                scale_factor: 1.0,
            },
            MonitorWorkArea {
                x: -600,
                y: 0,
                width: 600,
                height: 800,
                scale_factor: 1.5,
            },
        ];
        let main = displays[0].rect();
        // This saved origin would be completely on the left display at 100% scale.
        let saved = PhysicalPoint { x: -390, y: 70 };
        let point = resolve_call_popup_position(
            Some(saved),
            tauri::LogicalSize::new(320.0, 430.0),
            Some(main),
            &displays,
            &[],
            false,
        )
        .unwrap();
        let actual = PhysicalRect::at(
            point,
            PhysicalExtent {
                width: 480,
                height: 645,
            },
        );
        assert!(contains(displays[1].rect(), actual));
        assert_eq!(intersection_area(actual, main), 0);
    }
}
