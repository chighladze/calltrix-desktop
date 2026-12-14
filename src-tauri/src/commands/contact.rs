//! Contact CRUD and search commands.

use super::prelude::*;

const MAX_CONTACT_NAME_CHARS: usize = 128;
const MAX_CONTACT_NAME_BYTES: usize = 512;
const MAX_CONTACT_NUMBER_LEN: usize = 64;
const MAX_CONTACT_EMAIL_CHARS: usize = 254;
const MAX_CONTACT_EMAIL_BYTES: usize = 1_024;
const MAX_CONTACT_COMPANY_CHARS: usize = 128;
const MAX_CONTACT_COMPANY_BYTES: usize = 512;
const MAX_CONTACT_NOTES_CHARS: usize = 4_096;
const MAX_CONTACT_NOTES_BYTES: usize = 16 * 1_024;
const MAX_CONTACT_ID_LEN: usize = 64;
const MAX_SEARCH_QUERY_CHARS: usize = 128;
const MAX_SEARCH_QUERY_BYTES: usize = 512;
const MAX_SEARCH_RESULTS: usize = 100;

#[tauri::command]
pub(crate) async fn get_contacts(state: State<'_, AppState>) -> Result<Vec<Contact>, String> {
    state.db.get_contacts().map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn add_contact(
    state: State<'_, AppState>,
    payload: ContactPayload,
) -> Result<Contact, String> {
    let payload = normalize_and_validate_contact_payload(payload)?;
    state.db.add_contact(&payload).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn update_contact(
    state: State<'_, AppState>,
    id: String,
    payload: ContactPayload,
) -> Result<(), String> {
    validate_contact_id(&id)?;
    let payload = normalize_and_validate_contact_payload(payload)?;
    state
        .db
        .update_contact(&id, &payload)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn delete_contact(state: State<'_, AppState>, id: String) -> Result<(), String> {
    validate_contact_id(&id)?;
    state.db.delete_contact(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn search_contacts(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<Contact>, String> {
    let query = normalize_and_validate_search_query(&query)?;
    let mut contacts = state
        .db
        .search_contacts(&query)
        .map_err(|e| e.to_string())?;
    contacts.truncate(MAX_SEARCH_RESULTS);
    Ok(contacts)
}

pub(super) fn normalize_and_validate_contact_payload(
    mut payload: ContactPayload,
) -> Result<ContactPayload, String> {
    payload.name = payload.name.trim().to_string();
    payload.number = payload.number.trim().to_string();
    payload.phone = payload.phone.trim().to_string();
    payload.mobile = payload.mobile.trim().to_string();
    payload.email = payload.email.trim().to_string();
    payload.company = payload.company.trim().to_string();
    payload.notes = normalize_contact_notes(&payload.notes);

    validate_bounded_text(
        "Contact name",
        &payload.name,
        MAX_CONTACT_NAME_CHARS,
        MAX_CONTACT_NAME_BYTES,
    )?;
    if payload.name.is_empty() && payload.number.is_empty() {
        return Err("Contact name or number is required".to_string());
    }

    validate_phone_field("Contact number", &payload.number)?;
    validate_phone_field("Phone", &payload.phone)?;
    validate_phone_field("Mobile", &payload.mobile)?;
    validate_bounded_text(
        "Email",
        &payload.email,
        MAX_CONTACT_EMAIL_CHARS,
        MAX_CONTACT_EMAIL_BYTES,
    )?;
    validate_bounded_text(
        "Company",
        &payload.company,
        MAX_CONTACT_COMPANY_CHARS,
        MAX_CONTACT_COMPANY_BYTES,
    )?;
    validate_bounded_multiline_text(
        "Notes",
        &payload.notes,
        MAX_CONTACT_NOTES_CHARS,
        MAX_CONTACT_NOTES_BYTES,
    )?;

    Ok(payload)
}

fn normalize_contact_notes(notes: &str) -> String {
    notes
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim_matches(|ch: char| ch == '\n' || (ch.is_whitespace() && !ch.is_control()))
        .to_string()
}

fn validate_phone_field(label: &str, value: &str) -> Result<(), String> {
    if value.len() > MAX_CONTACT_NUMBER_LEN {
        return Err(format!("{label} is too long"));
    }
    if !value.chars().all(|ch| {
        ch.is_ascii_digit() || matches!(ch, '+' | '*' | '#' | '-' | '(' | ')' | '.' | ' ')
    }) {
        return Err(format!("{label} contains unsupported characters"));
    }
    Ok(())
}

fn validate_bounded_text(
    label: &str,
    value: &str,
    max_chars: usize,
    max_bytes: usize,
) -> Result<(), String> {
    if value.chars().count() > max_chars || value.len() > max_bytes {
        return Err(format!("{label} is too long"));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("{label} contains an unsupported control character"));
    }
    Ok(())
}

fn validate_bounded_multiline_text(
    label: &str,
    value: &str,
    max_chars: usize,
    max_bytes: usize,
) -> Result<(), String> {
    if value.chars().count() > max_chars || value.len() > max_bytes {
        return Err(format!("{label} is too long"));
    }
    if value.chars().any(|ch| ch.is_control() && ch != '\n') {
        return Err(format!("{label} contains an unsupported control character"));
    }
    Ok(())
}

fn validate_contact_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("Contact ID is required".to_string());
    }
    if id.len() > MAX_CONTACT_ID_LEN
        || !id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
    {
        return Err("Contact ID is invalid".to_string());
    }
    Ok(())
}

fn normalize_and_validate_search_query(query: &str) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("Search query is required".to_string());
    }
    validate_bounded_text(
        "Search query",
        query,
        MAX_SEARCH_QUERY_CHARS,
        MAX_SEARCH_QUERY_BYTES,
    )?;
    Ok(query.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_payload() -> ContactPayload {
        ContactPayload {
            name: " Alice ".to_string(),
            number: " +1 (202) 555-0104 ".to_string(),
            phone: "555.0100".to_string(),
            mobile: String::new(),
            email: " alice@example.com ".to_string(),
            company: " Example ".to_string(),
            notes: " Notes ".to_string(),
            starred: true,
        }
    }

    fn contact(index: usize) -> Contact {
        Contact {
            id: format!("contact-{index}"),
            name: format!("Contact {index}"),
            number: index.to_string(),
            phone: String::new(),
            mobile: String::new(),
            email: String::new(),
            company: String::new(),
            notes: String::new(),
            starred: false,
            presence: PresenceStatus::Unknown,
            avatar_url: String::new(),
        }
    }

    #[test]
    fn contact_payload_is_trimmed_and_accepts_safe_phone_presentation() {
        let normalized =
            normalize_and_validate_contact_payload(valid_payload()).expect("valid payload");

        assert_eq!(normalized.name, "Alice");
        assert_eq!(normalized.number, "+1 (202) 555-0104");
        assert_eq!(normalized.email, "alice@example.com");
        assert_eq!(normalized.company, "Example");
        assert_eq!(normalized.notes, "Notes");
    }

    #[test]
    fn contact_notes_normalize_line_endings_and_preserve_multiline_text() {
        let mut payload = valid_payload();
        payload.notes = "  line 1\r\nline 2\rline 3  ".to_string();

        let normalized =
            normalize_and_validate_contact_payload(payload).expect("multiline notes should pass");

        assert_eq!(normalized.notes, "line 1\nline 2\nline 3");
    }

    #[test]
    fn contact_notes_reject_non_linebreak_control_characters() {
        for invalid in [
            "line 1\tline 2",
            "\tline 1",
            "line 1\0line 2",
            "line 1\u{000b}line 2",
        ] {
            let mut payload = valid_payload();
            payload.notes = invalid.to_string();

            assert!(
                normalize_and_validate_contact_payload(payload).is_err(),
                "{invalid:?} must be rejected"
            );
        }
    }

    #[test]
    fn contact_payload_preserves_name_only_contacts() {
        let mut payload = valid_payload();
        payload.number.clear();
        payload.phone.clear();

        assert!(normalize_and_validate_contact_payload(payload).is_ok());
    }

    #[test]
    fn contact_payload_requires_name_or_primary_number() {
        let mut payload = valid_payload();
        payload.name = " ".to_string();
        payload.number = " ".to_string();

        let error = normalize_and_validate_contact_payload(payload)
            .expect_err("empty identity should fail");

        assert_eq!(error, "Contact name or number is required");
    }

    #[test]
    fn contact_payload_rejects_sip_header_breaking_numbers() {
        for invalid in [
            "1001\r\nX-Evil: yes",
            "sip:1001@example.com",
            "1001@example.com",
            "1001;transport=tcp",
        ] {
            let mut payload = valid_payload();
            payload.number = invalid.to_string();
            assert!(
                normalize_and_validate_contact_payload(payload).is_err(),
                "{invalid:?} must be rejected"
            );
        }
    }

    #[test]
    fn contact_payload_bounds_every_user_controlled_text_field() {
        let mut payload = valid_payload();
        payload.name = "a".repeat(MAX_CONTACT_NAME_CHARS + 1);
        assert!(normalize_and_validate_contact_payload(payload).is_err());

        let mut payload = valid_payload();
        payload.number = "1".repeat(MAX_CONTACT_NUMBER_LEN + 1);
        assert!(normalize_and_validate_contact_payload(payload).is_err());

        let mut payload = valid_payload();
        payload.email = "a".repeat(MAX_CONTACT_EMAIL_CHARS + 1);
        assert!(normalize_and_validate_contact_payload(payload).is_err());

        let mut payload = valid_payload();
        payload.company = "a".repeat(MAX_CONTACT_COMPANY_CHARS + 1);
        assert!(normalize_and_validate_contact_payload(payload).is_err());

        let mut payload = valid_payload();
        payload.notes = "a".repeat(MAX_CONTACT_NOTES_CHARS + 1);
        assert!(normalize_and_validate_contact_payload(payload).is_err());
    }

    #[test]
    fn contact_ids_are_required_and_bounded() {
        assert!(validate_contact_id("550e8400-e29b-41d4-a716-446655440000").is_ok());
        assert!(validate_contact_id("").is_err());
        assert!(validate_contact_id("contact/../../settings").is_err());
        assert!(validate_contact_id(&"a".repeat(MAX_CONTACT_ID_LEN + 1)).is_err());
    }

    #[test]
    fn search_query_is_trimmed_required_and_bounded() {
        assert_eq!(
            normalize_and_validate_search_query("  Alice  ").unwrap(),
            "Alice"
        );
        assert!(normalize_and_validate_search_query(" \t ").is_err());
        assert!(normalize_and_validate_search_query("Alice\r\nBob").is_err());
        assert!(
            normalize_and_validate_search_query(&"a".repeat(MAX_SEARCH_QUERY_CHARS + 1)).is_err()
        );
    }

    #[test]
    fn search_results_have_a_stable_serialization_limit() {
        let mut contacts: Vec<_> = (0..MAX_SEARCH_RESULTS + 5).map(contact).collect();

        contacts.truncate(MAX_SEARCH_RESULTS);

        assert_eq!(contacts.len(), MAX_SEARCH_RESULTS);
        assert_eq!(
            contacts.last().map(|contact| contact.id.as_str()),
            Some("contact-99")
        );
    }
}
