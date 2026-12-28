//! Stream framing uses the Content-Length in octets (RFC 3261 §18.3).
//! A frame, including headers, has the same size budget as a SIP datagram.

use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};
use tokio::time::timeout;
use zeroize::Zeroizing;

use super::super::parsing::extract_header;
use super::{Packet, StreamKind};

const MAX_PACKET: usize = 32 * 1024;

fn malformed() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub(super) fn matches_via(bytes: &[u8], transport: &str) -> bool {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|msg| extract_header(msg, "Via"))
        .and_then(|via| via.split_ascii_whitespace().next())
        .is_some_and(|protocol| protocol.eq_ignore_ascii_case(transport))
}

// The signaling transports share the same application builders. A TLS
// header or SDES key on a cleartext route is a local routing error, never a hint
// to fall back to a less secure transport.
fn check_cleartext(bytes: &[u8]) -> io::Result<()> {
    if matches_via(bytes, "SIP/2.0/TLS")
        || bytes.split(|b| *b == b'\n').any(|line| {
            line.trim_ascii_start()
                .get(..9)
                .is_some_and(|key| key.eq_ignore_ascii_case(b"a=crypto:"))
        })
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(super) fn check_udp(bytes: &[u8]) -> io::Result<()> {
    if matches_via(bytes, "SIP/2.0/TCP") {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    check_cleartext(bytes)
}

fn content_length(headers: &str) -> io::Result<usize> {
    let mut length = None;
    for line in headers.split("\r\n").skip(1) {
        // Do not resolve conflicting or folded length fields by precedence.
        let (name, value) = line.split_once(':').ok_or_else(malformed)?;
        if name.starts_with([' ', '\t']) || line.contains(['\r', '\n', '\0']) {
            return Err(malformed());
        }
        let name = name.trim_ascii_end();
        if name.eq_ignore_ascii_case("Content-Length") || name.eq_ignore_ascii_case("l") {
            let value = value.trim_ascii();
            if length.is_some()
                || value.is_empty()
                || !value.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(malformed());
            }
            length = Some(value.parse().map_err(|_| malformed())?);
        }
    }
    length.ok_or_else(malformed)
}

pub(super) async fn next_packet<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    deadline: Duration,
) -> io::Result<Packet> {
    // Waiting for the first byte is normal on an idle registration. Once a
    // frame begins, all fragments must arrive within one fixed deadline.
    if reader.fill_buf().await?.is_empty() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    timeout(deadline, read_packet(reader))
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

async fn read_packet<R: AsyncBufRead + Unpin>(reader: &mut R) -> io::Result<Packet> {
    let mut frame = Zeroizing::new(Vec::with_capacity(MAX_PACKET));
    loop {
        let input = reader.fill_buf().await?;
        if input.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let length = input
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(input.len(), |at| at + 1);
        if length > MAX_PACKET - frame.len() {
            return Err(malformed());
        }
        frame.extend_from_slice(&input[..length]);
        reader.consume(length);
        if frame.last() != Some(&b'\n') {
            continue;
        }
        if !frame.ends_with(b"\r\n") {
            return Err(malformed());
        }
        if frame.len() == 2 {
            frame.clear();
            return Ok(frame);
        }
        if frame.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let start = frame.len();
    let headers = std::str::from_utf8(&frame[..start - 4]).map_err(|_| malformed())?;
    let length = content_length(headers)?;
    if length > MAX_PACKET - start {
        return Err(malformed());
    }
    frame.resize(start + length, 0);
    reader.read_exact(&mut frame[start..]).await?;
    Ok(frame)
}

fn is_local_removal(headers: &str) -> bool {
    // Only our canonical removal request may carry a Contact parameter.
    // Count noncanonical spellings as well to reject conflicting duplicates.
    headers.starts_with("REGISTER ")
        && headers
            .lines()
            .filter(|line| {
                line.split_once(':')
                    .is_some_and(|(name, _)| name.trim_ascii_end().eq_ignore_ascii_case("Expires"))
            })
            .eq(["Expires: 0"])
}

// Preserve foreign Via values, routing headers, signed request URI, redirect
// target and body. Only locally generated sent-by and Contact are changed.
pub(super) fn stream_packet(
    bytes: &[u8],
    local: SocketAddr,
    udp_port: u16,
    kind: StreamKind,
) -> io::Result<Packet> {
    if bytes == b"\r\n\r\n" || bytes == b"\r\n" {
        return Ok(Zeroizing::new(bytes.to_vec()));
    }
    if bytes.len() > MAX_PACKET {
        return Err(malformed());
    }
    let protocol = kind.via();
    let transport = match kind {
        StreamKind::Tls => ";transport=tls",
        StreamKind::Tcp => {
            check_cleartext(bytes)?;
            ";transport=tcp"
        }
    };
    let msg = std::str::from_utf8(bytes).map_err(|_| malformed())?;
    let (headers, body) = msg.split_once("\r\n\r\n").ok_or_else(malformed)?;
    if content_length(headers)? != body.len() {
        return Err(malformed());
    }
    let response = headers.starts_with("SIP/2.0 ");
    let update_contact =
        !response || headers.starts_with("SIP/2.0 1") || headers.starts_with("SIP/2.0 2");
    let mut output = Zeroizing::new(Vec::with_capacity(bytes.len() + 64));
    let mut local_via = !response;
    for line in headers.split("\r\n") {
        if let Some(via) = line.strip_prefix("Via: SIP/2.0/UDP ").filter(|_| local_via) {
            local_via = false;
            let (_, parameters) = via.split_once(';').ok_or_else(malformed)?;
            output.extend_from_slice(format!("Via: {protocol} {local};{parameters}").as_bytes());
        } else if let Some(contact) = line
            .strip_prefix("Contact: <sip:")
            .filter(|_| update_contact)
        {
            let (user, endpoint) = contact.rsplit_once('@').ok_or_else(malformed)?;
            // Preserve only the binding removal parameter emitted by the
            // REGISTER builder. URI transport stays inside the angle brackets.
            let (endpoint, expiry) = match endpoint.strip_suffix(";expires=0") {
                Some(address) if is_local_removal(headers) => (address, ";expires=0"),
                Some(_) => return Err(malformed()),
                None => (endpoint, ""),
            };
            let address = endpoint
                .strip_suffix('>')
                .map(|text| text.strip_suffix(transport).unwrap_or(text))
                .and_then(|text| text.parse::<SocketAddr>().ok())
                .ok_or_else(malformed)?;
            if !address.is_ipv4() || (address != local && address.port() != udp_port) {
                return Err(malformed());
            }
            output.extend_from_slice(
                format!("Contact: <sip:{user}@{local}{transport}>{expiry}").as_bytes(),
            );
        } else {
            output.extend_from_slice(line.as_bytes());
        }
        output.extend_from_slice(b"\r\n");
    }
    output.extend_from_slice(b"\r\n");
    output.extend_from_slice(body.as_bytes());
    if output.len() > MAX_PACKET || !matches_via(&output, protocol) {
        return Err(malformed());
    }
    Ok(output)
}
