use super::auth::{compute_digest_auth, md5_hex};
use super::invite_response::{
    decide_invite_success_media, invite_auth_retry_contract, InviteSuccessMediaDecision,
};
use super::parsing::{
    extract_auth_param, extract_display_name, extract_domain_from_uri, extract_header,
    extract_sdp_connection, extract_single_header, extract_tag_from_to, extract_uri_from_header,
    extract_user_from_uri_str,
};
use super::sdp::{
    answer_direction_is_compatible, build_sdp_ex, local_media_permissions_for_remote_direction,
    local_offer_direction, negotiate_incoming_audio_offer, negotiate_incoming_reinvite_audio_offer,
    parse_sdp_direction, parse_sdp_media, parse_sdp_media_with_preferences,
    should_advertise_telephone_event,
};
use super::transaction::build_invite_not_acceptable_response;
use super::transfer::{
    build_forward_uri, build_incoming_redirect_response, transfer_feature_code_digits,
    IncomingRedirectResponseParts,
};
use super::types::{
    claim_confirmed_dialog_termination, claim_ringing_state, classify_incoming_invite,
    complete_connecting_state, established_call_state, established_state_name,
    is_late_invite_response_for_disconnected_call, IncomingInviteDisposition,
};
use crate::models::{AppSettings, CallState, DtmfMethod};
use crate::rtp::codec::CodecType;

#[test]
fn late_invite_responses_do_not_resurrect_disconnected_calls() {
    assert!(is_late_invite_response_for_disconnected_call(
        &CallState::Disconnected,
        180
    ));
    assert!(is_late_invite_response_for_disconnected_call(
        &CallState::Disconnected,
        183
    ));
    assert!(is_late_invite_response_for_disconnected_call(
        &CallState::Disconnected,
        200
    ));
    assert!(is_late_invite_response_for_disconnected_call(
        &CallState::Disconnected,
        202
    ));
    assert!(!is_late_invite_response_for_disconnected_call(
        &CallState::Dialing,
        183
    ));
    assert!(!is_late_invite_response_for_disconnected_call(
        &CallState::Disconnected,
        480
    ));
}

#[test]
fn incoming_invite_identity_separates_retransmission_from_reinvite() {
    let classify = |from_tag: &str, to_tag: &str, cseq: u32| {
        classify_incoming_invite("remote", "local", 7, 9, from_tag, to_tag, cseq)
    };

    assert_eq!(
        classify("remote", "", 7),
        IncomingInviteDisposition::Retransmission
    );
    assert_eq!(
        classify("remote", "local", 9),
        IncomingInviteDisposition::Retransmission
    );
    assert_eq!(
        classify("remote", "local", 10),
        IncomingInviteDisposition::NewReinvite
    );
    for invalid in [
        classify("other", "local", 10),
        classify("remote", "other", 10),
        classify("remote", "", 10),
        classify("remote", "local", 8),
        classify_incoming_invite("remote", "local", 7, 7, "remote", "local", 7),
    ] {
        assert_eq!(invalid, IncomingInviteDisposition::InvalidDialog);
    }
}

#[test]
fn ringing_answer_claim_has_single_token_safe_completion() {
    let mut state = CallState::Ringing;
    assert!(claim_ringing_state(&mut state));
    assert_eq!(state, CallState::Connecting);
    assert!(!claim_ringing_state(&mut state));
    assert!(complete_connecting_state(&mut state, CallState::Connected));
    assert_eq!(state, CallState::Connected);
    assert!(!complete_connecting_state(
        &mut state,
        CallState::Disconnected
    ));

    let mut cancelled = CallState::Disconnected;
    assert!(!claim_ringing_state(&mut cancelled));
}

#[test]
fn confirmed_dialog_termination_is_claimed_only_once() {
    let mut sent = false;
    assert!(claim_confirmed_dialog_termination(&mut sent));
    assert!(sent);
    assert!(!claim_confirmed_dialog_termination(&mut sent));
}

#[test]
fn invite_auth_retry_preserves_frozen_target_tag_and_hold_direction() {
    let initial = invite_auth_retry_contract(
        "sip:200@pbx.example",
        "sip:200@pbx.example",
        "remote",
        false,
        None,
        false,
    );
    assert_eq!(initial.request_uri, "sip:200@pbx.example");
    assert_eq!(initial.to_header, "<sip:200@pbx.example>");
    assert_eq!(initial.direction, "sendrecv");

    let hold = invite_auth_retry_contract(
        "sip:200@198.51.100.20:5060;transport=udp",
        "sip:200@pbx.example",
        "remote",
        true,
        Some(true),
        true,
    );
    assert_eq!(hold.request_uri, "sip:200@198.51.100.20:5060;transport=udp");
    assert_eq!(hold.to_header, "<sip:200@pbx.example>;tag=remote");
    assert_eq!(hold.direction, "inactive");

    let resume = invite_auth_retry_contract(
        "sip:200@198.51.100.21:5060;transport=udp",
        "sip:200@pbx.example",
        "remote",
        true,
        Some(false),
        true,
    );
    assert_eq!(
        resume.request_uri,
        "sip:200@198.51.100.21:5060;transport=udp"
    );
    assert_eq!(resume.direction, "sendrecv");

    let video_while_locally_held = invite_auth_retry_contract(
        "sip:200@198.51.100.20:5060",
        "sip:200@pbx.example",
        "remote",
        true,
        None,
        true,
    );
    assert_eq!(video_while_locally_held.direction, "inactive");
}

#[test]
fn rfc3264_remote_direction_maps_to_independent_local_media_permissions() {
    let cases = [
        ("sendrecv", true, true, false),
        ("sendonly", false, true, true),
        ("recvonly", true, false, false),
        ("inactive", false, false, true),
    ];

    for (direction, tx_enabled, rx_enabled, remote_hold) in cases {
        let permissions =
            local_media_permissions_for_remote_direction(direction).expect("known direction");
        assert_eq!(permissions.tx_enabled, tx_enabled, "{direction} TX");
        assert_eq!(permissions.rx_enabled, rx_enabled, "{direction} RX");
        assert_eq!(
            permissions.remote_places_call_on_hold, remote_hold,
            "{direction} hold"
        );
    }
    assert!(local_media_permissions_for_remote_direction("invalid").is_none());
}

#[test]
fn established_state_merges_local_and_remote_hold_ownership() {
    assert_eq!(established_call_state(false, false), CallState::Connected);
    assert_eq!(established_state_name(false, false), "connected");
    for (local_hold, remote_hold) in [(true, false), (false, true), (true, true)] {
        assert_eq!(
            established_call_state(local_hold, remote_hold),
            CallState::OnHold
        );
        assert_eq!(established_state_name(local_hold, remote_hold), "onHold");
    }
}

#[test]
fn local_hold_offer_and_remote_answer_directions_are_rfc3264_compatible() {
    assert_eq!(local_offer_direction(false), "sendrecv");
    assert_eq!(local_offer_direction(true), "inactive");

    for answer in ["sendrecv", "sendonly", "recvonly", "inactive"] {
        assert!(answer_direction_is_compatible("sendrecv", answer));
    }
    assert!(answer_direction_is_compatible("sendonly", "recvonly"));
    assert!(answer_direction_is_compatible("sendonly", "inactive"));
    assert!(!answer_direction_is_compatible("sendonly", "sendrecv"));
    assert!(answer_direction_is_compatible("recvonly", "sendonly"));
    assert!(answer_direction_is_compatible("recvonly", "inactive"));
    assert!(!answer_direction_is_compatible("recvonly", "recvonly"));
    assert!(answer_direction_is_compatible("inactive", "inactive"));
    assert!(!answer_direction_is_compatible("inactive", "sendrecv"));
    assert!(!answer_direction_is_compatible("invalid", "sendrecv"));
}

#[test]
fn invite_200_media_decision_fails_closed_only_for_initial_dialog() {
    assert_eq!(
        decide_invite_success_media(false, true),
        InviteSuccessMediaDecision::ApplyNegotiatedMedia
    );
    assert_eq!(
        decide_invite_success_media(true, true),
        InviteSuccessMediaDecision::ApplyNegotiatedMedia
    );
    assert_eq!(
        decide_invite_success_media(true, false),
        InviteSuccessMediaDecision::RetainEstablishedMedia
    );
    assert_eq!(
        decide_invite_success_media(false, false),
        InviteSuccessMediaDecision::TerminateInitialDialog
    );
}

#[test]
fn unsupported_incoming_audio_uses_a_bodyless_488_response() {
    let response = build_invite_not_acceptable_response(
        "Via: SIP/2.0/UDP 198.51.100.7:5060;branch=z9hG4bK-test\r\n",
        "\"Caller\" <sip:100@198.51.100.7>;tag=remote",
        "\"Reception\" <sip:alias@pbx.example>",
        "local",
        "call-id",
        42,
    );

    assert!(response.starts_with("SIP/2.0 488 Not Acceptable Here\r\n"));
    assert!(response.contains("To: \"Reception\" <sip:alias@pbx.example>;tag=local\r\n"));
    assert!(response.contains("From: \"Caller\" <sip:100@198.51.100.7>;tag=remote\r\n"));
    assert!(response.contains("CSeq: 42 INVITE\r\n"));
    assert!(response.contains("Content-Length: 0\r\n\r\n"));
    assert!(!response.contains("Content-Type: application/sdp"));
}

#[test]
fn md5_hex_known_vectors() {
    assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
}

#[test]
fn digest_uses_only_unambiguous_parameters_and_ignores_names_in_quotes() {
    let digest =
        |header: &str| compute_digest_auth(header, "u", "p", "REGISTER", "sip:test.invalid");
    let valid =
        digest("Digest realm=\"İstanbul, nonce=label\", nonce = \"abc\", qop=\"auth,auth-int\"")
            .unwrap();
    assert!(valid.contains("nonce=\"abc\""));
    assert!(valid.contains("qop=auth,"));
    for invalid in [
        "Digest realm=\"r\", nonce=\"\"",
        "Digest realm=\"r\", nonce=\"abc\", Nonce=\"other\"",
        "Digest realm=\"r\", nonce=\"abc\", algorithm=MD5, algorithm=SHA-256",
        "Digest realm=\"r\", nonce=\"n\", opaque=\"bad\rvalue\"",
        "Digest realm=\"r\", nonce=\"n\", qop=\"auth",
        "Digest realm=\"r\", nonce=\"n\", qop=\"auth-int\", QOP=auth",
        "Digest realm=\"r, nonce=label\"",
    ] {
        assert!(digest(invalid).is_none());
    }
}

#[test]
fn digest_without_qop_matches_rfc2617_chain() {
    let www = "Digest realm=\"example.com\", nonce=\"abc123\"";
    let header =
        compute_digest_auth(www, "alice", "secret", "REGISTER", "sip:example.com").unwrap();

    let ha1 = md5_hex("alice:example.com:secret");
    let ha2 = md5_hex("REGISTER:sip:example.com");
    let expected = md5_hex(&format!("{ha1}:abc123:{ha2}"));

    assert!(header.contains(&format!("response=\"{expected}\"")));
    assert!(header.contains("username=\"alice\""));
    assert!(header.contains("realm=\"example.com\""));
    assert!(header.contains("nonce=\"abc123\""));
    assert!(header.contains("uri=\"sip:example.com\""));
    assert!(!header.contains("qop="));
    assert!(!header.contains("cnonce="));
}

#[test]
fn digest_with_qop_auth_includes_cnonce_and_nc() {
    let www = "Digest realm=\"r\", nonce=\"n\", qop=\"auth\"";
    let header = compute_digest_auth(www, "bob", "pw", "INVITE", "sip:bob@r").unwrap();
    assert!(header.contains("qop=auth"));
    assert!(header.contains("nc=00000001"));
    assert!(header.contains("cnonce=\""));
}

#[test]
fn digest_carries_opaque_when_offered() {
    let www = "Digest realm=\"r\", nonce=\"n\", opaque=\"xyz\"";
    let header = compute_digest_auth(www, "u", "p", "REGISTER", "sip:r").unwrap();
    assert!(header.contains("opaque=\"xyz\""));
}

#[test]
fn digest_returns_none_without_realm_or_nonce() {
    assert!(compute_digest_auth("Digest nonce=\"n\"", "u", "p", "REGISTER", "sip:r").is_none());
    assert!(compute_digest_auth("Digest realm=\"r\"", "u", "p", "REGISTER", "sip:r").is_none());
}

#[test]
fn digest_rejects_unsupported_algorithm_and_auth_int_only() {
    assert!(compute_digest_auth(
        "Digest realm=\"r\", nonce=\"n\", algorithm=SHA-256",
        "u",
        "p",
        "REGISTER",
        "sip:r"
    )
    .is_none());
    assert!(compute_digest_auth(
        "Digest realm=\"r\", nonce=\"n\", qop=\"auth-int\"",
        "u",
        "p",
        "REGISTER",
        "sip:r"
    )
    .is_none());
    assert!(compute_digest_auth(
        "Digest realm=\"r\", nonce=\"n\", qop=\"auth-int, auth\"",
        "u",
        "p",
        "REGISTER",
        "sip:r"
    )
    .is_some());
}

#[test]
fn header_parameters_preserve_unicode_values_and_ignore_embedded_dialog_tags() {
    let header = "Digest realm=\"İstanbul\", nonce=\"ø\"";
    assert_eq!(extract_auth_param(header, "nonce").as_deref(), Some("ø"));
    assert_eq!(
        extract_tag_from_to("\"Team;tag=display\" <sip:x@s.invalid;tag=uri>;TaG=actual"),
        "actual"
    );
    assert!(extract_tag_from_to("<sip:x@s.invalid;tag=uri>").is_empty());
    assert!(extract_tag_from_to("<sip:x@s.invalid>;tag=first;tag=second").is_empty());
}

#[test]
fn extract_auth_param_handles_quoted_and_unquoted() {
    let h = "Digest realm=\"example.com\", nonce=\"abc\", algorithm=MD5, qop=\"auth\"";
    assert_eq!(
        extract_auth_param(h, "realm").as_deref(),
        Some("example.com")
    );
    assert_eq!(extract_auth_param(h, "nonce").as_deref(), Some("abc"));
    assert_eq!(extract_auth_param(h, "algorithm").as_deref(), Some("MD5"));
    assert_eq!(extract_auth_param(h, "missing"), None);
}

#[test]
fn build_sdp_ex_emits_offered_codecs_and_direction() {
    let sdp = build_sdp_ex(
        &Default::default(),
        "192.0.2.1",
        40000,
        &[CodecType::PCMU, CodecType::PCMA],
        "sendrecv",
        111,
        222,
        true,
        None,
    );
    assert!(sdp.contains("o=calltrix 111 222 IN IP4 192.0.2.1"));
    assert!(sdp.contains("c=IN IP4 192.0.2.1"));
    assert!(sdp.contains("m=audio 40000 RTP/AVP 0 8 101"));
    assert!(sdp.contains("a=rtpmap:0 PCMU/8000"));
    assert!(sdp.contains("a=rtpmap:8 PCMA/8000"));
    assert!(sdp.contains("a=rtpmap:101 telephone-event/8000"));
    assert!(sdp.contains("a=sendrecv"));
}

#[test]
fn build_sdp_ex_omits_telephone_event_when_disabled() {
    let sdp = build_sdp_ex(
        &Default::default(),
        "10.0.0.1",
        5000,
        &[CodecType::PCMU],
        "sendonly",
        1,
        1,
        false,
        None,
    );
    assert!(!sdp.contains("telephone-event"));
    assert!(sdp.contains("m=audio 5000 RTP/AVP 0\r\n"));
}

#[test]
fn windows_alpha_never_advertises_unimplemented_rtp_dtmf() {
    for method in [
        DtmfMethod::Auto,
        DtmfMethod::SipInfo,
        DtmfMethod::Rfc2833,
        DtmfMethod::Inband,
    ] {
        let settings = AppSettings {
            dtmf_method: method,
            ..AppSettings::default()
        };
        assert!(!should_advertise_telephone_event(&settings));
    }
}

#[test]
fn sdp_session_version_increments_while_id_is_stable() {
    let initial = build_sdp_ex(
        &Default::default(),
        "192.0.2.1",
        40000,
        &[CodecType::PCMU],
        "sendrecv",
        555,
        1,
        true,
        None,
    );
    let on_hold = build_sdp_ex(
        &Default::default(),
        "192.0.2.1",
        40000,
        &[CodecType::PCMU],
        "inactive",
        555,
        2,
        true,
        None,
    );
    assert!(initial.contains("o=calltrix 555 1 IN IP4"));
    assert!(on_hold.contains("o=calltrix 555 2 IN IP4"));
    assert!(initial.contains("o=calltrix 555 "));
    assert!(on_hold.contains("o=calltrix 555 "));
}

const OFFER: &str = "v=0\r\n\
o=remote 1 1 IN IP4 198.51.100.7\r\n\
s=call\r\n\
c=IN IP4 198.51.100.7\r\n\
t=0 0\r\n\
m=audio 50001 RTP/AVP 8 0 101\r\n\
a=rtpmap:8 PCMA/8000\r\n\
a=rtpmap:0 PCMU/8000\r\n\
a=rtpmap:101 telephone-event/8000\r\n\
a=sendrecv\r\n";

#[test]
fn parse_sdp_media_returns_addr_and_codec() {
    let (addr, codec) = parse_sdp_media(OFFER, "198.51.100.7").unwrap();
    assert_eq!(addr.to_string(), "198.51.100.7:50001");
    assert_eq!(codec, CodecType::PCMU);
}

#[test]
fn parse_sdp_media_honors_preference_order() {
    let (_addr, codec) =
        parse_sdp_media_with_preferences(OFFER, "198.51.100.7", &[CodecType::PCMA], false).unwrap();
    assert_eq!(codec, CodecType::PCMA);
}

fn audio_offer(media: &str, attributes: &str) -> String {
    format!(
        "v=0\r\no=remote 1 1 IN IP4 198.51.100.7\r\ns=call\r\nt=0 0\r\nm=audio {media}\r\n{attributes}"
    )
}

#[test]
fn parse_sdp_media_accepts_static_g711_without_rtpmap() {
    let offer = audio_offer("50000 RTP/AVP 8 0", "a=sendrecv\r\n");
    let (_, codec) = parse_sdp_media_with_preferences(
        &offer,
        "198.51.100.7",
        &[CodecType::PCMA, CodecType::PCMU],
        false,
    )
    .unwrap();

    assert_eq!(codec, CodecType::PCMA);
}

#[test]
fn parse_sdp_media_rejects_unsupported_only_and_rejected_audio() {
    let opus_only = audio_offer(
        "50000 RTP/AVP 111",
        "a=rtpmap:111 opus/48000/2\r\na=ptime:20\r\n",
    );
    let rejected = audio_offer("0 RTP/AVP 0 8", "a=inactive\r\n");
    let unsupported_transport = audio_offer("50000 RTP/SAVP 8", "");

    for offer in [opus_only, rejected, unsupported_transport] {
        assert!(parse_sdp_media_with_preferences(
            &offer,
            "198.51.100.7",
            &[CodecType::PCMA, CodecType::PCMU],
            false,
        )
        .is_none());
    }
}

#[test]
fn parse_sdp_media_rejects_malformed_or_conflicting_rtpmap() {
    let malformed_attributes = [
        "a=rtpmap:8 PCMA\r\n",
        "a=rtpmap:8 PCMA/not-a-rate\r\n",
        "a=rtpmap:not-a-pt PCMA/8000\r\n",
        "a=rtpmap:8 PCMU/8000\r\n",
        "a=rtpmap:8 PCMA/8000\r\na=rtpmap:8 PCMA/8000\r\n",
        "a=rtpmap:111 opus/48000/2\r\n",
    ];

    for attributes in malformed_attributes {
        let offer = audio_offer("50000 RTP/AVP 8", attributes);
        assert!(parse_sdp_media_with_preferences(
            &offer,
            "198.51.100.7",
            &[CodecType::PCMA],
            false,
        )
        .is_none());
    }
}

#[test]
fn parse_sdp_media_scopes_connection_rtpmap_and_direction_to_audio() {
    let offer = "v=0\r\n\
o=remote 1 1 IN IP4 192.0.2.10\r\n\
s=call\r\n\
c=IN IP4 192.0.2.10\r\n\
t=0 0\r\n\
m=video 60000 RTP/AVP 8\r\n\
c=IN IP4 203.0.113.20\r\n\
a=rtpmap:8 H264/90000\r\n\
a=inactive\r\n\
m=audio 50000 RTP/AVP 0\r\n\
c=IN IP4 198.51.100.40\r\n\
a=sendonly\r\n\
m=application 61000 UDP/DTLS/SCTP webrtc-datachannel\r\n\
a=sendrecv\r\n";

    let (addr, codec) =
        parse_sdp_media_with_preferences(offer, "192.0.2.10", &[CodecType::PCMU], false).unwrap();

    assert_eq!(addr, "198.51.100.40:50000".parse().unwrap());
    assert_eq!(codec, CodecType::PCMU);
    assert_eq!(parse_sdp_direction(offer), Some("sendonly"));
}

#[test]
fn parse_sdp_media_does_not_reuse_another_media_connection_for_audio() {
    let offer = "v=0\r\n\
o=remote 1 1 IN IP4 192.0.2.10\r\n\
s=call\r\n\
t=0 0\r\n\
m=audio 50000 RTP/AVP 0\r\n\
m=video 60000 RTP/AVP 96\r\n\
c=IN IP4 203.0.113.20\r\n\
a=rtpmap:96 H264/90000\r\n";

    // Some legacy callers pass an SDP-wide extracted c= address as the
    // fallback. It is video-scoped here and therefore invalid for audio.
    assert!(
        parse_sdp_media_with_preferences(offer, "203.0.113.20", &[CodecType::PCMU], false,)
            .is_none()
    );
}

#[test]
fn parse_sdp_media_rejects_multiple_audio_sections() {
    let offer = "v=0\r\n\
o=remote 1 1 IN IP4 198.51.100.7\r\n\
s=call\r\n\
t=0 0\r\n\
m=audio 50000 RTP/AVP 0\r\n\
m=audio 50002 RTP/AVP 8\r\n";

    assert!(parse_sdp_media_with_preferences(
        offer,
        "198.51.100.7",
        &[CodecType::PCMA, CodecType::PCMU],
        false,
    )
    .is_none());
}

#[test]
fn parse_sdp_media_uses_local_preference_not_remote_payload_order() {
    let pcma_first = audio_offer("50000 RTP/AVP 8 0", "");
    let pcmu_first = audio_offer("50000 RTP/AVP 0 8", "");

    let (_, pcmu) = parse_sdp_media_with_preferences(
        &pcma_first,
        "198.51.100.7",
        &[CodecType::PCMU, CodecType::PCMA],
        false,
    )
    .unwrap();
    let (_, pcma) = parse_sdp_media_with_preferences(
        &pcmu_first,
        "198.51.100.7",
        &[CodecType::PCMA, CodecType::PCMU],
        false,
    )
    .unwrap();

    assert_eq!(pcmu, CodecType::PCMU);
    assert_eq!(pcma, CodecType::PCMA);
}

#[test]
fn parse_sdp_media_force_codec_requires_first_local_codec() {
    let pcmu_only = audio_offer("50000 RTP/AVP 0", "");
    let both = audio_offer("50000 RTP/AVP 0 8", "");
    let preferences = [CodecType::PCMA, CodecType::PCMU];

    assert!(
        parse_sdp_media_with_preferences(&pcmu_only, "198.51.100.7", &preferences, true,).is_none()
    );
    assert_eq!(
        parse_sdp_media_with_preferences(&pcmu_only, "198.51.100.7", &preferences, false,)
            .unwrap()
            .1,
        CodecType::PCMU
    );
    assert_eq!(
        parse_sdp_media_with_preferences(&both, "198.51.100.7", &preferences, true,)
            .unwrap()
            .1,
        CodecType::PCMA
    );
}

#[test]
fn invite_answer_is_limited_to_codecs_in_the_original_transaction_offer() {
    let pcmu_answer = audio_offer("50000 RTP/AVP 0", "a=ptime:20\r\n");
    assert!(parse_sdp_media_with_preferences(
        &pcmu_answer,
        "198.51.100.7",
        &[CodecType::PCMA],
        false,
    )
    .is_none());
    assert_eq!(
        parse_sdp_media_with_preferences(
            &pcmu_answer,
            "198.51.100.7",
            &[CodecType::PCMU, CodecType::PCMA],
            false,
        )
        .unwrap()
        .1,
        CodecType::PCMU
    );
}

#[test]
fn parse_sdp_media_accepts_absent_or_twenty_ms_packet_time() {
    for attribute in ["", "a=ptime:20\r\n"] {
        let offer = audio_offer("50000 RTP/AVP 8", attribute);
        assert!(parse_sdp_media_with_preferences(
            &offer,
            "198.51.100.7",
            &[CodecType::PCMA],
            false,
        )
        .is_some());
    }
}

#[test]
fn parse_sdp_media_rejects_unsupported_or_malformed_packet_times() {
    for attribute in [
        "a=ptime:0\r\n",
        "a=ptime:10\r\n",
        "a=ptime:15\r\n",
        "a=ptime:30\r\n",
        "a=ptime:40\r\n",
        "a=ptime:60\r\n",
        "a=ptime:not-a-number\r\n",
        "a=ptime:20 extra\r\n",
        "a=ptime:20\r\na=ptime:20\r\n",
    ] {
        let offer = audio_offer("50000 RTP/AVP 8", attribute);
        assert!(
            parse_sdp_media_with_preferences(&offer, "198.51.100.7", &[CodecType::PCMA], false,)
                .is_none(),
            "attribute={attribute:?}"
        );
    }
}

#[test]
fn parse_sdp_media_validates_maxptime_against_local_twenty_ms_frames() {
    for maxptime in [20, 30, 40, 60, 150, 1_000] {
        let offer = audio_offer("50000 RTP/AVP 0", &format!("a=maxptime:{maxptime}\r\n"));
        assert!(
            parse_sdp_media_with_preferences(&offer, "198.51.100.7", &[CodecType::PCMU], false,)
                .is_some(),
            "maxptime={maxptime}"
        );
    }

    for attributes in [
        "a=maxptime:0\r\n",
        "a=maxptime:10\r\n",
        "a=maxptime:15\r\n",
        "a=maxptime:1001\r\n",
        "a=maxptime:not-a-number\r\n",
        "a=ptime:40\r\na=maxptime:20\r\n",
        "a=maxptime:20\r\na=maxptime:20\r\n",
    ] {
        let offer = audio_offer("50000 RTP/AVP 0", attributes);
        assert!(
            parse_sdp_media_with_preferences(&offer, "198.51.100.7", &[CodecType::PCMU], false,)
                .is_none(),
            "attributes={attributes:?}"
        );
    }

    let normalized = audio_offer("50000 RTP/AVP 0", "a=ptime:20\r\na=maxptime:150\r\n");
    assert!(parse_sdp_media_with_preferences(
        &normalized,
        "198.51.100.7",
        &[CodecType::PCMU],
        false,
    )
    .is_some());
}

#[test]
fn incoming_reinvite_negotiation_uses_strict_codec_ptime_and_direction() {
    let offer = "v=0\r\n\
o=remote 1 2 IN IP4 198.51.100.7\r\n\
s=call\r\n\
c=IN IP4 198.51.100.8\r\n\
t=0 0\r\n\
m=audio 50002 RTP/AVP 8\r\n\
a=rtpmap:8 PCMA/8000\r\n\
a=ptime:20\r\n\
a=sendonly\r\n";
    let negotiated =
        negotiate_incoming_audio_offer(offer, "198.51.100.7", &[CodecType::PCMA], false).unwrap();
    assert_eq!(
        negotiated.remote_addr,
        "198.51.100.8:50002".parse().unwrap()
    );
    assert_eq!(negotiated.codec, CodecType::PCMA);
    assert_eq!(negotiated.remote_direction, "sendonly");
    assert_eq!(negotiated.answer_direction, "recvonly");
    assert!(
        negotiated
            .local_media_permissions
            .remote_places_call_on_hold
    );

    let unsupported_ptime = offer.replace("a=ptime:20", "a=ptime:30");
    assert!(negotiate_incoming_audio_offer(
        &unsupported_ptime,
        "198.51.100.7",
        &[CodecType::PCMA],
        false,
    )
    .is_none());
}

#[test]
fn established_legacy_null_connection_hold_retains_negotiated_endpoint() {
    let existing = "198.51.100.40:42000".parse().unwrap();
    let hold = "v=0\r\n\
o=remote 1 3 IN IP4 198.51.100.7\r\n\
s=call\r\n\
c=IN IP4 0.0.0.0\r\n\
t=0 0\r\n\
m=audio 50002 RTP/AVP 0\r\n\
a=rtpmap:0 PCMU/8000\r\n\
a=ptime:20\r\n\
a=inactive\r\n";

    let negotiated = negotiate_incoming_reinvite_audio_offer(
        hold,
        "0.0.0.0",
        existing,
        &[CodecType::PCMU],
        false,
    )
    .unwrap();
    assert_eq!(negotiated.remote_addr, existing);
    assert_eq!(negotiated.codec, CodecType::PCMU);
    assert_eq!(negotiated.answer_direction, "inactive");
    assert!(
        negotiated
            .local_media_permissions
            .remote_places_call_on_hold
    );

    let not_hold = hold.replace("a=inactive", "a=sendrecv");
    assert!(negotiate_incoming_reinvite_audio_offer(
        &not_hold,
        "0.0.0.0",
        existing,
        &[CodecType::PCMU],
        false,
    )
    .is_none());
}

#[test]
fn parse_sdp_media_ignores_valid_telephone_event_but_never_selects_it() {
    let with_audio = audio_offer(
        "50000 RTP/AVP 101 8",
        "a=rtpmap:101 telephone-event/8000\r\na=fmtp:101 0-16\r\n",
    );
    let telephone_only = audio_offer("50000 RTP/AVP 101", "a=rtpmap:101 telephone-event/8000\r\n");

    assert_eq!(
        parse_sdp_media_with_preferences(&with_audio, "198.51.100.7", &[CodecType::PCMA], false,)
            .unwrap()
            .1,
        CodecType::PCMA
    );
    assert!(parse_sdp_media_with_preferences(
        &telephone_only,
        "198.51.100.7",
        &[CodecType::PCMA, CodecType::PCMU],
        false,
    )
    .is_none());
}

#[test]
fn parse_sdp_media_rejects_dynamic_g711_payload_mapping() {
    let dynamic_pcma = audio_offer(
        "50000 RTP/AVP 96",
        "a=rtpmap:96 PCMA/8000\r\na=ptime:20\r\n",
    );

    assert!(parse_sdp_media_with_preferences(
        &dynamic_pcma,
        "198.51.100.7",
        &[CodecType::PCMA],
        false,
    )
    .is_none());
}

#[test]
fn parse_sdp_media_rejects_empty_remote_ip() {
    assert!(parse_sdp_media(OFFER, "").is_none());
    assert!(parse_sdp_media(OFFER, "0.0.0.0").is_none());
}

#[test]
fn parse_sdp_direction_reads_attribute() {
    assert_eq!(parse_sdp_direction(OFFER), Some("sendrecv"));
    assert_eq!(parse_sdp_direction("a=sendonly\r\n"), Some("sendonly"));
    assert_eq!(parse_sdp_direction("a=recvonly\r\n"), Some("recvonly"));
    assert_eq!(parse_sdp_direction("a=inactive\r\n"), Some("inactive"));
    assert_eq!(parse_sdp_direction("v=0\r\n"), None);
}

#[test]
fn extract_sdp_connection_prefers_media_level() {
    let sdp = "c=IN IP4 192.0.2.1\r\nm=audio 5000 RTP/AVP 0\r\nc=IN IP4 203.0.113.9\r\n";
    assert_eq!(extract_sdp_connection(sdp), "203.0.113.9");
}

const MSG: &str = "INVITE sip:bob@example.com SIP/2.0\r\n\
Via: SIP/2.0/UDP 192.0.2.1:5060;branch=z9hG4bK1\r\n\
From: \"Alice\" <sip:alice@example.com>;tag=abc123\r\n\
To: <sip:bob@example.com>\r\n\
Call-ID: call-1@host\r\n\
\r\n";

#[test]
fn extract_header_supports_full_names() {
    assert_eq!(
        extract_header(MSG, "Call-ID").map(|h| h.trim().to_string()),
        Some("call-1@host".to_string())
    );
    assert!(extract_header(MSG, "From").unwrap().contains("tag=abc123"));
}

#[test]
fn header_extraction_never_reads_body_lines() {
    let body_smuggling = "MESSAGE sip:bob@example.com SIP/2.0\r\n\
From: <sip:alice@example.com>;tag=one\r\n\
Content-Length: 24\r\n\r\n\
To: <sip:bob@example.com>";

    assert!(extract_header(body_smuggling, "To").is_none());
    assert!(extract_single_header(body_smuggling, "To").is_none());
}

#[test]
fn singleton_header_rejects_duplicate_long_or_compact_forms() {
    let duplicate = "MESSAGE sip:bob@example.com SIP/2.0\r\n\
To: <sip:bob@example.com>\r\n\
t: <sip:other@example.com>\r\n\
Content-Length: 0\r\n\r\n";

    assert!(extract_single_header(duplicate, "To").is_none());
    assert_eq!(extract_single_header(MSG, "Call-ID"), Some("call-1@host"));
}

#[test]
fn singleton_dialog_tag_and_top_via_ignore_quoted_and_uri_parameters() {
    use super::parsing::{extract_param, validated_tag};
    assert_eq!(
        validated_tag("\"Name;tag=foo\" <sip:x@y;tag=uri>;other=\";tag=bar\""),
        Ok(None)
    );
    assert_eq!(
        validated_tag("sip:x@y;tag = Valid-token;other=\";tag=bar\""),
        Ok(Some("Valid-token".into()))
    );
    for value in [
        "<sip:x@y>;tag",
        "<sip:x@y>;tag=\"x\"",
        "<sip:x@y>;tag=1;tag",
        "<sip:x@y>;tag=a;TAG=b",
        "<sip:x@y;tag=1",
    ] {
        assert!(validated_tag(value).is_err());
    }
    assert_eq!(
        extract_param(
            "SIP/2.0/UDP a;branch=z9hG4bK-a, SIP/2.0/UDP b;branch=z9hG4bK-b",
            "branch"
        )
        .as_deref(),
        Some("z9hG4bK-a")
    );
    assert!(extract_param("SIP/2.0/UDP a, SIP/2.0/UDP b;branch=z9hG4bK-b", "branch").is_none());
}

#[test]
fn extract_tag_from_to_reads_tag() {
    let from = "\"Alice\" <sip:alice@example.com>;tag=abc123";
    assert_eq!(extract_tag_from_to(from), "abc123");
    assert_eq!(extract_tag_from_to("<sip:x@y>"), "");
}

#[test]
fn extract_uri_and_user_and_domain() {
    let from = "\"Alice\" <sip:alice@example.com>;tag=abc123";
    let uri = extract_uri_from_header(from).unwrap();
    assert_eq!(uri, "sip:alice@example.com");
    assert_eq!(extract_user_from_uri_str(&uri), "alice");
    assert_eq!(extract_domain_from_uri(&uri), "example.com");
}

#[test]
fn extract_domain_handles_port_and_params() {
    assert_eq!(
        extract_domain_from_uri("sip:bob@host.example:5060"),
        "host.example"
    );
    assert_eq!(
        extract_domain_from_uri("sips:host.example;transport=tls"),
        "host.example"
    );
}

#[test]
fn extract_display_name_unquotes() {
    assert_eq!(
        extract_display_name("\"Alice\" <sip:alice@example.com>"),
        "Alice"
    );
    assert_eq!(extract_display_name("<sip:bob@example.com>"), "");
}

#[test]
fn build_forward_uri_adds_domain_when_missing() {
    assert_eq!(
        build_forward_uri("2002", "example.com"),
        "sip:2002@example.com"
    );
    assert_eq!(
        build_forward_uri("bob@other.example", "example.com"),
        "sip:bob@other.example"
    );
}

#[test]
fn incoming_redirect_response_uses_302_contact_target() {
    let forward_uri = build_forward_uri("#200", "pbx.example");
    let response = build_incoming_redirect_response(IncomingRedirectResponseParts {
        incoming_via: "Via: SIP/2.0/UDP 192.0.2.10:5060;branch=z9hG4bK\r\n",
        from_hdr: "<sip:12025550106@pbx.example>;tag=remote",
        local_user: "1001",
        local_domain: "pbx.example",
        local_tag: "local",
        call_id_h: "call-1",
        invite_cseq: 7,
        forward_uri: &forward_uri,
    });

    assert!(response.starts_with("SIP/2.0 302 Moved Temporarily\r\n"));
    assert!(response.contains("Contact: <sip:#200@pbx.example>\r\n"));
    assert!(response.contains("CSeq: 7 INVITE\r\n"));
    assert!(response.ends_with("Content-Length: 0\r\n\r\n"));
}

#[test]
fn transfer_feature_code_digits_use_direct_feature_code_targets() {
    let settings = AppSettings::default();

    assert_eq!(
        transfer_feature_code_digits("#200", false, &settings).as_deref(),
        Some("#200")
    );
    assert_eq!(
        transfer_feature_code_digits("*2200", false, &settings).as_deref(),
        Some("*2200")
    );
    assert_eq!(
        transfer_feature_code_digits("200", false, &settings).as_deref(),
        None
    );
}

#[test]
fn transfer_feature_code_digits_use_configured_prefixes() {
    let mut settings = AppSettings {
        enable_feature_code_blind_transfer: true,
        feature_code_blind_transfer: "#".to_string(),
        enable_feature_code_attended_transfer: true,
        feature_code_attended_transfer: "*2".to_string(),
        ..Default::default()
    };

    assert_eq!(
        transfer_feature_code_digits("200", false, &settings).as_deref(),
        Some("#200")
    );
    assert_eq!(
        transfer_feature_code_digits("200@pbx.example", false, &settings).as_deref(),
        Some("#200")
    );
    assert_eq!(
        transfer_feature_code_digits("#200", false, &settings).as_deref(),
        Some("#200")
    );
    assert_eq!(
        transfer_feature_code_digits("400", true, &settings).as_deref(),
        Some("*2400")
    );

    settings.enable_feature_code_blind_transfer = false;
    assert_eq!(
        transfer_feature_code_digits("200", false, &settings).as_deref(),
        None
    );
}
