//! Messaging, presence, and conference commands.

use super::prelude::*;
use crate::models;
use crate::sip::validation::{normalize_dial_target, validate_message_content};

#[tauri::command]
pub(crate) async fn send_message(
    state: State<'_, AppState>,
    mut payload: models::MessagePayload,
) -> Result<String, String> {
    validate_account_id(&payload.account_id)?;
    payload.remote_number = normalize_dial_target(&payload.remote_number)?;
    validate_message_content(&payload.content)?;
    let account = state
        .settings
        .get_account(&payload.account_id)
        .ok_or_else(account_not_found_error)?;
    let msg_id = state
        .sip
        .send_message(&payload.remote_number, &payload.content, &account)?;

    // Save outgoing message to database
    let outgoing = models::Message {
        id: msg_id.clone(),
        thread_id: format!(
            "thread_{}",
            payload
                .remote_number
                .replace(|c: char| !c.is_alphanumeric(), "_")
        ),
        remote_number: payload.remote_number.clone(),
        remote_name: String::new(),
        direction: models::MessageDirection::Outgoing,
        content: payload.content.clone(),
        timestamp: crate::timestamps::now(),
        status: models::MessageStatus::Sent,
        account_id: payload.account_id.clone(),
    };
    if let Err(e) = state.db.store_outgoing_message(&outgoing) {
        tracing::warn!("[APP] Failed to save outgoing message: {e}");
    }

    Ok(msg_id)
}

#[tauri::command]
pub(crate) async fn get_messages(
    state: State<'_, AppState>,
    thread_id: String,
    limit: Option<u32>,
) -> Result<Vec<models::Message>, String> {
    state
        .db
        .get_messages(&thread_id, limit)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn get_message_threads(
    state: State<'_, AppState>,
) -> Result<Vec<models::MessageThread>, String> {
    state.db.get_message_threads().map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn delete_message_thread(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<(), String> {
    state
        .db
        .delete_message_thread(&thread_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn mark_messages_read(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<(), String> {
    state
        .db
        .mark_messages_read(&thread_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn retry_message(
    state: State<'_, AppState>,
    message_id: String,
    remote_number: String,
    content: String,
    account_id: String,
) -> Result<String, String> {
    validate_account_id(&account_id)?;
    let remote_number = normalize_dial_target(&remote_number)?;
    validate_message_content(&content)?;
    let account = state
        .settings
        .get_account(&account_id)
        .ok_or_else(account_not_found_error)?;

    let new_msg_id = state.sip.send_message(&remote_number, &content, &account)?;

    // Update old message status to delivered (it was resent), store new ID mapping
    let _ = state.db.update_message_status(&message_id, "sent");

    Ok(new_msg_id)
}

#[tauri::command]
pub(crate) async fn subscribe_presence(
    _state: State<'_, AppState>,
    _number: String,
    account_id: String,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    Err("SIP presence is not available in the Windows alpha".to_string())
}

#[tauri::command]
pub(crate) async fn create_conference(_state: State<'_, AppState>) -> Result<String, String> {
    Err(crate::capabilities::WINDOWS_ALPHA_CONFERENCE_ERROR.to_string())
}

#[tauri::command]
pub(crate) async fn add_to_conference(
    _state: State<'_, AppState>,
    _conf_id: String,
    _call_id: u32,
) -> Result<(), String> {
    Err(crate::capabilities::WINDOWS_ALPHA_CONFERENCE_ERROR.to_string())
}

#[tauri::command]
pub(crate) async fn remove_from_conference(
    _state: State<'_, AppState>,
    _conf_id: String,
    _call_id: u32,
) -> Result<(), String> {
    Err(crate::capabilities::WINDOWS_ALPHA_CONFERENCE_ERROR.to_string())
}
