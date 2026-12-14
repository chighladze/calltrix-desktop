//! Contact / call-history import and export commands.

use super::prelude::*;
use crate::models;
use std::io::{Read, Write};
use std::path::Path;

const CONTACT_HEADERS: [&str; 8] = [
    "Name", "Number", "Phone", "Mobile", "Email", "Company", "Notes", "Starred",
];
const CALL_HISTORY_HEADERS: [&str; 5] = ["Name", "Number", "Type", "Time", "Duration"];
const MAX_IMPORT_CSV_BYTES: usize = 5 * 1_024 * 1_024;
const MAX_IMPORT_CSV_RECORDS: usize = 10_001;
const MAX_CSV_FIELDS_PER_RECORD: usize = 32;
const MAX_CSV_FIELD_BYTES: usize = 16 * 1_024;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportContactsResult {
    pub imported: u32,
    pub errors: Vec<ImportRowError>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportRowError {
    pub row: u32,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CsvRecord {
    row: u32,
    fields: Vec<String>,
}

#[derive(Debug, Default)]
struct ContactImportPlan {
    contacts: Vec<(u32, models::ContactPayload)>,
    errors: Vec<ImportRowError>,
}

#[tauri::command]
pub(crate) async fn export_contacts(
    state: State<'_, AppState>,
    path: String,
) -> Result<u32, String> {
    let contacts = state.db.get_contacts().map_err(|e| e.to_string())?;
    let csv_content = contacts_to_csv(&contacts);
    write_utf8_csv_with_bom(&path, &csv_content)?;
    Ok(contacts.len() as u32)
}

#[tauri::command]
pub(crate) async fn import_contacts(
    state: State<'_, AppState>,
    path: String,
) -> Result<ImportContactsResult, String> {
    let content = read_bounded_utf8_csv(&path)?;
    let plan = csv_to_contacts(&content)?;
    let mut result = ImportContactsResult {
        imported: 0,
        errors: plan.errors,
    };

    for (row, payload) in plan.contacts {
        match state.db.add_contact(&payload) {
            Ok(_) => result.imported += 1,
            Err(_) => result.errors.push(ImportRowError {
                row,
                message: "Contact could not be saved".to_string(),
            }),
        }
    }

    Ok(result)
}

#[tauri::command]
pub(crate) async fn export_call_history(
    state: State<'_, AppState>,
    path: String,
) -> Result<u32, String> {
    let records = state.db.get_call_history(None).map_err(|e| e.to_string())?;
    let csv_content = call_history_to_csv(&records);
    write_utf8_csv_with_bom(&path, &csv_content)?;
    Ok(records.len() as u32)
}

fn write_utf8_csv_with_bom(path: &str, content: &str) -> Result<(), String> {
    let path = validate_export_csv_path(path)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|error| format!("Could not create CSV file: {}", error.kind()))?;
    file.write_all(b"\xEF\xBB\xBF")
        .and_then(|_| file.write_all(content.as_bytes()))
        .and_then(|_| file.flush())
        .map_err(|error| format!("Could not write CSV file: {}", error.kind()))
}

fn validate_csv_extension(path: &str) -> Result<&Path, String> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err("CSV path is required".to_string());
    }

    let path = Path::new(path);
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"))
    {
        return Err("CSV path must have a .csv extension".to_string());
    }
    if path.file_name().is_none() {
        return Err("CSV path must include a file name".to_string());
    }
    Ok(path)
}

fn validate_export_csv_path(path: &str) -> Result<&Path, String> {
    let path = validate_csv_extension(path)?;
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err("CSV export target must not be a symbolic link".to_string());
            }
            if !metadata.is_file() {
                return Err("CSV export target must be a regular file".to_string());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "Could not inspect CSV export target: {}",
                error.kind()
            ));
        }
    }

    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        let metadata = std::fs::metadata(parent)
            .map_err(|error| format!("Could not access CSV export directory: {}", error.kind()))?;
        if !metadata.is_dir() {
            return Err("CSV export parent must be a directory".to_string());
        }
    }
    Ok(path)
}

fn read_bounded_utf8_csv(path: &str) -> Result<String, String> {
    let path = validate_csv_extension(path)?;
    let link_metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("Could not inspect CSV file: {}", error.kind()))?;
    if link_metadata.file_type().is_symlink() {
        return Err("CSV import source must not be a symbolic link".to_string());
    }

    let file = std::fs::File::open(path)
        .map_err(|error| format!("Could not open CSV file: {}", error.kind()))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("Could not inspect CSV file: {}", error.kind()))?;
    if !metadata.is_file() {
        return Err("CSV import source must be a regular file".to_string());
    }
    if metadata.len() > MAX_IMPORT_CSV_BYTES as u64 {
        return Err(format!(
            "CSV file exceeds the {MAX_IMPORT_CSV_BYTES}-byte import limit"
        ));
    }

    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take((MAX_IMPORT_CSV_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Could not read CSV file: {}", error.kind()))?;
    if bytes.len() > MAX_IMPORT_CSV_BYTES {
        return Err(format!(
            "CSV file exceeds the {MAX_IMPORT_CSV_BYTES}-byte import limit"
        ));
    }

    String::from_utf8(bytes).map_err(|_| "CSV file must be valid UTF-8".to_string())
}

fn contacts_to_csv(contacts: &[models::Contact]) -> String {
    let mut rows = Vec::with_capacity(contacts.len());
    for c in contacts {
        rows.push(vec![
            c.name.clone(),
            c.number.clone(),
            c.phone.clone(),
            c.mobile.clone(),
            c.email.clone(),
            c.company.clone(),
            c.notes.clone(),
            c.starred.to_string(),
        ]);
    }
    csv_records_to_string(&CONTACT_HEADERS, rows)
}

fn csv_to_contacts(content: &str) -> Result<ContactImportPlan, String> {
    let records = parse_csv_records(content)?;
    let mut plan = ContactImportPlan::default();
    let Some(header_index) = records
        .iter()
        .position(|record| !csv_record_is_blank(record))
    else {
        return Ok(plan);
    };

    for record in records.into_iter().skip(header_index + 1) {
        if csv_record_is_blank(&record) {
            continue;
        }
        match contact_payload_from_record(&record) {
            Ok(payload) => plan.contacts.push((record.row, payload)),
            Err(message) => plan.errors.push(ImportRowError {
                row: record.row,
                message,
            }),
        }
    }

    Ok(plan)
}

fn contact_payload_from_record(record: &CsvRecord) -> Result<models::ContactPayload, String> {
    if record.fields.len() < 2 {
        return Err("Expected at least Name and Number columns".to_string());
    }

    let name = csv_field(record, 0).trim().to_string();
    let number = csv_field(record, 1).trim().to_string();
    if name.is_empty() {
        return Err("Name is required".to_string());
    }
    if number.is_empty() {
        return Err("Number is required".to_string());
    }

    let payload = models::ContactPayload {
        name,
        number,
        phone: csv_field(record, 2).trim().to_string(),
        mobile: csv_field(record, 3).trim().to_string(),
        email: csv_field(record, 4).trim().to_string(),
        company: csv_field(record, 5).trim().to_string(),
        notes: csv_field(record, 6).to_string(),
        starred: parse_bool_field(csv_field(record, 7))?,
    };
    super::contact::normalize_and_validate_contact_payload(payload)
}

fn csv_field(record: &CsvRecord, index: usize) -> &str {
    record.fields.get(index).map(String::as_str).unwrap_or("")
}

fn parse_bool_field(value: &str) -> Result<bool, String> {
    let normalized = value.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "" | "false" | "0" | "no" | "n" => Ok(false),
        "true" | "1" | "yes" | "y" => Ok(true),
        _ => Err(format!("Invalid Starred value: {value}")),
    }
}

fn call_history_to_csv(records: &[models::CallRecord]) -> String {
    let mut rows = Vec::with_capacity(records.len());
    for r in records {
        let call_type = match r.call_type {
            models::CallHistoryType::Outgoing => "outgoing",
            models::CallHistoryType::Incoming => "incoming",
            models::CallHistoryType::Missed => "missed",
            CallHistoryType::Declined => "declined",
        };
        rows.push(vec![
            r.remote_name.clone(),
            r.remote_number.clone(),
            call_type.to_string(),
            r.started_at.clone(),
            r.duration_secs.to_string(),
        ]);
    }
    csv_records_to_string(&CALL_HISTORY_HEADERS, rows)
}

fn csv_records_to_string(headers: &[&str], rows: Vec<Vec<String>>) -> String {
    let mut csv = String::new();
    let header_fields: Vec<String> = headers.iter().map(|field| (*field).to_string()).collect();
    append_csv_record(&mut csv, &header_fields);
    for row in rows {
        append_csv_record(&mut csv, &row);
    }
    csv
}

fn append_csv_record(csv: &mut String, fields: &[String]) {
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            csv.push(',');
        }
        csv.push_str(&encode_csv_field(field));
    }
    csv.push('\n');
}

fn encode_csv_field(value: &str) -> String {
    let safe_value = neutralize_spreadsheet_formula(value);
    let escaped = safe_value.replace('"', "\"\"");
    format!("\"{escaped}\"")
}

fn neutralize_spreadsheet_formula(value: &str) -> String {
    let trimmed = value.trim_start_matches([' ', '\t', '\r', '\n']);
    let starts_with_formula = trimmed
        .chars()
        .next()
        .is_some_and(|ch| matches!(ch, '=' | '+' | '-' | '@'));
    let starts_with_control = value
        .chars()
        .next()
        .is_some_and(|ch| matches!(ch, '\t' | '\r' | '\n'));

    if starts_with_formula || starts_with_control {
        format!("'{value}")
    } else {
        value.to_string()
    }
}

fn parse_csv_records(content: &str) -> Result<Vec<CsvRecord>, String> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut chars = content.chars().peekable();
    let mut in_quotes = false;
    let mut after_quote = false;
    let mut field_started = false;
    let mut record_started = false;
    let mut row = 1u32;

    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    push_csv_char(&mut field, '"', row)?;
                    field_started = true;
                    record_started = true;
                } else {
                    in_quotes = false;
                    after_quote = true;
                }
            }
            '"' if after_quote => {
                return Err(format!(
                    "Invalid quote after closing quote in CSV row {row}"
                ));
            }
            '"' => {
                if field_started || !field.is_empty() {
                    return Err(format!("Invalid quote in CSV row {row}"));
                }
                in_quotes = true;
                field_started = true;
                record_started = true;
            }
            ',' if !in_quotes => {
                finish_csv_field(&mut record, &mut field, row)?;
                field_started = false;
                record_started = true;
                after_quote = false;
            }
            '\r' if !in_quotes => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                finish_csv_record(
                    &mut records,
                    &mut record,
                    &mut field,
                    &mut record_started,
                    &mut field_started,
                    &mut after_quote,
                    &mut row,
                )?;
            }
            '\n' if !in_quotes => {
                finish_csv_record(
                    &mut records,
                    &mut record,
                    &mut field,
                    &mut record_started,
                    &mut field_started,
                    &mut after_quote,
                    &mut row,
                )?;
            }
            _ if after_quote => {
                return Err(format!(
                    "Invalid character after closing quote in CSV row {row}"
                ));
            }
            _ => {
                push_csv_char(&mut field, ch, row)?;
                field_started = true;
                record_started = true;
            }
        }
    }

    if in_quotes {
        return Err(format!("Unclosed quoted field in CSV row {row}"));
    }

    finish_csv_record(
        &mut records,
        &mut record,
        &mut field,
        &mut record_started,
        &mut field_started,
        &mut after_quote,
        &mut row,
    )?;

    Ok(records)
}

fn push_csv_char(field: &mut String, ch: char, row: u32) -> Result<(), String> {
    if field.len().saturating_add(ch.len_utf8()) > MAX_CSV_FIELD_BYTES {
        return Err(format!(
            "CSV field in row {row} exceeds the {MAX_CSV_FIELD_BYTES}-byte limit"
        ));
    }
    field.push(ch);
    Ok(())
}

fn finish_csv_field(record: &mut Vec<String>, field: &mut String, row: u32) -> Result<(), String> {
    if record.len() >= MAX_CSV_FIELDS_PER_RECORD {
        return Err(format!(
            "CSV row {row} exceeds the {MAX_CSV_FIELDS_PER_RECORD}-field limit"
        ));
    }
    record.push(std::mem::take(field));
    Ok(())
}

fn finish_csv_record(
    records: &mut Vec<CsvRecord>,
    record: &mut Vec<String>,
    field: &mut String,
    record_started: &mut bool,
    field_started: &mut bool,
    after_quote: &mut bool,
    row: &mut u32,
) -> Result<(), String> {
    if *record_started || *field_started || !field.is_empty() || !record.is_empty() {
        if records.len() >= MAX_IMPORT_CSV_RECORDS {
            return Err(format!(
                "CSV exceeds the {MAX_IMPORT_CSV_RECORDS}-record import limit"
            ));
        }
        finish_csv_field(record, field, *row)?;
        records.push(CsvRecord {
            row: *row,
            fields: std::mem::take(record),
        });
        *row += 1;
    }
    *record_started = false;
    *field_started = false;
    *after_quote = false;
    Ok(())
}

fn csv_record_is_blank(record: &CsvRecord) -> bool {
    record.fields.iter().all(|field| field.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(name: &str, number: &str, notes: &str) -> models::Contact {
        models::Contact {
            id: "contact-1".to_string(),
            name: name.to_string(),
            number: number.to_string(),
            phone: "555-0100".to_string(),
            mobile: String::new(),
            email: "user@example.com".to_string(),
            company: "ACME \"Support\"".to_string(),
            notes: notes.to_string(),
            starred: true,
            presence: models::PresenceStatus::Unknown,
            avatar_url: String::new(),
        }
    }

    #[test]
    fn contact_csv_round_trips_quoted_multiline_fields() {
        let original = contact("Jane, Doe", "1001", "line 1\nline 2, with \"quote\"");
        let csv = contacts_to_csv(std::slice::from_ref(&original));

        let plan = csv_to_contacts(&csv).expect("csv should parse");

        assert!(plan.errors.is_empty());
        assert_eq!(plan.contacts.len(), 1);
        let payload = &plan.contacts[0].1;
        assert_eq!(payload.name, original.name);
        assert_eq!(payload.number, original.number);
        assert_eq!(payload.phone, original.phone);
        assert_eq!(payload.company, original.company);
        assert_eq!(payload.notes, original.notes);
        assert!(payload.starred);
    }

    #[test]
    fn export_neutralizes_spreadsheet_formula_cells() {
        let original = contact("=cmd|' /C calc'!A0", "+15550100", "@note");
        let csv = contacts_to_csv(&[original]);
        let records = parse_csv_records(&csv).expect("csv should parse");
        let row = &records[1].fields;

        assert_eq!(row[0], "'=cmd|' /C calc'!A0");
        assert_eq!(row[1], "'+15550100");
        assert_eq!(row[6], "'@note");
    }

    #[test]
    fn import_reports_row_level_errors_and_keeps_valid_rows() {
        let csv = concat!(
            "Name,Number,Phone,Mobile,Email,Company,Notes,Starred\n",
            "Alice,1001,,,,,,true\n",
            "MissingNumber,,,,,,,false\n",
            "Bob,1002,,,,,,maybe\n",
            ",1003,,,,,,false\n"
        );

        let plan = csv_to_contacts(csv).expect("csv should parse");

        assert_eq!(plan.contacts.len(), 1);
        assert_eq!(plan.contacts[0].0, 2);
        assert_eq!(plan.errors.len(), 3);
        assert_eq!(plan.errors[0].row, 3);
        assert!(plan.errors[0].message.contains("Number is required"));
        assert_eq!(plan.errors[1].row, 4);
        assert!(plan.errors[1].message.contains("Invalid Starred"));
        assert_eq!(plan.errors[2].row, 5);
        assert!(plan.errors[2].message.contains("Name is required"));
    }

    #[test]
    fn parser_accepts_crlf_escaped_quotes_and_utf8_bom() {
        let csv = "\u{feff}Name,Number\r\n\"A \"\"quoted\"\" name\",1001\r\n";

        let records = parse_csv_records(csv).expect("csv should parse");

        assert_eq!(records.len(), 2);
        assert_eq!(records[1].fields[0], "A \"quoted\" name");
        assert_eq!(records[1].fields[1], "1001");
    }

    #[test]
    fn parser_rejects_unclosed_quotes() {
        let err = parse_csv_records("Name,Number\n\"Alice,1001\n")
            .expect_err("unclosed quote should fail");

        assert!(err.contains("Unclosed quoted field"));
    }

    #[test]
    fn csv_paths_require_a_csv_extension() {
        assert_eq!(
            validate_csv_extension("contacts.csv").unwrap(),
            Path::new("contacts.csv")
        );
        assert!(validate_csv_extension("CONTACTS.CSV").is_ok());
        assert!(validate_csv_extension("").is_err());
        assert!(validate_csv_extension("contacts.txt").is_err());
        assert!(validate_csv_extension("contacts.csv.exe").is_err());
    }

    #[test]
    fn parser_rejects_oversized_fields_before_building_an_import_plan() {
        let csv = format!(
            "Name,Number\n{},1001\n",
            "a".repeat(MAX_CSV_FIELD_BYTES + 1)
        );

        let error = parse_csv_records(&csv).expect_err("oversized field should fail");

        assert!(error.contains("field"));
        assert!(error.contains("byte limit"));
    }

    #[test]
    fn parser_rejects_too_many_columns() {
        let csv = vec!["value"; MAX_CSV_FIELDS_PER_RECORD + 1].join(",");

        let error = parse_csv_records(&csv).expect_err("wide row should fail");

        assert!(error.contains("field limit"));
    }

    #[test]
    fn parser_rejects_too_many_records() {
        let csv = "value\n".repeat(MAX_IMPORT_CSV_RECORDS + 1);

        let error = parse_csv_records(&csv).expect_err("too many rows should fail");

        assert!(error.contains("record import limit"));
    }

    #[test]
    fn import_reuses_contact_safety_validation() {
        let csv = concat!(
            "Name,Number,Phone,Mobile,Email,Company,Notes,Starred\n",
            "Alice,\"1001\r\nX-Evil: yes\",,,,,,false\n"
        );

        let plan = csv_to_contacts(csv).expect("CSV syntax should parse");

        assert!(plan.contacts.is_empty());
        assert_eq!(plan.errors.len(), 1);
        assert!(plan.errors[0].message.contains("unsupported characters"));
    }

    #[test]
    fn bounded_reader_rejects_file_larger_than_import_limit() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock should be after epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "calltrix-import-limit-{}-{unique}.csv",
            std::process::id()
        ));
        std::fs::write(&path, vec![b'a'; MAX_IMPORT_CSV_BYTES + 1])
            .expect("temporary CSV should be writable");

        let result = read_bounded_utf8_csv(path.to_str().expect("UTF-8 temp path"));
        let _ = std::fs::remove_file(&path);

        let error = result.expect_err("oversized file should fail before parsing");
        assert!(error.contains("import limit"));
    }
}
