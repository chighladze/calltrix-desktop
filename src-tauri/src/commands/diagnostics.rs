//! Logging / diagnostics commands.

use super::prelude::*;
use crate::{
    find_latest_log_file, parse_env_bool, parse_env_u64, read_log_tail_lines, ENV_LOG_ERROR_FILE,
    ENV_LOG_LEVEL, ENV_LOG_RETENTION_DAYS, ENV_LOG_TO_FILE, ENV_LOG_TO_STDERR,
};

#[tauri::command]
pub(crate) async fn get_log_directory(app: AppHandle) -> Result<String, String> {
    let app_data = crate::profile::data_directory(&app)?;
    let log_dir = app_data.join("logs");
    std::fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;
    Ok(log_dir.to_string_lossy().to_string())
}

#[tauri::command]
pub(crate) async fn open_log_directory(app: AppHandle) -> Result<(), String> {
    let app_data = crate::profile::data_directory(&app)?;
    let log_dir = app_data.join("logs");
    std::fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&log_dir)
            .spawn()
            .map_err(|e| format!("Failed to open log directory in Explorer: {e}"))?;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&log_dir)
            .spawn()
            .map_err(|e| format!("Failed to open log directory in Finder: {e}"))?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&log_dir)
            .spawn()
            .map_err(|e| format!("Failed to open log directory in file manager: {e}"))?;
    }

    Ok(())
}

fn diagnostic_log_level(value: Option<String>) -> Option<String> {
    let level = value?.trim().to_ascii_lowercase();
    match level.as_str() {
        "off" | "error" | "warn" | "info" | "debug" | "trace" => Some(level),
        _ => Some("custom".to_owned()),
    }
}

fn sanitize_diagnostics_lines(lines: Vec<String>) -> Vec<String> {
    lines
        .into_iter()
        .map(|line| sanitize_diagnostics_text(&line))
        .collect()
}

fn sanitize_diagnostics_value(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::String(value) => {
            serde_json::Value::String(sanitize_diagnostics_text(&value))
        }
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.into_iter().map(sanitize_diagnostics_value).collect())
        }
        serde_json::Value::Object(values) => serde_json::Value::Object(
            values
                .into_iter()
                .map(|(key, value)| (key, sanitize_diagnostics_value(value)))
                .collect(),
        ),
        other => other,
    }
}

fn sanitize_diagnostics_text(input: &str) -> String {
    if is_sdp_line(input) {
        return "[redacted sdp line]".to_string();
    }

    let lower = input.to_ascii_lowercase();
    if lower.contains("authorization:") || lower.contains("proxy-authorization:") {
        return "[redacted authorization header]".to_string();
    }
    if lower.contains("www-authenticate:") || lower.contains("proxy-authenticate:") {
        return "[redacted auth challenge header]".to_string();
    }
    if lower.contains("dtmf") || lower.trim_start().starts_with("signal=") {
        return "[redacted dtmf event]".to_string();
    }

    let mut value = input.to_string();
    for marker in [
        "token=",
        "token:",
        "access_token=",
        "accessToken:",
        "auth_token=",
        "authToken:",
        "ws_token=",
        "wsToken:",
        "password=",
        "password:",
        "\"password\":",
        "\"token\":",
        "\"accessToken\":",
        "\"authToken\":",
        "\"wsToken\":",
        "\"secret\":",
        "secret=",
        "secret:",
        "api_key=",
        "apiKey:",
    ] {
        value = redact_after_marker(&value, marker);
    }
    value = redact_sip_uris(&value);
    value = redact_network_endpoints(&value);
    value = redact_local_paths(&value);
    redact_long_digit_runs(&value)
}

fn is_sdp_line(input: &str) -> bool {
    let trimmed = input.trim_start();
    if trimmed.len() < 2 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.get(..2),
        Some("v=" | "o=" | "s=" | "c=" | "t=" | "m=" | "a=" | "b=" | "k=" | "i=")
    )
}

fn redact_after_marker(input: &str, marker: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let lower = input.to_ascii_lowercase();
    let marker_lower = marker.to_ascii_lowercase();
    let mut search_start = 0usize;

    while let Some(relative) = lower[search_start..].find(&marker_lower) {
        let marker_start = search_start + relative;
        let value_start = marker_start + marker.len();
        output.push_str(&input[search_start..value_start]);
        output.push_str("<redacted>");

        let mut scan_start = value_start;
        for ch in input[value_start..].chars() {
            if ch.is_ascii_whitespace() || matches!(ch, '"' | '\'') {
                scan_start += ch.len_utf8();
            } else {
                break;
            }
        }

        let mut value_end = scan_start;
        for (offset, ch) in input[scan_start..].char_indices() {
            if matches!(
                ch,
                '&' | ',' | ';' | ' ' | '\t' | '\r' | '\n' | '"' | '\'' | '}' | ']'
            ) {
                break;
            }
            value_end = scan_start + offset + ch.len_utf8();
        }

        search_start = value_end;
    }

    output.push_str(&input[search_start..]);
    output
}

fn redact_sip_uris(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let lower = input.to_ascii_lowercase();
    let mut search_start = 0usize;

    while let Some((relative, scheme_len)) = find_next_sip_scheme(&lower[search_start..]) {
        let uri_start = search_start + relative;
        output.push_str(&input[search_start..uri_start]);
        output.push_str("sip:<redacted>");

        let mut uri_end = uri_start + scheme_len;
        for (offset, ch) in input[uri_start + scheme_len..].char_indices() {
            if matches!(
                ch,
                ' ' | '\t' | '\r' | '\n' | '>' | '<' | '"' | '\'' | ',' | ')' | '('
            ) {
                break;
            }
            uri_end = uri_start + scheme_len + offset + ch.len_utf8();
        }
        search_start = uri_end;
    }

    output.push_str(&input[search_start..]);
    output
}

fn find_next_sip_scheme(input: &str) -> Option<(usize, usize)> {
    let sip = input.find("sip:");
    let sips = input.find("sips:");
    match (sip, sips) {
        (Some(a), Some(b)) if a <= b => Some((a, 4)),
        (Some(_), Some(b)) => Some((b, 5)),
        (Some(a), None) => Some((a, 4)),
        (None, Some(b)) => Some((b, 5)),
        (None, None) => None,
    }
}

fn redact_network_endpoints(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut token = String::new();

    for ch in input.chars() {
        if ch.is_ascii_hexdigit() || matches!(ch, '.' | ':' | '[' | ']' | '%') {
            token.push(ch);
        } else {
            flush_network_token(&mut output, &mut token);
            output.push(ch);
        }
    }
    flush_network_token(&mut output, &mut token);
    output
}

fn flush_network_token(output: &mut String, token: &mut String) {
    let bracketless = token
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'));
    let is_network_endpoint = token.parse::<std::net::IpAddr>().is_ok()
        || token.parse::<std::net::SocketAddr>().is_ok()
        || bracketless.is_some_and(|value| value.parse::<std::net::IpAddr>().is_ok());
    if is_network_endpoint {
        output.push_str("<network>");
    } else {
        output.push_str(token);
    }
    token.clear();
}

fn redact_local_paths(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut index = 0usize;

    while index < input.len() {
        let rest = &input[index..];
        if starts_with_windows_path(rest) || starts_with_unix_home_path(rest) {
            output.push_str("<path>");
            index += path_token_len(rest);
        } else if let Some(ch) = rest.chars().next() {
            output.push(ch);
            index += ch.len_utf8();
        } else {
            break;
        }
    }

    output
}

fn starts_with_windows_path(input: &str) -> bool {
    let bytes = input.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn starts_with_unix_home_path(input: &str) -> bool {
    ["/home/", "/Users/", "/tmp/", "/var/", "/opt/", "/private/"]
        .iter()
        .any(|prefix| input.starts_with(prefix))
}

fn path_token_len(input: &str) -> usize {
    let mut end = 0usize;
    for (offset, ch) in input.char_indices() {
        if matches!(ch, ' ' | '\t' | '\r' | '\n' | '"' | '\'' | ',' | ';') {
            break;
        }
        end = offset + ch.len_utf8();
    }
    end.max(1)
}

fn redact_long_digit_runs(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut digits = String::new();

    for ch in input.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
            continue;
        }
        flush_digit_run(&mut output, &mut digits);
        output.push(ch);
    }
    flush_digit_run(&mut output, &mut digits);

    output
}

fn flush_digit_run(output: &mut String, digits: &mut String) {
    if digits.len() >= 6 {
        output.push_str("<phone>");
    } else {
        output.push_str(digits);
    }
    digits.clear();
}

fn file_name_string(path: &std::path::Path) -> Option<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_string())
}

fn validate_report_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("Invalid call history ID".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn get_completed_call_report(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<CompletedCallReport>, String> {
    super::window::ensure_main_window(window.label())?;
    validate_report_id(&id)?;
    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || db.completed_call_report(&id))
        .await
        .map_err(|_| "Call report worker unavailable")?
        .map_err(|_| "Could not read the completed call report".into())
}

fn write_completed_call_report(
    directory: &std::path::Path,
    report: &CompletedCallReport,
) -> Result<std::path::PathBuf, String> {
    let path = directory.join(format!("calltrix-call-{}.json", report.report_id));
    let body =
        serde_json::to_vec_pretty(report).map_err(|_| "Could not serialize the call report")?;
    crate::settings::atomic_write_private(&path, &body)
        .map_err(|_| "Could not write the call report")?;
    Ok(path)
}

#[tauri::command]
pub(crate) async fn export_completed_call_report(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    super::window::ensure_main_window(window.label())?;
    validate_report_id(&id)?;
    let directory = crate::profile::data_directory(&app)?
        .join("logs")
        .join("diagnostics");
    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let report = db
            .completed_call_report(&id)
            .map_err(|_| "Could not read the completed call report")?
            .ok_or("A report is unavailable for this call")?;
        write_completed_call_report(&directory, &report)
            .map(|path| path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|_| "Call report worker unavailable")?
}

#[tauri::command]
pub(crate) async fn export_diagnostics_bundle(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let app_data = crate::profile::data_directory(&app)?;
    let log_dir = app_data.join("logs");
    std::fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;

    let runtime_log_path = find_latest_log_file(&log_dir, "calltrix.log");
    let error_log_path = find_latest_log_file(&log_dir, "calltrix-error.log");

    let runtime_log_tail = runtime_log_path
        .as_ref()
        .map(|path| read_log_tail_lines(path, 300))
        .unwrap_or_default();
    let error_log_tail = error_log_path
        .as_ref()
        .map(|path| read_log_tail_lines(path, 300))
        .unwrap_or_default();
    let runtime_log_tail = sanitize_diagnostics_lines(runtime_log_tail);
    let error_log_tail = sanitize_diagnostics_lines(error_log_tail);

    let settings = state.settings.get_settings();
    let diagnostics_dir = log_dir.join("diagnostics");
    std::fs::create_dir_all(&diagnostics_dir).map_err(|e| e.to_string())?;

    let now = jiff::Timestamp::now();
    let filename = format!(
        "calltrix-diagnostics-{}.json",
        now.strftime("%Y%m%d-%H%M%S")
    );
    let bundle_path = diagnostics_dir.join(filename);

    let selected_account_short: String = settings.selected_account_id.chars().take(8).collect();

    let payload = serde_json::json!({
        "generatedAt": crate::timestamps::rfc3339(now),
        "appVersion": env!("CARGO_PKG_VERSION"),
        "os": {
            "name": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        },
        "paths": {
            "appDataDir": "<redacted>",
            "logDir": "logs",
            "runtimeLogFile": runtime_log_path.as_ref().and_then(|path| file_name_string(path)),
            "errorLogFile": error_log_path.as_ref().and_then(|path| file_name_string(path)),
        },
        "logging": {
            "env": {
                "CALLTRIX_LOG_TO_FILE": parse_env_bool(ENV_LOG_TO_FILE),
                "CALLTRIX_LOG_ERROR_FILE": parse_env_bool(ENV_LOG_ERROR_FILE),
                "CALLTRIX_LOG_TO_STDERR": parse_env_bool(ENV_LOG_TO_STDERR),
                "CALLTRIX_LOG_LEVEL": diagnostic_log_level(std::env::var(ENV_LOG_LEVEL).ok()),
                "CALLTRIX_LOG_RETENTION_DAYS": parse_env_u64(ENV_LOG_RETENTION_DAYS),
                "RUST_LOG": diagnostic_log_level(std::env::var("RUST_LOG").ok()),
            },
            "settings": {
                "enableLogFile": settings.enable_log_file,
            },
        },
        "runtime": {
            "selectedAccountIdShort": selected_account_short,
        },
        "runtimeLogTail": runtime_log_tail,
        "errorLogTail": error_log_tail,
    });
    let mut payload = sanitize_diagnostics_value(payload);
    payload["localRuntime"] = state.runtime_diagnostics.snapshot();
    payload["localAudio"] = serde_json::json!(state.sip.get_call_quality_diagnostics().into_iter().map(|quality| serde_json::json!({
        "issues": quality.rtp_quality_issues, "inputAvailable":quality.rtp_input_device_available,
        "outputAvailable":quality.rtp_output_device_available,"inputErrors":quality.rtp_input_device_errors,
        "outputErrors":quality.rtp_output_device_errors,"outputRecoveries":quality.rtp_output_recoveries
    })).collect::<Vec<_>>());

    let body = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
    std::fs::write(&bundle_path, body).map_err(|e| e.to_string())?;

    Ok(bundle_path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_call_export_writes_only_evidence_and_replaces_its_own_file() {
        let directory =
            std::env::temp_dir().join(format!("calltrix-call-export-{}", uuid::Uuid::new_v4()));
        let reference: CompletedCallReport = serde_json::from_str(include_str!(
            "../../../tests/contract/completed_call_report.json"
        ))
        .unwrap();
        let mut call: CallRecord =
            serde_json::from_str(include_str!("../../../tests/contract/call_record.json")).unwrap();
        call.id = reference.report_id.to_string();
        call.started_at = reference.started_at.clone();
        call.remote_name = "synthetic-private-name".into();
        call.remote_number = "5550100199".into();
        call.account_id = "synthetic-private-account".into();
        let report = CompletedCallReport::from_terminal_call(
            &call,
            reference.evidence,
            reference.launch_id,
            None,
        )
        .unwrap();
        let path = write_completed_call_report(&directory, &report).unwrap();
        assert_eq!(
            path,
            write_completed_call_report(&directory, &report).unwrap()
        );
        let body = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            serde_json::from_str::<CompletedCallReport>(&body).unwrap(),
            report
        );
        for private in [call.remote_name, call.remote_number, call.account_id] {
            assert!(!body.contains(&private));
        }
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
        assert!(validate_report_id(&call.id).is_ok());
        assert!(validate_report_id("legacy-record-7").is_ok());
        for invalid in ["", "../../outside.json", "a/b", &"x".repeat(129)] {
            assert!(validate_report_id(invalid).is_err());
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn diagnostics_do_not_include_arbitrary_log_filter_values() {
        assert_eq!(diagnostic_log_level(None), None);
        assert_eq!(
            diagnostic_log_level(Some(" DEBUG ".into())).as_deref(),
            Some("debug")
        );
        assert_eq!(
            diagnostic_log_level(Some("private_module=info".into())).as_deref(),
            Some("custom")
        );
    }

    #[test]
    fn diagnostics_sanitizer_removes_seeded_sensitive_values() {
        let lines = vec![
            "Authorization: Bearer seeded-token-123".to_string(),
            "WWW-Authenticate: Digest realm=\"pbx\" nonce=\"abc123\"".to_string(),
            "service token=service-secret password=plain-secret".to_string(),
            "{\"token\": \"json-token\", \"password\": \"json-password\"}".to_string(),
            "INVITE sip:+12025550104@sip.example.com SIP/2.0".to_string(),
            "incoming caller 2025550109".to_string(),
            "recording C:\\Users\\Example\\calls\\+12025550104.wav".to_string(),
            "stored /home/example/calls/2025550109.wav".to_string(),
            "v=0".to_string(),
            "o=- 123456789 987654321 IN IP4 10.0.0.5".to_string(),
            "c=IN IP4 192.168.1.10".to_string(),
            "[SIP] Sent DTMF 'A' for call 42".to_string(),
            "Signal=#".to_string(),
            "remote=198.51.100.20:5060 local 10.0.0.5".to_string(),
            "peer=[2001:db8::10]:5070 route 2001:db8::20".to_string(),
        ];

        let sanitized = sanitize_diagnostics_lines(lines).join("\n");
        for forbidden in [
            "seeded-token-123",
            "abc123",
            "service-secret",
            "plain-secret",
            "json-token",
            "json-password",
            "+12025550104",
            "2025550109",
            "sip:+1202",
            "C:\\Users\\Example",
            "/home/example",
            "10.0.0.5",
            "192.168.1.10",
            "DTMF 'A'",
            "Signal=#",
            "198.51.100.20",
            "10.0.0.5",
            "2001:db8::10",
            "2001:db8::20",
        ] {
            assert!(
                !sanitized.contains(forbidden),
                "diagnostics sanitizer leaked {forbidden}: {sanitized}"
            );
        }

        assert!(sanitized.contains("<redacted>") || sanitized.contains("[redacted"));
        assert!(sanitized.contains("<path>"));
        assert!(sanitized.contains("<phone>"));
    }
}
