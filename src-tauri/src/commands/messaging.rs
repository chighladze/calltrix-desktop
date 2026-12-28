//! Messaging, presence, and conference commands.

use super::prelude::*;
use crate::models;
use crate::sip::validation::{normalize_dial_target, validate_message_content};

async fn dispatch_message(
    state: &AppState,
    account: &Account,
    id: String,
    remote_number: &str,
    content: &str,
) -> Result<String, String> {
    let result = state
        .sip
        .send_message_with_id(remote_number, content, account, id.clone())
        .await;
    let status = if result.is_ok() { "sent" } else { "failed" };
    if state.db.update_message_status(&id, status).is_err() {
        // The message may have been accepted. Do not suggest a blind retry.
        tracing::warn!("[APP] Unable to persist outgoing message status");
    }
    result
}

#[tauri::command]
pub(crate) async fn send_message(
    state: State<'_, AppState>,
    mut payload: models::MessagePayload,
) -> Result<String, String> {
    validate_account_id(&payload.account_id)?;
    let _command = state.account_command_lock.lock().await;
    payload.remote_number = normalize_dial_target(&payload.remote_number)?;
    validate_message_content(&payload.content)?;
    let account = state
        .settings
        .get_account(&payload.account_id)
        .ok_or_else(account_not_found_error)?;
    // Persist before dispatch so a loopback response always finds its row.
    let outgoing = models::Message {
        id: uuid::Uuid::new_v4().to_string(),
        thread_id: crate::db::message_thread_id(&payload.account_id, &payload.remote_number),
        remote_number: payload.remote_number,
        remote_name: String::new(),
        direction: models::MessageDirection::Outgoing,
        content: payload.content,
        timestamp: crate::timestamps::now(),
        status: models::MessageStatus::Pending,
        account_id: payload.account_id,
    };
    state
        .db
        .store_outgoing_message(&outgoing)
        .map_err(|_| "Message could not be saved and was not sent".to_string())?;
    dispatch_message(
        &state,
        &account,
        outgoing.id,
        &outgoing.remote_number,
        &outgoing.content,
    )
    .await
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
    let _command = state.account_command_lock.lock().await;
    if uuid::Uuid::parse_str(&message_id).is_err()
        || normalize_dial_target(&remote_number)? != remote_number
    {
        return Err("Invalid message retry request".to_string());
    }
    validate_message_content(&content)?;
    let account = state
        .settings
        .get_account(&account_id)
        .ok_or_else(account_not_found_error)?;

    if !state
        .db
        .claim_message_retry(&message_id, &account_id, &remote_number, &content)
        .map_err(|_| "Unable to verify the saved message".to_string())?
    {
        return Err("This message can no longer be retried. Refresh the conversation.".to_string());
    }
    dispatch_message(&state, &account, message_id, &remote_number, &content).await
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
