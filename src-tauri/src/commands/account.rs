//! SIP account management commands.

use super::prelude::*;

#[tauri::command]
pub(crate) async fn get_accounts(state: State<'_, AppState>) -> Result<Vec<Account>, String> {
    Ok(state.settings.get_accounts())
}

#[tauri::command]
pub(crate) async fn add_account(
    state: State<'_, AppState>,
    payload: AccountPayload,
) -> Result<Account, String> {
    state
        .settings
        .add_account(payload)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn update_account(
    state: State<'_, AppState>,
    id: String,
    mut payload: AccountPayload,
) -> Result<(), String> {
    validate_account_id(&id)?;
    crate::sip::validation::normalize_account_payload(&mut payload)?;
    let _command = state.account_command_lock.lock().await;
    let current = state
        .settings
        .get_account(&id)
        .ok_or_else(account_not_found_error)?;
    if crate::sip::validation::changes_message_identity(&current, &payload)
        && state
            .db
            .has_messages_for_account(&id)
            .map_err(|_| "Unable to verify account history".to_string())?
    {
        return Err(
            "This account has messages. Add a new account to change the server, port, SIP transport or identity."
                .to_string(),
        );
    }
    state
        .settings
        .update_account(&id, payload)
        .map_err(|e| e.to_string())?;
    // Registration contexts keep a snapshot of network/authentication data.
    // Disconnect after every successful edit so calls cannot use new account
    // settings while the registrar binding still represents the old values.
    state.sip.unregister_account(&id);
    Ok(())
}

#[tauri::command]
pub(crate) async fn delete_account(state: State<'_, AppState>, id: String) -> Result<(), String> {
    validate_account_id(&id)?;
    let _command = state.account_command_lock.lock().await;
    state
        .settings
        .delete_account(&id)
        .map_err(|e| e.to_string())
        .map(|_| {
            tracing::info!(
                "[APP] Unregister requested due to account deletion: {}",
                redact_account_id(&id)
            );
            state.sip.unregister_account(&id);
        })
}

#[tauri::command]
pub(crate) async fn register_account(state: State<'_, AppState>, id: String) -> Result<(), String> {
    validate_account_id(&id)?;
    // Acquire before loading the account. A queued register must use the latest
    // settings after an edit or fail if the account was deleted in the meantime.
    let _command = state.account_command_lock.lock().await;
    let account = state
        .settings
        .account_for_registration(&id)
        .map_err(|error| error.to_string())?
        .ok_or_else(account_not_found_error)?;
    start_account_runtime(&state.sip, &account, &state.notes_window_shutdown_started).await
}

#[tauri::command]
pub(crate) async fn unregister_account(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    validate_account_id(&id)?;
    let _command = state.account_command_lock.lock().await;
    tracing::info!(
        "[APP] Manual unregister requested for account: {}",
        redact_account_id(&id)
    );
    state.sip.unregister_account_confirmed(&id).await
}

#[tauri::command]
pub(crate) async fn get_registration_status(
    state: State<'_, AppState>,
    id: String,
) -> Result<RegistrationStatus, String> {
    validate_account_id(&id)?;
    Ok(state.sip.get_registration_status(&id))
}
