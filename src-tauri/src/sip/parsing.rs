pub(super) fn header_section(msg: &str) -> &str {
    if let Some(position) = msg.find("\r\n\r\n") {
        &msg[..position]
    } else if let Some(position) = msg.find("\n\n") {
        &msg[..position]
    } else {
        msg
    }
}

pub(super) fn collect_via_headers(msg: &str) -> String {
    header_section(msg)
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            trimmed
                .get(..4)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Via:"))
                || trimmed
                    .get(..2)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("v:"))
        })
        .map(|line| format!("{}\r\n", line.trim()))
        .collect()
}

/// Extract a SIP header value. Supports compact forms.
pub(super) fn extract_header<'a>(msg: &'a str, name: &str) -> Option<&'a str> {
    let lower = name.to_lowercase();
    let compact = match lower.as_str() {
        "from" => Some("f"),
        "to" => Some("t"),
        "via" => Some("v"),
        "call-id" => Some("i"),
        "contact" => Some("m"),
        "content-type" => Some("c"),
        "content-length" => Some("l"),
        "subject" => Some("s"),
        _ => None,
    };

    for line in header_section(msg).lines() {
        let trimmed = line.trim();
        let check = |prefix: &str| -> bool {
            let tl = trimmed.to_lowercase();
            tl.starts_with(prefix) && trimmed.as_bytes().get(prefix.len()) == Some(&b':')
        };

        if check(&lower) {
            let after = &trimmed[lower.len() + 1..].trim();
            return Some(after);
        }
        if let Some(c) = compact {
            if check(c) {
                let after = &trimmed[c.len() + 1..].trim();
                return Some(after);
            }
        }
    }
    None
}

/// Extract exactly one singleton SIP header. Missing or duplicate long/compact
/// forms are rejected by returning `None`.
pub(super) fn extract_single_header<'a>(msg: &'a str, name: &str) -> Option<&'a str> {
    let lower = name.to_lowercase();
    let compact = match lower.as_str() {
        "from" => Some("f"),
        "to" => Some("t"),
        "via" => Some("v"),
        "call-id" => Some("i"),
        "contact" => Some("m"),
        "content-type" => Some("c"),
        "content-length" => Some("l"),
        "subject" => Some("s"),
        _ => None,
    };
    let mut found = None;

    for line in header_section(msg).lines() {
        let trimmed = line.trim();
        let check = |prefix: &str| -> bool {
            let value = trimmed.get(..prefix.len());
            value.is_some_and(|value| value.eq_ignore_ascii_case(prefix))
                && trimmed.as_bytes().get(prefix.len()) == Some(&b':')
        };
        let prefix_len = if check(&lower) {
            Some(lower.len())
        } else {
            compact.filter(|compact| check(compact)).map(str::len)
        };
        let Some(prefix_len) = prefix_len else {
            continue;
        };
        if found.is_some() {
            return None;
        }
        found = Some(trimmed[prefix_len + 1..].trim());
    }

    found
}

pub(super) fn extract_tag_from_to(header_val: &str) -> String {
    validated_tag(header_val).ok().flatten().unwrap_or_default()
}

/// Only Ok(None) is an untagged address, as required for an initial INVITE.
pub(super) fn validated_tag(header: &str) -> Result<Option<String>, ()> {
    validated_token_parameter(header, "tag")
}

/// Parse a singleton token outside display names, quoted parameters and
/// bracketed URIs. A comma separates Via entries but is invalid in From/To.
fn validated_token_parameter(header: &str, name: &str) -> Result<Option<String>, ()> {
    let mut quoted = false;
    let mut escaped = false;
    let mut in_uri = false;
    let mut after_uri = false;
    let mut param_start = None;
    let mut found = None;
    for (index, byte) in header.bytes().enumerate().chain([(header.len(), b';')]) {
        if escaped {
            escaped = false;
        } else if quoted {
            match byte {
                b'\\' => escaped = true,
                b'"' => quoted = false,
                _ => {}
            }
        } else if in_uri {
            match byte {
                b'>' => {
                    in_uri = false;
                    after_uri = true;
                }
                b'<' | b'"' => return Err(()),
                _ => {}
            }
        } else if matches!(byte, b';' | b',') {
            if let Some(start) = param_start {
                let item = header[start..index].trim();
                let (key, value) = item.split_once('=').unwrap_or((item, ""));
                let key = key.trim();
                if key.is_empty() || !key.bytes().all(is_sip_token_byte) {
                    return Err(());
                }
                if key.eq_ignore_ascii_case(name) {
                    let token = value.trim();
                    if found.is_some() || token.is_empty() || !token.bytes().all(is_sip_token_byte)
                    {
                        return Err(());
                    }
                    found = Some(token.to_owned());
                }
            } else if header[..index].trim().is_empty() {
                return Err(());
            }
            if byte == b',' {
                if name != "branch" {
                    return Err(());
                }
                break;
            }
            param_start = Some(index + 1);
        } else if after_uri && param_start.is_none() && !byte.is_ascii_whitespace() {
            return Err(());
        } else {
            match byte {
                b'"' => quoted = true,
                b'<' if param_start.is_none() && name == "tag" => in_uri = true,
                b'<' | b'>' => return Err(()),
                _ => {}
            }
        }
    }
    if quoted || in_uri {
        return Err(());
    }
    Ok(found)
}

pub(super) fn is_sip_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-.!%*_+\x60'~".contains(&b)
}

pub(super) fn extract_uri_from_header(header_val: &str) -> Option<String> {
    let s = header_val.trim();
    if let Some(start) = s.find('<') {
        if let Some(end) = s[start..].find('>') {
            return Some(s[start + 1..start + end].to_string());
        }
    }
    let end = s.find(';').unwrap_or(s.len());
    Some(s[..end].trim().to_string())
}

pub(super) fn extract_uri_from_contact(header_val: &str) -> Option<String> {
    extract_uri_from_header(header_val)
}

pub(super) fn extract_user_from_uri_str(uri: &str) -> String {
    let s = uri
        .strip_prefix("sip:")
        .or_else(|| uri.strip_prefix("sips:"))
        .unwrap_or(uri);
    let end = s.find('@').unwrap_or(s.len());
    s[..end].to_string()
}

pub(super) fn extract_domain_from_uri(uri: &str) -> String {
    let s = uri
        .strip_prefix("sip:")
        .or_else(|| uri.strip_prefix("sips:"))
        .unwrap_or(uri);
    if let Some(at) = s.find('@') {
        let rest = &s[at + 1..];
        let end = rest
            .find(|c: char| c == ':' || c == ';' || c == '>' || c == ' ')
            .unwrap_or(rest.len());
        rest[..end].to_string()
    } else {
        let end = s
            .find(|c: char| c == ':' || c == ';' || c == '>' || c == ' ')
            .unwrap_or(s.len());
        s[..end].to_string()
    }
}

pub(super) fn extract_display_name(header_val: &str) -> String {
    let s = header_val.trim();
    if let Some(lt) = s.find('<') {
        let before = s[..lt].trim();
        let unquoted = before.trim_matches('"');
        if !unquoted.is_empty() {
            return unquoted.to_string();
        }
    }
    String::new()
}

#[allow(dead_code)]
pub(super) fn extract_sdp_body(msg: &str) -> &str {
    if let Some(pos) = msg.find("\r\n\r\n") {
        &msg[pos + 4..]
    } else if let Some(pos) = msg.find("\n\n") {
        &msg[pos + 2..]
    } else {
        ""
    }
}

pub(super) fn extract_sdp_connection(sdp: &str) -> String {
    // Prefer media-level c= (after m=), else session-level c=
    let mut session_ip = String::new();
    let mut in_media = false;
    for line in sdp.lines() {
        let t = line.trim();
        if t.starts_with("m=") {
            in_media = true;
        }
        if t.starts_with("c=IN IP4 ") {
            let ip = t[9..].split_whitespace().next().unwrap_or("").to_string();
            if in_media {
                return ip;
            }
            if session_ip.is_empty() {
                session_ip = ip;
            }
        }
    }
    session_ip
}

pub(super) fn extract_auth_param(header: &str, param_name: &str) -> Option<String> {
    // Only the parameter name is case insensitive. Byte offsets into an
    // international header must remain valid for slicing the original.
    let lower = header.to_ascii_lowercase();
    let search = format!("{}=", param_name.to_ascii_lowercase());
    let mut search_start = 0usize;
    while let Some(relative) = lower[search_start..].find(&search) {
        let pos = search_start + relative;
        let has_parameter_boundary = pos == 0
            || lower[..pos]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_ascii_whitespace() || matches!(ch, ',' | ';'));
        if !has_parameter_boundary {
            search_start = pos + search.len();
            continue;
        }
        let rest = &header[pos + search.len()..];
        let rest = rest.trim_start();
        if rest.starts_with('"') {
            let inner = &rest[1..];
            let end = inner.find('"').unwrap_or(inner.len());
            return Some(inner[..end].to_string());
        } else {
            let end = rest
                .find(|c: char| c == ',' || c == ' ' || c == ';' || c == '\r' || c == '\n')
                .unwrap_or(rest.len());
            return Some(rest[..end].to_string());
        }
    }
    None
}

pub(super) fn extract_param(header_line: &str, param_name: &str) -> Option<String> {
    if param_name == "branch" {
        return validated_token_parameter(header_line, "branch")
            .ok()
            .flatten();
    }
    extract_auth_param(header_line, param_name)
}

#[allow(dead_code)]
pub(super) fn extract_status_code(first_line: &str) -> Option<u16> {
    let parts: Vec<&str> = first_line.split_whitespace().collect();
    if parts.len() >= 2 {
        parts[1].parse().ok()
    } else {
        None
    }
}

#[allow(dead_code)]
pub(super) fn extract_cseq_method(msg: &str) -> Option<String> {
    let cseq = extract_header(msg, "CSeq")?;
    let parts: Vec<&str> = cseq.split_whitespace().collect();
    if parts.len() >= 2 {
        Some(parts[1].to_uppercase())
    } else {
        None
    }
}
