//! RFC 4568 SDES for one audio stream. Only a verified SIP TLS flow can
//! carry this offer. Keep key material out of the codec parser and events.
use base64::{engine::general_purpose::STANDARD, Engine};
use rand::{rngs::OsRng, RngCore};
use zeroize::Zeroizing;

use super::types::SipCall;
use crate::models::{CallMediaSecurity, CallState, SrtpMode};
use crate::rtp::session::RtpSession;

const SUITE: &str = "AES_CM_128_HMAC_SHA1_80";
type Key = Zeroizing<[u8; 30]>;

// Deliberately no Debug, Clone or serialization of the keys.
#[derive(Default)]
pub(super) struct AudioSecurity {
    local: Option<Key>,
    remote: Option<Key>,
    tag: u32,
    installed: bool,
}

pub(super) struct CheckedAudio {
    pub(super) codec_sdp: String,
    tag: u32,
    remote: Option<Key>,
}

impl AudioSecurity {
    pub(super) fn outgoing(mode: &SrtpMode, tls: bool) -> Option<Self> {
        match mode {
            SrtpMode::Disabled => Some(Self::default()),
            SrtpMode::Required if tls => {
                let mut local = Key::default();
                OsRng.try_fill_bytes(&mut *local).ok()?;
                Some(Self {
                    local: Some(local),
                    tag: 1,
                    ..Self::default()
                })
            }
            _ => None,
        }
    }

    pub(super) fn incoming(mode: &SrtpMode, tls: bool, body: &str) -> Option<(Self, String)> {
        let mut security = Self::outgoing(mode, tls)?;
        let checked = security.remote_sdp(body, false)?;
        security.remote = checked.remote;
        security.tag = checked.tag;
        Some((security, checked.codec_sdp))
    }

    pub(super) fn required(&self) -> bool {
        self.local.is_some()
    }

    pub(super) fn crypto_line(&self) -> Zeroizing<String> {
        let Some(local) = &self.local else {
            return Zeroizing::default();
        };
        let encoded = Zeroizing::new(STANDARD.encode(&**local));
        Zeroizing::new(format!(
            "a=crypto:{} {SUITE} inline:{}\r\n",
            self.tag,
            encoded.as_str()
        ))
    }

    pub(super) fn remote_sdp(&self, body: &str, answer: bool) -> Option<CheckedAudio> {
        let mut codec_sdp = String::with_capacity(body.len());
        let mut audio = false;
        let mut saw_audio = false;
        let mut tags = std::collections::HashSet::new();
        let mut tag = 0;
        let mut remote = None;

        for line in body.lines().map(str::trim) {
            if let Some(media) = line.strip_prefix("m=") {
                let mut fields = media.split_whitespace();
                audio = fields.next()?.eq_ignore_ascii_case("audio");
                let port = fields.next()?;
                if audio {
                    if saw_audio {
                        return None;
                    }
                    saw_audio = true;
                    let profile = fields.next()?;
                    let expected = if self.required() {
                        "RTP/SAVP"
                    } else {
                        "RTP/AVP"
                    };
                    if !profile.eq_ignore_ascii_case(expected) {
                        return None;
                    }
                    // The existing codec-only parser understands AVP. Project
                    // the verified profile onto it, never onto a wire message.
                    codec_sdp.push_str("m=audio ");
                    codec_sdp.push_str(port);
                    codec_sdp.push_str(" RTP/AVP");
                    for payload in fields {
                        codec_sdp.push(' ');
                        codec_sdp.push_str(payload);
                    }
                    codec_sdp.push_str("\r\n");
                    continue;
                } else if self.required() && port != "0" {
                    // No SRTP video context is available.
                    return None;
                }
            }
            if line
                .get(..2)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("k="))
            {
                return None;
            }
            if line
                .get(..8)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("a=crypto"))
            {
                if !audio || !self.required() || (answer && !tags.is_empty()) {
                    return None;
                }
                let mut fields = line.strip_prefix("a=crypto:")?.split_ascii_whitespace();
                let raw_tag = fields.next()?;
                if raw_tag.starts_with('0')
                    || raw_tag.len() > 9
                    || !raw_tag.bytes().all(|b| b.is_ascii_digit())
                {
                    return None;
                }
                let candidate = raw_tag.parse::<u32>().ok()?;
                if !tags.insert(candidate) {
                    return None;
                }
                let suite = fields.next()?;
                let key_param = fields.next()?;
                if suite != SUITE {
                    // An offer may include alternative suites with unique tags.
                    if answer {
                        return None;
                    }
                    continue;
                }
                if remote.is_some() || fields.next().is_some() {
                    return None;
                }
                let encoded = key_param.strip_prefix("inline:")?;
                // Exactly 16 bytes of key and 14 of salt. No MKI, lifetime,
                // additional keys or parameters that weaken the chosen suite.
                let mut key = Key::default();
                if encoded.len() != 40
                    || STANDARD.decode_slice(encoded, &mut *key).ok()? != 30
                    || key[..16] == self.local.as_ref()?[..16]
                {
                    return None;
                }
                tag = candidate;
                remote = Some(key);
                continue;
            }
            codec_sdp.push_str(line);
            codec_sdp.push_str("\r\n");
        }
        // Re-INVITEs retain the existing contexts, ROC and replay window.
        // Never reset a context or silently negotiate an unsupported rekey.
        if !saw_audio
            || self.required() != remote.is_some()
            || ((answer || self.remote.is_some()) && self.tag != tag)
            || (self.remote.is_some() && self.remote != remote)
        {
            return None;
        }
        Some(CheckedAudio {
            codec_sdp,
            tag,
            remote,
        })
    }

    pub(super) fn accept_answer(
        &mut self,
        checked: CheckedAudio,
        session: Option<&RtpSession>,
    ) -> Option<()> {
        if self.required() && !self.installed {
            self.remote = checked.remote;
            self.install(session?).ok()?;
        }
        Some(())
    }

    pub(super) fn install(&mut self, session: &RtpSession) -> Result<(), String> {
        if let Some(local) = &self.local {
            let remote = self.remote.as_ref().ok_or("Missing SRTP key")?;
            session.set_srtp(local, remote)?;
            self.installed = true;
        }
        Ok(())
    }
}

impl SipCall {
    fn media_established(&self) -> bool {
        self.connected_at.is_some()
            && matches!(
                self.state,
                CallState::Connected | CallState::OnHold | CallState::Transferring
            )
    }

    pub(super) fn srtp_active(&self) -> bool {
        self.media_established()
            && self.remote_addr.is_some_and(super::wire::is_tls)
            && self.audio_security.installed
    }

    pub(super) fn media_security(&self) -> Option<CallMediaSecurity> {
        if !self.media_established() {
            return None;
        }
        let peer = self.remote_addr?;
        match (super::wire::is_tls(peer), self.srtp_active()) {
            (true, true) => Some(CallMediaSecurity::TlsSrtp),
            (_, false) if self.audio_security.required() => None,
            (true, false) => Some(CallMediaSecurity::TlsRtp),
            (false, false) if super::wire::is_tcp(peer) => Some(CallMediaSecurity::TcpRtp),
            (false, false) if peer.is_ipv4() => Some(CallMediaSecurity::UdpRtp),
            (false, _) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{CallEndReason, CallMediaError};
    use crate::rtp::codec::CodecType;
    use crate::sip::hold::tests::{pending_call, response};
    use crate::sip::sdp::{build_sdp_ex, parse_sdp_media};
    use crate::sip::types::LocalInvitePurpose;
    use crate::sip::SipEngine;
    use std::time::Instant;

    fn sdp(security: &AudioSecurity, direction: &str) -> Zeroizing<String> {
        build_sdp_ex(
            security,
            "192.0.2.1",
            4000,
            &[CodecType::PCMU],
            direction,
            1,
            1,
            false,
            None,
        )
    }

    fn offer(tag: &str, byte: u8) -> String {
        let key = STANDARD.encode([byte; 30]);
        format!("v=0\r\nc=IN IP4 192.0.2.2\r\nm=audio 5000 RTP/SAVP 0\r\na=crypto:{tag} {SUITE} inline:{key}\r\na=sendrecv\r\n")
    }

    #[test]
    fn security_policy_never_sends_sdes_over_cleartext_or_in_disabled_mode() {
        assert!(AudioSecurity::outgoing(&SrtpMode::Required, false).is_none());
        assert!(AudioSecurity::outgoing(&SrtpMode::Optional, true).is_none());
        for tls in [true, false] {
            let clear = AudioSecurity::outgoing(&SrtpMode::Disabled, tls).unwrap();
            let message = sdp(&clear, "sendrecv");
            assert!(message.contains("m=audio 4000 RTP/AVP 0\r\n"));
            assert!(!message.contains("a=crypto"));
            assert!(clear.remote_sdp(&message, true).is_some());
            let secure = offer("1", 4);
            assert!(clear.remote_sdp(&secure, false).is_none());
            assert!(clear
                .remote_sdp(&secure.replace("RTP/SAVP", "RTP/AVP"), false)
                .is_none());
        }
        assert!(AudioSecurity::incoming(&SrtpMode::Required, false, &offer("1", 1)).is_none());
    }

    #[test]
    fn sdes_round_trip_selects_the_offered_tag_and_keeps_keys_out_of_codec_sdp() {
        let caller = AudioSecurity::outgoing(&SrtpMode::Required, true).unwrap();
        let message = sdp(&caller, "sendrecv");
        assert!(message.contains("m=audio 4000 RTP/SAVP 0\r\n"));
        assert_eq!(message.matches("a=crypto:1 ").count(), 1);
        assert!(
            caller.remote_sdp(&message, true).is_none(),
            "reject reflected key"
        );
        let (callee, codec_sdp) =
            AudioSecurity::incoming(&SrtpMode::Required, true, &message).unwrap();
        assert!(!codec_sdp.contains("crypto"));
        assert!(!codec_sdp.contains("inline"));
        assert!(parse_sdp_media(&codec_sdp, "192.0.2.1").is_some());
        let answer = sdp(&callee, "sendrecv");
        let checked = caller.remote_sdp(&answer, true).unwrap();
        assert!(checked.remote == callee.local && callee.remote == caller.local);
        assert!(caller.local != callee.local);
        assert!(caller
            .remote_sdp(&answer.replace("crypto:1 ", "crypto:2 "), true)
            .is_none());
        let hold = sdp(&caller, "inactive");
        assert!(callee.remote_sdp(&hold, false).is_some());
        assert!(
            callee.remote_sdp(&offer("1", 3), false).is_none(),
            "reject rekey"
        );
    }

    #[test]
    fn one_supported_suite_may_be_selected_from_an_offer_but_not_multiple_answers() {
        let extra = format!(
            "a=crypto:2 AES_CM_128_HMAC_SHA1_32 inline:{}\r\n",
            STANDARD.encode([3u8; 30])
        );
        let with_extra = offer("17", 2).replace("a=sendrecv", &extra);
        let (callee, _) = AudioSecurity::incoming(&SrtpMode::Required, true, &with_extra).unwrap();
        let answer = sdp(&callee, "sendrecv");
        assert!(answer.contains("a=crypto:17 AES_CM_128_HMAC_SHA1_80 inline:"));
        assert_eq!(answer.matches("a=crypto:").count(), 1);
        assert!(callee.remote_sdp(&with_extra, true).is_none());
        assert!(callee
            .remote_sdp(&with_extra.replace("crypto:2 ", "crypto:17 "), false)
            .is_none());
        assert!(callee
            .remote_sdp(&with_extra.replace("_32 ", "_80 "), false)
            .is_none());
    }

    #[test]
    fn invalid_key_parameters_media_scope_and_downgrades_fail_closed() {
        let security = AudioSecurity::outgoing(&SrtpMode::Required, true).unwrap();
        let valid = offer("1", 3);
        let key = STANDARD.encode([3u8; 30]);
        let attr = format!("a=crypto:1 {SUITE} inline:{key}\r\n");
        for invalid in [
            valid.replace("RTP/SAVP", "RTP/AVP"),
            valid.replace(&attr, ""),
            valid.replace(&attr, &attr.repeat(2)),
            valid.replace("_80 ", "_32 "),
            valid.replace("inline:", "uri:"),
            valid.replace(&key, &STANDARD.encode([4u8; 29])),
            valid.replace(&key, &"!".repeat(40)),
            valid.replace(&key, &format!("{key}|2^20")),
            valid.replace(&key, &format!("{key}|1:4")),
            valid.replace(&key, &format!("{key} UNENCRYPTED_SRTP")),
            valid.replace(&key, &format!("{key} UNAUTHENTICATED_SRTP")),
            valid.replace("m=audio", &format!("{attr}m=audio")),
            valid.replace("a=crypto:", "m=video 0 RTP/SAVP 100\r\na=crypto:"),
            format!("{valid}m=video 6000 RTP/AVP 100\r\n"),
            format!("{valid}m=audio 5002 RTP/AVP 8\r\n"),
            format!("{valid}k=clear:invalid\r\n"),
            offer("01", 3),
            offer("0", 3),
            offer("1234567890", 3),
        ] {
            assert!(security.remote_sdp(&invalid, false).is_none());
            assert!(security.remote_sdp(&invalid, true).is_none());
        }
    }

    fn pending_tls_invite(mode: SrtpMode) -> (SipEngine, std::net::SocketAddr) {
        let engine = SipEngine::without_transport_for_test();
        let (mut call, _) = pending_call(Instant::now());
        let flow = "[fd43:5458::1]:5061".parse().unwrap();
        call.audio_security = AudioSecurity::outgoing(&mode, true).unwrap();
        call.state = CallState::Dialing;
        call.connected_at = None;
        call.negotiated_remote_rtp_addr = None;
        call.remote_addr = Some(flow);
        let operation = call.local_invite.as_mut().unwrap();
        operation.purpose = LocalInvitePurpose::Initial;
        operation.attempt.identity.destination = flow;
        call.pending_local_hold = None;
        call.hold_transaction = None;
        engine.calls.write().insert(1, call);
        (engine, flow)
    }

    #[test]
    fn secure_audio_error_is_specific_to_an_initial_required_media_rejection() {
        for (mode, status, expected) in [
            (
                SrtpMode::Required,
                488,
                Some(CallMediaError::SecureAudioNegotiationFailed),
            ),
            (SrtpMode::Disabled, 488, None),
            (SrtpMode::Required, 486, None),
        ] {
            let (engine, flow) = pending_tls_invite(mode);
            let reply = response(status, 10, "sendrecv").replace("SIP/2.0/UDP", "SIP/2.0/TLS");
            engine.handle_invite_response(&reply, status, flow);
            let events = engine.poll_events();
            let event = events.last().unwrap();
            assert_eq!(event.state, "disconnected");
            assert_eq!(event.media_error, expected);
            assert_eq!(event.media_security, None);
        }
    }

    #[test]
    fn required_srtp_ignores_early_rtp_and_terminates_on_downgraded_final() {
        let (engine, flow) = pending_tls_invite(SrtpMode::Required);
        let packet =
            |status| response(status, 10, "sendrecv").replace("SIP/2.0/UDP", "SIP/2.0/TLS");
        engine.handle_invite_response(&packet(183), 183, flow);
        {
            let calls = engine.calls.read();
            assert_eq!(calls[&1].state, CallState::Ringing);
            assert!(calls[&1].negotiated_remote_rtp_addr.is_none());
            assert_eq!(calls[&1].media_security(), None);
        }
        engine.handle_invite_response(&response(200, 10, "sendrecv"), 200, flow);
        assert_eq!(engine.calls.read()[&1].state, CallState::Ringing);
        engine.handle_invite_response(&packet(200), 200, flow);
        let calls = engine.calls.read();
        assert_eq!(calls[&1].state, CallState::Disconnected);
        assert!(calls[&1].audio_security.local.is_none());
        assert_eq!(calls[&1].media_security(), None);
        assert_eq!(
            calls[&1].media_error,
            Some(CallMediaError::SecureAudioNegotiationFailed)
        );
        drop(calls);
        let (_, evidence, _) = engine.get_completed_call_history(1).unwrap();
        assert_eq!(evidence.end_reason, CallEndReason::MediaFailure);
    }

    #[test]
    fn rejected_hold_downgrade_keeps_the_established_srtp_context() {
        let engine = SipEngine::without_transport_for_test();
        let (mut call, mut result) = pending_call(Instant::now());
        let flow = "[fd43:5458::1]:5061".parse().unwrap();
        call.remote_addr = Some(flow);
        call.local_invite
            .as_mut()
            .unwrap()
            .attempt
            .identity
            .destination = flow;
        let (mut security, _) =
            AudioSecurity::incoming(&SrtpMode::Required, true, &offer("1", 3)).unwrap();
        security.installed = true;
        call.audio_security = security;
        engine.calls.write().insert(1, call);
        let reply = response(200, 10, "inactive").replace("SIP/2.0/UDP", "SIP/2.0/TLS");
        engine.handle_invite_response(&reply, 200, flow);
        assert!(result.try_recv().unwrap().is_err());
        let calls = engine.calls.read();
        let call = &calls[&1];
        assert_eq!(call.state, CallState::Connected);
        assert!(!call.local_hold);
        assert_eq!(call.media_error, None);
        assert_eq!(call.media_security(), Some(CallMediaSecurity::TlsSrtp));
        assert!(call
            .audio_security
            .remote_sdp(&offer("1", 3), false)
            .is_some());
    }

    #[test]
    fn tcp_reports_plain_rtp_and_never_negotiates_sdes() {
        let (mut call, _) = pending_call(Instant::now());
        let tcp = "[fd43:5443::1]:5060".parse().unwrap();
        let tls = crate::sip::wire::is_tls(tcp);
        call.remote_addr = Some(tcp);
        assert_eq!(call.media_security(), Some(CallMediaSecurity::TcpRtp));
        assert!(!call.srtp_active());
        assert!(AudioSecurity::outgoing(&SrtpMode::Required, tls).is_none());
        for mode in [SrtpMode::Required, SrtpMode::Disabled] {
            assert!(AudioSecurity::incoming(&mode, tls, &offer("1", 3)).is_none());
        }
    }

    #[test]
    fn negotiated_security_requires_establishment_and_successful_key_installation() {
        let (mut call, _) = pending_call(Instant::now());
        assert_eq!(call.media_security(), Some(CallMediaSecurity::UdpRtp));
        call.remote_addr = Some("[fd43:5458::1]:5061".parse().unwrap());
        assert_eq!(call.media_security(), Some(CallMediaSecurity::TlsRtp));
        call.audio_security = AudioSecurity::outgoing(&SrtpMode::Required, true).unwrap();
        assert_eq!(call.media_security(), None);
        let answer = call
            .audio_security
            .remote_sdp(&offer("1", 3), true)
            .unwrap();
        assert!(call.audio_security.accept_answer(answer, None).is_none());
        assert_eq!(call.media_security(), None);
        call.audio_security.installed = true;
        assert_eq!(call.media_security(), Some(CallMediaSecurity::TlsSrtp));
        call.state = CallState::OnHold;
        assert_eq!(call.media_security(), Some(CallMediaSecurity::TlsSrtp));
        call.remote_addr = Some("[fd43:5443::1]:5061".parse().unwrap());
        assert!(!call.srtp_active());
        assert_eq!(call.media_security(), None);
        call.disconnect(CallEndReason::MediaFailure, None);
        assert_eq!(call.media_security(), None);
        assert!(call.audio_security.remote.is_none());
    }
}
