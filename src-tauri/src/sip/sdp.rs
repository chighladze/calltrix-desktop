use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};

use crate::models::AppSettings;
use crate::rtp::codec::CodecType;

/// Build SDP with explicit session-id and session-version (RFC 3264 compliant)
pub(super) fn build_sdp_ex(
    security: &super::sdes::AudioSecurity,
    ip: &str,
    rtp_port: u16,
    codecs: &[CodecType],
    direction: &str,
    session_id: u32,
    session_ver: u32,
    include_telephone_event: bool,
    rejected_video_mline: Option<&str>,
) -> zeroize::Zeroizing<String> {
    let mut pts: Vec<String> = Vec::new();
    let mut rtpmap = String::new();
    for codec in codecs {
        let pt = codec.payload_type();
        pts.push(pt.to_string());
        rtpmap.push_str(&format!("a=rtpmap:{pt} {}/8000\r\n", codec.name()));
    }
    if include_telephone_event {
        pts.push("101".to_string());
        rtpmap.push_str("a=rtpmap:101 telephone-event/8000\r\na=fmtp:101 0-16\r\n");
    }

    let pt_list = pts.join(" ");
    let profile = if security.required() {
        "RTP/SAVP"
    } else {
        "RTP/AVP"
    };
    let attribute = security.crypto_line();
    let crypto = attribute.as_str();
    let mut sdp = format!(
        "v=0\r\no=calltrix {session_id} {session_ver} IN IP4 {ip}\r\ns=Calltrix\r\nc=IN IP4 {ip}\r\nt=0 0\r\nm=audio {rtp_port} {profile} {pt_list}\r\n{crypto}{rtpmap}a=ptime:20\r\na={direction}\r\n"
    );

    if let Some(video_mline) = rejected_video_mline {
        sdp.push_str(video_mline);
    }

    zeroize::Zeroizing::new(sdp)
}

pub(super) fn sdp_has_active_video_media(sdp: &str) -> bool {
    for line in sdp.lines() {
        let line = line.trim();
        if line.starts_with("m=video ") {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if let Ok(port) = parts[1].parse::<u16>() {
                    if port > 0 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn normalize_video_codec_name(raw: &str) -> Option<&'static str> {
    let upper = raw.trim().to_ascii_uppercase();
    if upper.starts_with("H264") {
        Some("H264")
    } else if upper.starts_with("H263") {
        Some("H263")
    } else if upper.starts_with("VP8") {
        Some("VP8")
    } else if upper.starts_with("VP9") {
        Some("VP9")
    } else {
        None
    }
}

pub(super) fn parse_sdp_video_codec_with_preferences(sdp: &str) -> Option<String> {
    parse_sdp_video_media_with_preferences(sdp).map(|(_, codec)| codec)
}

pub(super) fn parse_sdp_video_media_with_preferences(sdp: &str) -> Option<(SocketAddr, String)> {
    let mut session_ip: Option<String> = None;
    let mut video_ip: Option<String> = None;
    let mut video_port: Option<u16> = None;
    let mut offered_pts: Vec<u8> = Vec::new();
    let mut rtpmap: HashMap<u8, String> = HashMap::new();
    let mut in_video_media = false;

    for line in sdp.lines() {
        let line = line.trim();

        if line.starts_with("m=") {
            in_video_media = line.starts_with("m=video ");
            if in_video_media {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 4 {
                    video_port = parts[1].parse::<u16>().ok();
                    offered_pts = parts
                        .iter()
                        .skip(3)
                        .filter_map(|pt| pt.parse::<u8>().ok())
                        .collect();
                }
            }
            continue;
        }

        if line.starts_with("c=IN IP4 ") {
            let ip = line[9..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
            if ip.is_empty() {
                continue;
            }
            if in_video_media {
                video_ip = Some(ip);
            } else if session_ip.is_none() {
                session_ip = Some(ip);
            }
            continue;
        }

        if line.starts_with("a=rtpmap:") {
            let rest = &line[9..];
            if let Some(space) = rest.find(' ') {
                let pt: u8 = rest[..space].parse().unwrap_or(255);
                let codec_name = &rest[space + 1..];
                if let Some(norm) = normalize_video_codec_name(codec_name) {
                    rtpmap.insert(pt, norm.to_string());
                }
            }
        }
    }

    let port = video_port?;
    if port == 0 || offered_pts.is_empty() {
        return None;
    }

    let ip = video_ip.or(session_ip)?;
    if ip == "0.0.0.0" {
        return None;
    }

    let preferred_order = ["H264", "VP8", "VP9", "H263"];
    let codec = preferred_order
        .iter()
        .find_map(|preferred| {
            offered_pts.iter().find_map(|pt| {
                rtpmap.get(pt).and_then(|codec| {
                    if codec.eq_ignore_ascii_case(preferred) {
                        Some(codec.clone())
                    } else {
                        None
                    }
                })
            })
        })
        .or_else(|| offered_pts.iter().find_map(|pt| rtpmap.get(pt).cloned()))?;

    let addr: SocketAddr = format!("{ip}:{port}").parse().ok()?;
    Some((addr, codec))
}

fn video_codec_pts(settings: &AppSettings) -> Vec<(&'static str, u8)> {
    let mut pts: Vec<(&str, u8)> = Vec::new();

    let preferred = settings.video_codec.trim().to_ascii_uppercase();
    if !preferred.is_empty() {
        match preferred.as_str() {
            "H264" => pts.push(("H264", 96)),
            "H263" | "H263-1998" => pts.push(("H263-1998", 97)),
            "VP8" => pts.push(("VP8", 98)),
            "VP9" => pts.push(("VP9", 99)),
            _ => {}
        }
    }

    if settings.video_h264 && !pts.iter().any(|(n, _)| *n == "H264") {
        pts.push(("H264", 96));
    }
    if settings.video_h263 && !pts.iter().any(|(n, _)| *n == "H263-1998") {
        pts.push(("H263-1998", 97));
    }
    if settings.video_vp8 && !pts.iter().any(|(n, _)| *n == "VP8") {
        pts.push(("VP8", 98));
    }
    if settings.video_vp9 && !pts.iter().any(|(n, _)| *n == "VP9") {
        pts.push(("VP9", 99));
    }

    if pts.is_empty() {
        pts.push(("H264", 96));
    }

    pts
}

pub(super) fn build_rejected_video_mline(settings: &AppSettings) -> Option<String> {
    let pts = video_codec_pts(settings);

    let pt_list = pts
        .iter()
        .map(|(_, pt)| pt.to_string())
        .collect::<Vec<String>>()
        .join(" ");
    let rtpmap = pts
        .iter()
        .map(|(name, pt)| format!("a=rtpmap:{pt} {name}/90000\r\n"))
        .collect::<String>();

    Some(format!(
        "m=video 0 RTP/AVP {pt_list}\r\n{rtpmap}a=inactive\r\n"
    ))
}

/// Build an active video m= line (port > 0) for SDP offers/answers when video is enabled.
pub(super) fn build_active_video_mline(
    settings: &AppSettings,
    video_port: u16,
    direction: &str,
) -> String {
    let pts = video_codec_pts(settings);

    let pt_list = pts
        .iter()
        .map(|(_, pt)| pt.to_string())
        .collect::<Vec<String>>()
        .join(" ");
    let rtpmap = pts
        .iter()
        .map(|(name, pt)| format!("a=rtpmap:{pt} {name}/90000\r\n"))
        .collect::<String>();

    let bitrate_line = if settings.video_bitrate > 0 {
        format!("b=AS:{}\r\n", settings.video_bitrate)
    } else {
        String::new()
    };

    format!("m=video {video_port} RTP/AVP {pt_list}\r\n{bitrate_line}{rtpmap}a={direction}\r\n")
}

/// Parse the direction that applies to the first audio media section.
///
/// A media-level direction overrides the session-level default. Direction
/// attributes belonging to video or any other media section must not affect
/// audio hold/resume state.
pub(super) fn parse_sdp_direction(sdp: &str) -> Option<&'static str> {
    let mut session_direction = None;
    let mut audio_direction = None;
    let mut scope = SdpScope::Session;
    let mut found_audio = false;

    for line in sdp.lines().map(str::trim) {
        if let Some(media) = line.strip_prefix("m=") {
            let is_audio = media
                .split_whitespace()
                .next()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("audio"));
            scope = if is_audio && !found_audio {
                found_audio = true;
                SdpScope::Audio
            } else {
                SdpScope::OtherMedia
            };
            continue;
        }

        let Some(direction) = sdp_direction_value(line) else {
            continue;
        };
        match scope {
            SdpScope::Session => session_direction.get_or_insert(direction),
            SdpScope::Audio => audio_direction.get_or_insert(direction),
            SdpScope::OtherMedia => continue,
        };
    }

    audio_direction.or(session_direction)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LocalMediaPermissions {
    pub(super) tx_enabled: bool,
    pub(super) rx_enabled: bool,
    pub(super) remote_places_call_on_hold: bool,
}

/// Convert the remote RFC3264 direction into permissions for Calltrix's local
/// RTP sender and receiver. Local user hold is a separate policy enforced by
/// `RtpSession` and must never be folded into this mapping.
pub(super) fn local_media_permissions_for_remote_direction(
    remote_direction: &str,
) -> Option<LocalMediaPermissions> {
    let permissions = match remote_direction {
        "sendrecv" => LocalMediaPermissions {
            tx_enabled: true,
            rx_enabled: true,
            remote_places_call_on_hold: false,
        },
        "sendonly" => LocalMediaPermissions {
            tx_enabled: false,
            rx_enabled: true,
            remote_places_call_on_hold: true,
        },
        "recvonly" => LocalMediaPermissions {
            tx_enabled: true,
            rx_enabled: false,
            remote_places_call_on_hold: false,
        },
        "inactive" => LocalMediaPermissions {
            tx_enabled: false,
            rx_enabled: false,
            remote_places_call_on_hold: true,
        },
        _ => return None,
    };
    Some(permissions)
}

pub(super) fn local_offer_direction(local_hold: bool) -> &'static str {
    if local_hold {
        // RtpSession local hold gates capture, transmit, receive, and playout.
        // Advertising inactive keeps SDP aligned with actual media behavior.
        "inactive"
    } else {
        "sendrecv"
    }
}

/// RFC3264 direction compatibility for an answer to our current offer.
pub(super) fn answer_direction_is_compatible(offer: &str, answer: &str) -> bool {
    match offer {
        "sendrecv" => matches!(answer, "sendrecv" | "sendonly" | "recvonly" | "inactive"),
        "sendonly" => matches!(answer, "recvonly" | "inactive"),
        "recvonly" => matches!(answer, "sendonly" | "inactive"),
        "inactive" => answer == "inactive",
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IncomingAudioOffer {
    pub(super) remote_addr: SocketAddr,
    pub(super) codec: CodecType,
    pub(super) remote_direction: &'static str,
    pub(super) answer_direction: &'static str,
    pub(super) local_media_permissions: LocalMediaPermissions,
}

/// Negotiate the audio portion of an incoming offer through the canonical
/// strict G.711/20 ms parser, then derive the RFC3264 answer direction.
pub(super) fn negotiate_incoming_audio_offer(
    sdp: &str,
    remote_ip: &str,
    preferred_codecs: &[CodecType],
    force_codec: bool,
) -> Option<IncomingAudioOffer> {
    let (remote_addr, codec) =
        parse_sdp_media_with_preferences(sdp, remote_ip, preferred_codecs, force_codec)?;
    incoming_audio_offer_from_media(sdp, remote_addr, codec)
}

/// Established peers sometimes express hold with a null IPv4 connection.
/// Validate the complete codec/ptime offer through the same strict parser but
/// retain the already negotiated endpoint for that one legacy hold form.
pub(super) fn negotiate_incoming_reinvite_audio_offer(
    sdp: &str,
    remote_ip: &str,
    existing_remote_addr: SocketAddr,
    preferred_codecs: &[CodecType],
    force_codec: bool,
) -> Option<IncomingAudioOffer> {
    if let Some(offer) =
        negotiate_incoming_audio_offer(sdp, remote_ip, preferred_codecs, force_codec)
    {
        return Some(offer);
    }

    let direction = parse_sdp_direction(sdp).unwrap_or("sendrecv");
    if !matches!(direction, "sendonly" | "inactive") {
        return None;
    }
    let existing_ip = match existing_remote_addr.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_unspecified() => ip,
        _ => return None,
    };
    let normalized = normalize_legacy_hold_connection(sdp, existing_ip)?;
    let (_normalized_addr, codec) = parse_sdp_media_with_preferences(
        &normalized,
        &existing_ip.to_string(),
        preferred_codecs,
        force_codec,
    )?;
    incoming_audio_offer_from_media(sdp, existing_remote_addr, codec)
}

fn incoming_audio_offer_from_media(
    sdp: &str,
    remote_addr: SocketAddr,
    codec: CodecType,
) -> Option<IncomingAudioOffer> {
    let remote_direction = parse_sdp_direction(sdp).unwrap_or("sendrecv");
    let permissions = local_media_permissions_for_remote_direction(remote_direction)?;
    let answer_direction = match remote_direction {
        "sendrecv" => "sendrecv",
        "sendonly" => "recvonly",
        "recvonly" => "sendonly",
        "inactive" => "inactive",
        _ => return None,
    };

    Some(IncomingAudioOffer {
        remote_addr,
        codec,
        remote_direction,
        answer_direction,
        local_media_permissions: permissions,
    })
}

fn normalize_legacy_hold_connection(sdp: &str, replacement: Ipv4Addr) -> Option<String> {
    let mut normalized = String::with_capacity(sdp.len() + 16);
    let mut scope = SdpScope::Session;
    let mut found_audio = false;
    let mut replaced = false;

    for line in sdp.lines().map(str::trim) {
        if let Some(media) = line.strip_prefix("m=") {
            let is_audio = media
                .split_whitespace()
                .next()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("audio"));
            scope = if is_audio && !found_audio {
                found_audio = true;
                SdpScope::Audio
            } else {
                SdpScope::OtherMedia
            };
        }

        let replacement_applies = matches!(scope, SdpScope::Session | SdpScope::Audio)
            && line.eq_ignore_ascii_case("c=IN IP4 0.0.0.0");
        if replacement_applies {
            normalized.push_str(&format!("c=IN IP4 {replacement}\r\n"));
            replaced = true;
        } else {
            normalized.push_str(line);
            normalized.push_str("\r\n");
        }
    }

    replaced.then_some(normalized)
}

const LOCAL_G711_PTIME_MS: u16 = 20;
const MAX_SANE_PACKET_TIME_MS: u16 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SdpScope {
    Session,
    Audio,
    OtherMedia,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioPayloadMapping {
    Pcmu,
    Pcma,
    TelephoneEvent,
    Unsupported,
}

struct AudioMediaSection {
    port: u16,
    offered_pts: Vec<u8>,
    connection_ip: Option<Ipv4Addr>,
    rtpmap: HashMap<u8, AudioPayloadMapping>,
    ptime_ms: Option<u16>,
    maxptime_ms: Option<u16>,
    direction: Option<&'static str>,
}

fn sdp_direction_value(line: &str) -> Option<&'static str> {
    match line {
        "a=sendrecv" => Some("sendrecv"),
        "a=sendonly" => Some("sendonly"),
        "a=recvonly" => Some("recvonly"),
        "a=inactive" => Some("inactive"),
        _ => None,
    }
}

fn set_once<T>(slot: &mut Option<T>, value: T) -> Option<()> {
    if slot.is_some() {
        return None;
    }
    *slot = Some(value);
    Some(())
}

fn parse_ipv4_connection(line: &str) -> Option<Ipv4Addr> {
    let mut parts = line.strip_prefix("c=")?.split_whitespace();
    if !parts.next()?.eq_ignore_ascii_case("IN") || !parts.next()?.eq_ignore_ascii_case("IP4") {
        return None;
    }
    let ip = parts.next()?.parse::<Ipv4Addr>().ok()?;
    // A null connection is not a usable endpoint for initial media setup.
    // Established hold re-INVITEs are handled separately and retain their
    // existing RTP endpoint while media is marked held.
    if parts.next().is_some() || ip.is_unspecified() {
        return None;
    }
    Some(ip)
}

fn parse_audio_media_line(line: &str) -> Option<AudioMediaSection> {
    let mut parts = line.strip_prefix("m=")?.split_whitespace();
    if !parts.next()?.eq_ignore_ascii_case("audio") {
        return None;
    }

    let port = parts.next()?.parse::<u16>().ok()?;
    if port == 0 || !parts.next()?.eq_ignore_ascii_case("RTP/AVP") {
        return None;
    }

    let mut offered_pts = Vec::new();
    for raw_pt in parts {
        let pt = raw_pt.parse::<u8>().ok()?;
        if pt > 127 || offered_pts.contains(&pt) {
            return None;
        }
        offered_pts.push(pt);
    }
    if offered_pts.is_empty() {
        return None;
    }

    Some(AudioMediaSection {
        port,
        offered_pts,
        connection_ip: None,
        rtpmap: HashMap::new(),
        ptime_ms: None,
        maxptime_ms: None,
        direction: None,
    })
}

fn parse_audio_rtpmap(line: &str) -> Option<(u8, AudioPayloadMapping)> {
    let mut fields = line.strip_prefix("a=rtpmap:")?.split_whitespace();
    let pt = fields.next()?.parse::<u8>().ok()?;
    let format = fields.next()?;
    if pt > 127 || fields.next().is_some() {
        return None;
    }

    let mut format_parts = format.split('/');
    let encoding = format_parts.next()?;
    let clock_rate = format_parts.next()?.parse::<u32>().ok()?;
    let channels = format_parts
        .next()
        .map(|raw| raw.parse::<u16>().ok())
        .unwrap_or(Some(1))?;
    if encoding.is_empty() || clock_rate == 0 || channels == 0 || format_parts.next().is_some() {
        return None;
    }

    let mapping = if encoding.eq_ignore_ascii_case("PCMU") {
        if clock_rate != 8_000 || channels != 1 {
            return None;
        }
        AudioPayloadMapping::Pcmu
    } else if encoding.eq_ignore_ascii_case("PCMA") {
        if clock_rate != 8_000 || channels != 1 {
            return None;
        }
        AudioPayloadMapping::Pcma
    } else if encoding.eq_ignore_ascii_case("telephone-event") {
        if clock_rate != 8_000 || channels != 1 {
            return None;
        }
        AudioPayloadMapping::TelephoneEvent
    } else {
        AudioPayloadMapping::Unsupported
    };

    Some((pt, mapping))
}

fn parse_positive_packet_time(line: &str, attribute: &str) -> Option<u16> {
    let raw = line.strip_prefix(attribute)?;
    if raw.is_empty() || raw.split_whitespace().count() != 1 {
        return None;
    }
    let value = raw.parse::<u16>().ok()?;
    (value > 0 && value <= MAX_SANE_PACKET_TIME_MS).then_some(value)
}

fn parse_supported_g711_ptime(line: &str) -> Option<u16> {
    let value = parse_positive_packet_time(line, "a=ptime:")?;
    (value == LOCAL_G711_PTIME_MS).then_some(value)
}

fn normalized_g711_ptime(ptime_ms: Option<u16>, maxptime_ms: Option<u16>) -> Option<u16> {
    let requested = ptime_ms.unwrap_or(LOCAL_G711_PTIME_MS);
    if requested != LOCAL_G711_PTIME_MS {
        return None;
    }

    if let Some(maximum) = maxptime_ms {
        if requested > maximum || LOCAL_G711_PTIME_MS > maximum {
            return None;
        }
    }

    // The current RTP/jitter path stores fixed 160-sample G.711 frames, so
    // negotiation must stay at 20 ms until repacketization is implemented.
    Some(LOCAL_G711_PTIME_MS)
}

#[allow(dead_code)]
pub(super) fn parse_sdp_media(sdp: &str, remote_ip: &str) -> Option<(SocketAddr, CodecType)> {
    parse_sdp_media_with_preferences(sdp, remote_ip, &default_offer_codecs(), false)
}

pub(super) fn parse_sdp_media_with_preferences(
    sdp: &str,
    remote_ip: &str,
    preferred_codecs: &[CodecType],
    force_codec: bool,
) -> Option<(SocketAddr, CodecType)> {
    let fallback_ip = remote_ip.trim().parse::<Ipv4Addr>().ok()?;
    if fallback_ip.is_unspecified() || preferred_codecs.is_empty() {
        return None;
    }

    let mut scope = SdpScope::Session;
    let mut session_ip = None;
    let mut session_direction = None;
    let mut audio = None;
    let mut saw_other_media_connection = false;

    for line in sdp.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.starts_with("m=") {
            let media_kind = line.strip_prefix("m=")?.split_whitespace().next()?;
            if media_kind.eq_ignore_ascii_case("audio") {
                // Calltrix currently negotiates one audio stream. Accepting a
                // second m=audio line without preserving SDP m-line ordering
                // in the answer would negotiate the wrong media section.
                if audio.is_some() {
                    return None;
                }
                audio = Some(parse_audio_media_line(line)?);
                scope = SdpScope::Audio;
            } else {
                scope = SdpScope::OtherMedia;
            }
            continue;
        }

        if line.starts_with("c=") {
            match scope {
                SdpScope::Session => {
                    let ip = parse_ipv4_connection(line)?;
                    set_once(&mut session_ip, ip)?;
                }
                SdpScope::Audio => {
                    let ip = parse_ipv4_connection(line)?;
                    set_once(&mut audio.as_mut()?.connection_ip, ip)?;
                }
                SdpScope::OtherMedia => saw_other_media_connection = true,
            }
            continue;
        }

        if let Some(direction) = sdp_direction_value(line) {
            match scope {
                SdpScope::Session => set_once(&mut session_direction, direction)?,
                SdpScope::Audio => set_once(&mut audio.as_mut()?.direction, direction)?,
                SdpScope::OtherMedia => {}
            }
            continue;
        }

        if matches!(scope, SdpScope::Audio) && (line == "a=rtpmap" || line.starts_with("a=rtpmap:"))
        {
            let (pt, mapping) = parse_audio_rtpmap(line)?;
            let audio = audio.as_mut()?;
            if !audio.offered_pts.contains(&pt) || audio.rtpmap.insert(pt, mapping).is_some() {
                return None;
            }
            continue;
        }

        if matches!(scope, SdpScope::Audio) && (line == "a=ptime" || line.starts_with("a=ptime:")) {
            let ptime = parse_supported_g711_ptime(line)?;
            set_once(&mut audio.as_mut()?.ptime_ms, ptime)?;
            continue;
        }

        if matches!(scope, SdpScope::Audio)
            && (line == "a=maxptime" || line.starts_with("a=maxptime:"))
        {
            let maxptime = parse_positive_packet_time(line, "a=maxptime:")?;
            set_once(&mut audio.as_mut()?.maxptime_ms, maxptime)?;
        }
    }

    let audio = audio?;
    let _direction = audio.direction.or(session_direction).unwrap_or("sendrecv");
    let _normalized_ptime = normalized_g711_ptime(audio.ptime_ms, audio.maxptime_ms)?;

    let mut offered_codecs = Vec::new();
    for pt in &audio.offered_pts {
        let codec = match *pt {
            0 => match audio.rtpmap.get(pt) {
                None | Some(AudioPayloadMapping::Pcmu) => Some(CodecType::PCMU),
                _ => return None,
            },
            8 => match audio.rtpmap.get(pt) {
                None | Some(AudioPayloadMapping::Pcma) => Some(CodecType::PCMA),
                _ => return None,
            },
            // Dynamic G.711 payload numbers are not accepted yet: the RTP
            // session currently derives RX payload type from CodecType (0/8).
            _ => None,
        };
        if let Some(codec) = codec {
            offered_codecs.push(codec);
        }
    }

    let codec = if force_codec {
        preferred_codecs
            .first()
            .copied()
            .filter(|codec| offered_codecs.contains(codec))?
    } else {
        preferred_codecs
            .iter()
            .copied()
            .find(|codec| offered_codecs.contains(codec))?
    };

    // `remote_ip` is retained as a compatibility fallback for SDP without a
    // connection line. Never let a connection scoped only to another media
    // section leak into audio through that caller-provided fallback.
    let ip = audio
        .connection_ip
        .or(session_ip)
        .or_else(|| (!saw_other_media_connection).then_some(fallback_ip))?;
    if ip.is_unspecified() {
        return None;
    }
    Some((SocketAddr::from((ip, audio.port)), codec))
}

fn default_offer_codecs() -> Vec<CodecType> {
    vec![CodecType::PCMU, CodecType::PCMA]
}

pub(super) fn preferred_audio_codecs(settings: &AppSettings) -> Vec<CodecType> {
    let mut parsed: Vec<CodecType> = Vec::new();

    for raw in settings
        .audio_codecs
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|token| !token.trim().is_empty())
    {
        let token = raw
            .split('/')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_uppercase();

        let codec = match token.as_str() {
            "PCMU" | "G711U" | "ULAW" | "MU-LAW" => Some(CodecType::PCMU),
            "PCMA" | "G711A" | "ALAW" | "A-LAW" => Some(CodecType::PCMA),
            _ => None,
        };

        if let Some(codec) = codec {
            if !parsed.contains(&codec) {
                parsed.push(codec);
            }
        }
    }

    if parsed.is_empty() {
        default_offer_codecs()
    } else {
        parsed
    }
}

pub(super) fn effective_offer_codecs(settings: &AppSettings) -> Vec<CodecType> {
    let preferred = preferred_audio_codecs(settings);
    if settings.force_codec {
        vec![preferred.first().copied().unwrap_or(CodecType::PCMU)]
    } else {
        preferred
    }
}

pub(super) fn should_advertise_telephone_event(_settings: &AppSettings) -> bool {
    // The Windows alpha implements SIP INFO only. Advertising RFC 2833 here
    // would claim an RTP event sender that does not exist.
    false
}
