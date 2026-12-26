use super::parsing::is_sip_token_byte;
use super::transaction::generate_tag;

#[derive(Default)]
struct Challenge<'a> {
    realm: Option<&'a str>,
    nonce: Option<&'a str>,
    qop: Option<&'a str>,
    opaque: Option<&'a str>,
    algorithm: Option<&'a str>,
}

// Parse one challenge. A comma inside a quoted realm or qop list is data.
// Reject ambiguous fields rather than falling back to a weaker default.
fn parse_challenge(header: &str) -> Option<Challenge<'_>> {
    let (scheme, mut fields) = header.trim().split_once([' ', '\t'])?;
    if !scheme.eq_ignore_ascii_case("Digest") || header.contains(['\r', '\n', '\0']) {
        return None;
    }
    let mut challenge = Challenge::default();
    loop {
        let (name, rest) = fields.trim_start().split_once('=')?;
        let name = name.trim_end();
        if name.is_empty() || !name.bytes().all(is_sip_token_byte) {
            return None;
        }
        let rest = rest.trim_start();
        let (value, tail) = if let Some(quoted) = rest.strip_prefix('"') {
            let (value, tail) = quoted.split_once('"')?;
            if value.contains('\\') || value.chars().any(char::is_control) {
                return None;
            }
            (value, tail.trim_start())
        } else {
            let len = rest.find(',').unwrap_or(rest.len());
            let value = rest[..len].trim_end();
            if value.is_empty() || !value.bytes().all(is_sip_token_byte) {
                return None;
            }
            (value, &rest[len..])
        };
        let slot = match name.to_ascii_lowercase().as_str() {
            "realm" => Some(&mut challenge.realm),
            "nonce" => Some(&mut challenge.nonce),
            "qop" => Some(&mut challenge.qop),
            "opaque" => Some(&mut challenge.opaque),
            "algorithm" => Some(&mut challenge.algorithm),
            _ => None,
        };
        if slot.is_some_and(|slot| slot.replace(value).is_some()) {
            return None;
        }
        if tail.is_empty() {
            return Some(challenge);
        }
        fields = tail.strip_prefix(',')?;
    }
}

pub(super) fn compute_digest_auth(
    www_auth: &str,
    username: &str,
    password: &str,
    method: &str,
    uri: &str,
) -> Option<String> {
    let challenge = parse_challenge(www_auth)?;
    let realm = challenge.realm?;
    let nonce = challenge.nonce.filter(|value| !value.is_empty())?;
    let algorithm = challenge.algorithm.unwrap_or("MD5");
    if !algorithm.eq_ignore_ascii_case("MD5")
        || [username, uri].into_iter().any(|value| {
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

    if let Some(qop) = challenge.qop {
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

    if let Some(op) = challenge.opaque {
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
