use super::prelude::*;

fn validate_query(label: &str, query: &MyDayQuery) -> Result<(), String> {
    super::window::ensure_main_window(label)?;
    if let Some(id) = &query.account_id {
        validate_account_id(id)?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn get_my_day(
    window: WebviewWindow,
    state: State<'_, AppState>,
    query: MyDayQuery,
) -> Result<MyDaySummary, String> {
    validate_query(window.label(), &query)?;
    // Rapid filter changes must not occupy a pool of blocking SQLite workers.
    let _read = state.my_day.query_gate.lock().await;
    let (tracker, db, sip) = (state.my_day.clone(), state.db.clone(), state.sip.clone());
    tauri::async_runtime::spawn_blocking(move || tracker.summary(&db, &sip, query))
        .await
        .map_err(|_| "My Day worker unavailable")?
        .map_err(|_| "Unable to read local activity".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn my_day_accepts_only_main_window_and_bounded_queries() {
        let mut query = MyDayQuery {
            range: MyDayRange::Today,
            account_id: None,
        };
        assert!(validate_query("main", &query).is_ok());
        assert!(validate_query("notes", &query).is_err());
        assert!(validate_query("incoming-call-1", &query).is_err());
        query.account_id = Some("bad/id".into());
        assert!(validate_query("main", &query).is_err());
        for json in [r#"{"range":"all"}"#, r#"{"range":"today","startMs":0}"#] {
            assert!(serde_json::from_str::<MyDayQuery>(json).is_err());
        }
    }
}
