//! Validated IPC boundary for operator notes and reminders.

use super::prelude::*;
use crate::error::AppError;
use jiff::Timestamp;
use tauri::Emitter;

const MAX_NOTE_BODY_CHARS: usize = 4_096;
const MAX_NOTE_BODY_BYTES: usize = MAX_OPERATOR_NOTE_BODY_BYTES;
const MAX_CONTEXT_ID_CHARS: usize = 128;
const MAX_CONTEXT_ID_BYTES: usize = MAX_OPERATOR_NOTE_CONTEXT_ID_BYTES;
const MAX_SUBJECT_NAME_CHARS: usize = 160;
const MAX_SUBJECT_NAME_BYTES: usize = MAX_OPERATOR_NOTE_SUBJECT_BYTES;
const MAX_SUBJECT_NUMBER_CHARS: usize = 128;
const MAX_SUBJECT_NUMBER_BYTES: usize = MAX_OPERATOR_NOTE_SUBJECT_BYTES;
const MAX_DUE_TIMESTAMP_CHARS: usize = 128;
const MAX_DUE_TIMESTAMP_BYTES: usize = MAX_OPERATOR_NOTE_DUE_TIMESTAMP_BYTES;
const MAX_APPROVED_OPERATOR_NOTE_CONTEXTS: usize = 8;
const MAX_LISTED_OPERATOR_NOTES: u32 = crate::db::MAX_STORED_OPERATOR_NOTES as u32;

#[tauri::command]
pub(crate) async fn list_operator_notes(
    window: WebviewWindow,
    state: State<'_, AppState>,
    filter: OperatorNoteFilter,
) -> Result<Vec<OperatorNote>, String> {
    ensure_notes_manager_window(window.label())?;
    state
        .db
        .list_operator_notes(filter, MAX_LISTED_OPERATOR_NOTES)
        .map_err(|error| stable_note_error(error, "Unable to load operator notes"))
}

#[tauri::command]
pub(crate) async fn create_operator_note(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    payload: OperatorNotePayload,
) -> Result<OperatorNote, String> {
    ensure_notes_manager_window(window.label())?;
    let mut payload = normalize_and_validate_operator_note_payload(payload)?;
    let context = canonicalize_operator_note_context(
        state.inner(),
        operator_note_context_from_payload(&payload),
    )?;
    set_operator_note_payload_context(&mut payload, &context);
    let context_was_approved =
        consume_approved_operator_note_context(&state.approved_operator_note_contexts, &context)?;
    let note = match state.db.create_operator_note(&payload, &utc_now_string()) {
        Ok(note) => note,
        Err(error) => {
            if context_was_approved {
                remember_approved_operator_note_context(
                    &state.approved_operator_note_contexts,
                    context,
                );
            }
            return Err(stable_note_error(error, "Unable to create operator note"));
        }
    };
    publish_notes_changed(&app, &state);
    state.reminders.wake();
    Ok(note)
}

#[tauri::command]
pub(crate) async fn update_operator_note(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    payload: OperatorNotePayload,
) -> Result<OperatorNote, String> {
    ensure_notes_manager_window(window.label())?;
    validate_context_id("Operator note ID", &id)?;
    let payload = normalize_and_validate_operator_note_update(payload)?;
    let note = state
        .db
        .update_operator_note(&id, &payload, &utc_now_string())
        .map_err(|error| stable_note_error(error, "Unable to update operator note"))?;
    publish_notes_changed(&app, &state);
    state.reminders.wake();
    Ok(note)
}

#[tauri::command]
pub(crate) async fn set_operator_note_completed(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    completed: bool,
) -> Result<OperatorNote, String> {
    ensure_notes_manager_window(window.label())?;
    validate_context_id("Operator note ID", &id)?;
    let note = state
        .db
        .set_operator_note_completed(&id, completed, &utc_now_string())
        .map_err(|error| stable_note_error(error, "Unable to update operator note"))?;
    publish_notes_changed(&app, &state);
    state.reminders.wake();
    Ok(note)
}

#[tauri::command]
pub(crate) async fn delete_operator_note(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    ensure_notes_manager_window(window.label())?;
    validate_context_id("Operator note ID", &id)?;
    state
        .db
        .delete_operator_note(&id)
        .map_err(|error| stable_note_error(error, "Unable to delete operator note"))?;
    publish_notes_changed(&app, &state);
    state.reminders.wake();
    Ok(())
}

#[tauri::command]
pub(crate) async fn get_operator_note_summary(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<OperatorNoteSummary, String> {
    ensure_notes_summary_window(window.label())?;
    state
        .db
        .get_operator_note_summary(&utc_now_string())
        .map_err(|error| stable_note_error(error, "Unable to load operator note summary"))
}

pub(crate) fn utc_now_string() -> String {
    format!("{:.3}", Timestamp::now())
}

fn ensure_notes_manager_window(label: &str) -> Result<(), String> {
    if label == "notes" {
        Ok(())
    } else {
        Err("This command is available only to the Notes window".to_string())
    }
}

fn ensure_notes_summary_window(label: &str) -> Result<(), String> {
    if matches!(label, "main" | "notes") {
        Ok(())
    } else {
        Err("This window is not authorized to read the operator note summary".to_string())
    }
}

pub(crate) fn normalize_and_validate_operator_note_context(
    mut context: OperatorNoteContext,
) -> Result<OperatorNoteContext, String> {
    validate_raw_operator_note_context_bounds(&context)?;
    context.contact_id = normalize_optional(context.contact_id);
    context.call_record_id = normalize_optional(context.call_record_id);
    context.account_id = normalize_optional(context.account_id);
    context.subject_name = normalize_optional(context.subject_name);
    context.subject_number = normalize_optional(context.subject_number);

    validate_optional_context_id("Contact ID", context.contact_id.as_deref())?;
    validate_optional_context_id("Call record ID", context.call_record_id.as_deref())?;
    validate_optional_context_id("Account ID", context.account_id.as_deref())?;
    validate_optional_text(
        "Subject name",
        context.subject_name.as_deref(),
        MAX_SUBJECT_NAME_CHARS,
        MAX_SUBJECT_NAME_BYTES,
    )?;
    validate_optional_text(
        "Subject number",
        context.subject_number.as_deref(),
        MAX_SUBJECT_NUMBER_CHARS,
        MAX_SUBJECT_NUMBER_BYTES,
    )?;
    Ok(context)
}

fn normalize_and_validate_operator_note_payload(
    mut payload: OperatorNotePayload,
) -> Result<OperatorNotePayload, String> {
    validate_raw_operator_note_payload_bounds(&payload)?;
    payload.body = payload
        .body
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_string();
    validate_note_body(&payload.body)?;
    payload.due_at_utc = normalize_due_at(payload.due_at_utc)?;

    let context = normalize_and_validate_operator_note_context(OperatorNoteContext {
        contact_id: payload.contact_id,
        call_record_id: payload.call_record_id,
        account_id: payload.account_id,
        subject_name: payload.subject_name,
        subject_number: payload.subject_number,
    })?;
    payload.contact_id = context.contact_id;
    payload.call_record_id = context.call_record_id;
    payload.account_id = context.account_id;
    payload.subject_name = context.subject_name;
    payload.subject_number = context.subject_number;
    Ok(payload)
}

fn normalize_and_validate_operator_note_update(
    mut payload: OperatorNotePayload,
) -> Result<OperatorNotePayload, String> {
    validate_raw_operator_note_payload_bounds(&payload)?;
    payload.body = payload
        .body
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_string();
    validate_note_body(&payload.body)?;
    payload.due_at_utc = normalize_due_at(payload.due_at_utc)?;
    Ok(payload)
}

pub(crate) fn canonicalize_operator_note_context(
    state: &AppState,
    context: OperatorNoteContext,
) -> Result<OperatorNoteContext, String> {
    let context = normalize_and_validate_operator_note_context(context)?;
    let context = state
        .db
        .canonicalize_operator_note_context(&context)
        .map_err(|error| stable_note_error(error, "Unable to validate operator note context"))?;
    if context.account_id.as_deref().is_some_and(|account_id| {
        context.call_record_id.is_none() && state.settings.get_account(account_id).is_none()
    }) {
        return Err("Operator note account context was not found".to_string());
    }
    Ok(context)
}

pub(crate) fn remember_approved_operator_note_context(
    approved: &parking_lot::Mutex<std::collections::VecDeque<OperatorNoteContext>>,
    context: OperatorNoteContext,
) {
    let mut approved = approved.lock();
    if approved.len() == MAX_APPROVED_OPERATOR_NOTE_CONTEXTS {
        let _ = approved.pop_front();
    }
    approved.push_back(context);
}

fn consume_approved_operator_note_context(
    approved: &parking_lot::Mutex<std::collections::VecDeque<OperatorNoteContext>>,
    context: &OperatorNoteContext,
) -> Result<bool, String> {
    if operator_note_context_is_empty(context) {
        return Ok(false);
    }
    let mut approved = approved.lock();
    let Some(index) = approved
        .iter()
        .position(|approved| approved_operator_note_context_matches(approved, context))
    else {
        return Err("Operator note context is no longer available".to_string());
    };
    let _ = approved.remove(index);
    Ok(true)
}

fn approved_operator_note_context_matches(
    approved: &OperatorNoteContext,
    requested: &OperatorNoteContext,
) -> bool {
    if requested.contact_id.is_some() || requested.call_record_id.is_some() {
        approved.contact_id == requested.contact_id
            && approved.call_record_id == requested.call_record_id
            && approved.account_id == requested.account_id
    } else {
        approved == requested
    }
}

fn operator_note_context_is_empty(context: &OperatorNoteContext) -> bool {
    context.contact_id.is_none()
        && context.call_record_id.is_none()
        && context.account_id.is_none()
        && context.subject_name.is_none()
        && context.subject_number.is_none()
}

fn operator_note_context_from_payload(payload: &OperatorNotePayload) -> OperatorNoteContext {
    OperatorNoteContext {
        contact_id: payload.contact_id.clone(),
        call_record_id: payload.call_record_id.clone(),
        account_id: payload.account_id.clone(),
        subject_name: payload.subject_name.clone(),
        subject_number: payload.subject_number.clone(),
    }
}

fn set_operator_note_payload_context(
    payload: &mut OperatorNotePayload,
    context: &OperatorNoteContext,
) {
    payload.contact_id = context.contact_id.clone();
    payload.call_record_id = context.call_record_id.clone();
    payload.account_id = context.account_id.clone();
    payload.subject_name = context.subject_name.clone();
    payload.subject_number = context.subject_number.clone();
}

fn validate_raw_operator_note_payload_bounds(payload: &OperatorNotePayload) -> Result<(), String> {
    if payload.body.len() > MAX_NOTE_BODY_BYTES {
        return Err("Operator note text is too long".to_string());
    }
    if payload
        .due_at_utc
        .as_deref()
        .is_some_and(|value| value.len() > MAX_DUE_TIMESTAMP_BYTES)
    {
        return Err("Reminder time is too long".to_string());
    }
    validate_raw_operator_note_context_bounds(&operator_note_context_from_payload(payload))
}

fn validate_raw_operator_note_context_bounds(context: &OperatorNoteContext) -> Result<(), String> {
    for (label, value, max_bytes) in [
        (
            "Contact ID",
            context.contact_id.as_deref(),
            MAX_CONTEXT_ID_BYTES,
        ),
        (
            "Call record ID",
            context.call_record_id.as_deref(),
            MAX_CONTEXT_ID_BYTES,
        ),
        (
            "Account ID",
            context.account_id.as_deref(),
            MAX_CONTEXT_ID_BYTES,
        ),
        (
            "Subject name",
            context.subject_name.as_deref(),
            MAX_SUBJECT_NAME_BYTES,
        ),
        (
            "Subject number",
            context.subject_number.as_deref(),
            MAX_SUBJECT_NUMBER_BYTES,
        ),
    ] {
        if value.is_some_and(|value| value.len() > max_bytes) {
            return Err(format!("{label} is too long"));
        }
    }
    Ok(())
}

fn normalize_due_at(value: Option<String>) -> Result<Option<String>, String> {
    let Some(value) = normalize_optional(value) else {
        return Ok(None);
    };
    if value.chars().count() > MAX_DUE_TIMESTAMP_CHARS || value.len() > MAX_DUE_TIMESTAMP_BYTES {
        return Err("Reminder time is too long".to_string());
    }
    let parsed = crate::timestamps::parse_utc(&value)
        .ok_or_else(|| "Reminder time must be a valid RFC 3339 timestamp".to_string())?;
    if !(1970..=9999).contains(&parsed.year()) {
        return Err("Reminder time is outside the supported range".to_string());
    }
    Ok(Some(parsed.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()))
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

fn validate_note_body(value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err("Operator note text is required".to_string());
    }
    if value.chars().count() > MAX_NOTE_BODY_CHARS || value.len() > MAX_NOTE_BODY_BYTES {
        return Err("Operator note text is too long".to_string());
    }
    if value
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
    {
        return Err("Operator note text contains an unsupported control character".to_string());
    }
    Ok(())
}

fn validate_optional_context_id(label: &str, value: Option<&str>) -> Result<(), String> {
    if let Some(value) = value {
        validate_context_id(label, value)?;
    }
    Ok(())
}

fn validate_context_id(label: &str, value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("{label} is required"));
    }
    if value.chars().count() > MAX_CONTEXT_ID_CHARS
        || value.len() > MAX_CONTEXT_ID_BYTES
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_:.".contains(character))
    {
        return Err(format!("{label} is invalid"));
    }
    Ok(())
}

fn validate_optional_text(
    label: &str,
    value: Option<&str>,
    max_chars: usize,
    max_bytes: usize,
) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    if value.chars().count() > max_chars || value.len() > max_bytes {
        return Err(format!("{label} is too long"));
    }
    if value
        .chars()
        .any(|character| character.is_control() || is_bidirectional_format_control(character))
    {
        return Err(format!("{label} contains an unsupported control character"));
    }
    Ok(())
}

fn is_bidirectional_format_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

fn stable_note_error(error: AppError, fallback: &str) -> String {
    match error {
        AppError::InvalidArgument(message) | AppError::NotFound(message) => message,
        _ => fallback.to_string(),
    }
}

fn publish_notes_changed(app: &AppHandle, state: &AppState) {
    let Ok(summary) = state.db.get_operator_note_summary(&utc_now_string()) else {
        return;
    };
    let _ = app.emit_to("main", "operator-notes-changed", &summary);
    let _ = app.emit_to("notes", "operator-notes-changed", &summary);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_payload() -> OperatorNotePayload {
        OperatorNotePayload {
            body: "  Call back about the synthetic order.  ".to_string(),
            due_at_utc: Some("2026-07-21T13:30:00+04:00".to_string()),
            contact_id: Some(" contact-123 ".to_string()),
            call_record_id: Some("call-record-123".to_string()),
            account_id: Some("account-123".to_string()),
            subject_name: Some(" Synthetic Customer ".to_string()),
            subject_number: Some(" 1002 ".to_string()),
        }
    }

    #[test]
    fn note_payload_is_trimmed_and_due_time_is_canonical_utc() {
        let payload =
            normalize_and_validate_operator_note_payload(valid_payload()).expect("valid payload");

        assert_eq!(payload.body, "Call back about the synthetic order.");
        assert_eq!(
            payload.due_at_utc.as_deref(),
            Some("2026-07-21T09:30:00.000Z")
        );
        assert_eq!(payload.contact_id.as_deref(), Some("contact-123"));
        assert_eq!(payload.subject_name.as_deref(), Some("Synthetic Customer"));
    }

    #[test]
    fn note_payload_rejects_empty_oversized_and_control_text() {
        let mut payload = valid_payload();
        payload.body = " \n ".to_string();
        assert!(normalize_and_validate_operator_note_payload(payload).is_err());

        let mut payload = valid_payload();
        payload.body = "a".repeat(MAX_NOTE_BODY_CHARS + 1);
        assert!(normalize_and_validate_operator_note_payload(payload).is_err());

        let mut payload = valid_payload();
        payload.body = "safe\u{0000}unsafe".to_string();
        assert!(normalize_and_validate_operator_note_payload(payload).is_err());

        let mut payload = valid_payload();
        payload.body = "\u{1f642}".repeat((MAX_NOTE_BODY_BYTES / 4) + 1);
        assert_eq!(
            normalize_and_validate_operator_note_payload(payload)
                .err()
                .expect("oversized body must fail"),
            "Operator note text is too long"
        );
    }

    #[test]
    fn note_payload_rejects_invalid_timestamp_and_context() {
        let mut payload = valid_payload();
        payload.due_at_utc = Some("tomorrow".to_string());
        assert!(normalize_and_validate_operator_note_payload(payload).is_err());

        let mut payload = valid_payload();
        payload.contact_id = Some("../../settings".to_string());
        assert!(normalize_and_validate_operator_note_payload(payload).is_err());

        let mut payload = valid_payload();
        payload.subject_name = Some("Synthetic\r\nInjected".to_string());
        assert!(normalize_and_validate_operator_note_payload(payload).is_err());

        let mut payload = valid_payload();
        payload.subject_name = Some("Synthetic\u{202e}Customer".to_string());
        assert!(normalize_and_validate_operator_note_payload(payload).is_err());
    }

    #[test]
    fn reminder_timestamp_is_bounded_and_uses_supported_years() {
        assert_eq!(
            normalize_due_at(Some("2".repeat(MAX_DUE_TIMESTAMP_BYTES + 1))).unwrap_err(),
            "Reminder time is too long"
        );
        assert_eq!(
            normalize_due_at(Some("1969-12-31T23:59:59Z".to_string())).unwrap_err(),
            "Reminder time is outside the supported range"
        );
        assert_eq!(
            normalize_due_at(Some("1970-01-01T00:00:00Z".to_string())).unwrap(),
            Some("1970-01-01T00:00:00.000Z".to_string())
        );
        assert_eq!(
            normalize_due_at(Some("9999-12-31T23:59:59Z".to_string())).unwrap(),
            Some("9999-12-31T23:59:59.000Z".to_string())
        );
    }

    #[test]
    fn note_body_allows_multiline_text_and_tabs() {
        let mut payload = valid_payload();
        payload.body = "First line\r\nSecond\tline".to_string();

        let normalized =
            normalize_and_validate_operator_note_payload(payload).expect("valid multiline text");

        assert_eq!(normalized.body, "First line\nSecond\tline");
    }

    #[test]
    fn note_filter_rejects_unknown_wire_values() {
        assert!(serde_json::from_str::<OperatorNoteFilter>("\"open\"").is_ok());
        assert!(serde_json::from_str::<OperatorNoteFilter>("\"completed\"").is_ok());
        assert!(serde_json::from_str::<OperatorNoteFilter>("\"all\"").is_ok());
        assert!(serde_json::from_str::<OperatorNoteFilter>("\"overdue\"").is_err());
    }

    #[test]
    fn note_commands_enforce_requesting_window_labels() {
        assert!(ensure_notes_manager_window("notes").is_ok());
        assert!(ensure_notes_manager_window("main").is_err());
        assert!(ensure_notes_manager_window("incoming-call-42").is_err());

        assert!(ensure_notes_summary_window("main").is_ok());
        assert!(ensure_notes_summary_window("notes").is_ok());
        assert!(ensure_notes_summary_window("incoming-call-42").is_err());
    }

    #[test]
    fn only_empty_or_rust_approved_context_can_be_consumed_for_create() {
        let approved = parking_lot::Mutex::new(std::collections::VecDeque::new());
        assert!(!consume_approved_operator_note_context(
            &approved,
            &OperatorNoteContext::default()
        )
        .unwrap());

        let context = OperatorNoteContext {
            account_id: Some("account-123".to_string()),
            subject_name: Some("Synthetic Customer".to_string()),
            ..OperatorNoteContext::default()
        };
        assert_eq!(
            consume_approved_operator_note_context(&approved, &context).unwrap_err(),
            "Operator note context is no longer available"
        );

        remember_approved_operator_note_context(&approved, context.clone());
        assert!(consume_approved_operator_note_context(&approved, &context).unwrap());
        assert_eq!(
            consume_approved_operator_note_context(&approved, &context).unwrap_err(),
            "Operator note context is no longer available"
        );
    }

    #[test]
    fn approved_context_queue_is_bounded_and_evicts_the_oldest_entry() {
        let approved = parking_lot::Mutex::new(std::collections::VecDeque::new());
        for index in 0..=MAX_APPROVED_OPERATOR_NOTE_CONTEXTS {
            remember_approved_operator_note_context(
                &approved,
                OperatorNoteContext {
                    account_id: Some(format!("account-{index}")),
                    ..OperatorNoteContext::default()
                },
            );
        }

        let approved = approved.lock();
        assert_eq!(approved.len(), MAX_APPROVED_OPERATOR_NOTE_CONTEXTS);
        assert_eq!(
            approved
                .front()
                .and_then(|context| context.account_id.as_deref()),
            Some("account-1")
        );
        assert_eq!(
            approved
                .back()
                .and_then(|context| context.account_id.as_deref()),
            Some("account-8")
        );
    }

    #[test]
    fn durable_approved_context_matches_fresh_canonical_snapshots_by_identity() {
        let approved = OperatorNoteContext {
            contact_id: Some("contact-123".to_string()),
            account_id: Some("account-123".to_string()),
            subject_name: Some("Old snapshot".to_string()),
            subject_number: Some("1002".to_string()),
            ..OperatorNoteContext::default()
        };
        let refreshed = OperatorNoteContext {
            subject_name: Some("New canonical snapshot".to_string()),
            subject_number: Some("1003".to_string()),
            ..approved.clone()
        };
        assert!(approved_operator_note_context_matches(
            &approved, &refreshed
        ));

        let forged = OperatorNoteContext {
            contact_id: Some("other-contact".to_string()),
            ..refreshed
        };
        assert!(!approved_operator_note_context_matches(&approved, &forged));
    }
}
