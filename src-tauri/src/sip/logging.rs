pub(super) fn mask_phone(number: &str) -> String {
    let trimmed = number.trim();
    if trimmed.is_empty() {
        return "<empty>".to_string();
    }

    let suffix: String = trimmed
        .chars()
        .rev()
        .filter(|ch| ch.is_ascii_digit())
        .take(4)
        .collect::<Vec<char>>()
        .into_iter()
        .rev()
        .collect();

    if suffix.is_empty() {
        "***".to_string()
    } else {
        format!("***{suffix}")
    }
}
