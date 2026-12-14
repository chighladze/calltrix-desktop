use super::parsing::extract_auth_param;
use super::transaction::generate_tag;

pub(super) fn compute_digest_auth(
    www_auth: &str,
    username: &str,
    password: &str,
    method: &str,
    uri: &str,
) -> Option<String> {
    if !www_auth
        .split_whitespace()
        .next()
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("Digest"))
    {
        return None;
    }
    let realm = extract_auth_param(www_auth, "realm")?;
    let nonce = extract_auth_param(www_auth, "nonce")?;
    let qop_offer = extract_auth_param(www_auth, "qop");
    let opaque = extract_auth_param(www_auth, "opaque");
    let algorithm = extract_auth_param(www_auth, "algorithm").unwrap_or_else(|| "MD5".to_string());
    if !algorithm.eq_ignore_ascii_case("MD5")
        || [&realm, &nonce, username, uri].into_iter().any(|value| {
            value
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '"' | '\\'))
        })
    {
        return None;
    }

    let ha1 = md5_hex(&format!("{username}:{realm}:{password}"));
    let ha2 = md5_hex(&format!("{method}:{uri}"));

    let response;
    let mut extra = String::new();

    if let Some(ref qop) = qop_offer {
        if !qop
            .split(',')
            .any(|candidate| candidate.trim().eq_ignore_ascii_case("auth"))
        {
            return None;
        }
        let cnonce = generate_tag();
        let nc = "00000001";
        response = md5_hex(&format!("{ha1}:{nonce}:{nc}:{cnonce}:auth:{ha2}"));
        extra = format!(", qop=auth, nc={nc}, cnonce=\"{cnonce}\"");
    } else {
        response = md5_hex(&format!("{ha1}:{nonce}:{ha2}"));
    }

    let mut header = format!(
        "Digest username=\"{username}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", response=\"{response}\", algorithm=MD5{extra}"
    );

    if let Some(op) = opaque {
        header.push_str(&format!(", opaque=\"{op}\""));
    }

    Some(header)
}

#[cfg(test)]
pub(super) fn md5_hex(input: &str) -> String {
    md5_hex_impl(input)
}

#[cfg(not(test))]
fn md5_hex(input: &str) -> String {
    md5_hex_impl(input)
}

fn md5_hex_impl(input: &str) -> String {
    use md5::Digest;
    let result = md5::Md5::digest(input.as_bytes());
    format!("{:032x}", result)
}
