use crate::models::{
    AppSettings, AutoAnswerMode, CallForwardingMode, DEFAULT_ANSWER_HOTKEY, DEFAULT_AUDIO_CODECS,
    DEFAULT_MICROPHONE_VOLUME,
};

const LEGACY_DEFAULT_AUDIO_CODECS: &str = "PCMU,PCMA";
const DEFAULT_AUDIO_VOLUME: f32 = 1.0;
const LEGACY_PERCENTAGE_THRESHOLD: f32 = 2.0;
const MAX_PERSISTED_AUDIO_VOLUME: f32 = 1.0;

pub(super) fn normalize_app_settings(mut settings: AppSettings) -> (AppSettings, bool) {
    let mut changed = false;

    if settings
        .audio_codecs
        .trim()
        .eq_ignore_ascii_case(LEGACY_DEFAULT_AUDIO_CODECS)
    {
        settings.audio_codecs = DEFAULT_AUDIO_CODECS.to_string();
        changed = true;
    }

    changed |= normalize_persisted_volume(&mut settings.volume_ring, DEFAULT_AUDIO_VOLUME);
    changed |= normalize_persisted_volume(&mut settings.volume_output, DEFAULT_AUDIO_VOLUME);
    changed |= normalize_persisted_volume(&mut settings.volume_input, DEFAULT_MICROPHONE_VOLUME);
    changed |= normalize_answer_hotkey(&mut settings.answer_hotkey);
    changed |= disable_unsupported_windows_alpha_network_settings(&mut settings);
    if settings.call_forwarding != CallForwardingMode::No || !settings.forwarding_number.is_empty()
    {
        settings.call_forwarding = CallForwardingMode::No;
        settings.forwarding_number.clear();
        changed = true;
    }
    if settings.auto_answer != AutoAnswerMode::Off {
        settings.auto_answer = AutoAnswerMode::Off;
        changed = true;
    }
    if settings.send_crash_report {
        settings.send_crash_report = false;
        changed = true;
    }

    (settings, changed)
}

fn disable_unsupported_windows_alpha_network_settings(settings: &mut AppSettings) -> bool {
    let changed = settings.enable_stun || !settings.stun_server.is_empty() || settings.enable_srtp;
    settings.enable_stun = false;
    settings.stun_server.clear();
    settings.enable_srtp = false;
    changed
}

fn normalize_answer_hotkey(value: &mut String) -> bool {
    let original = std::mem::take(value);
    let candidate = original.trim().to_ascii_uppercase();
    let normalized = if matches!(
        candidate.as_str(),
        "F1" | "F2" | "F3" | "F4" | "F5" | "F6" | "F7" | "F8" | "F9" | "F10" | "F11" | "F12"
    ) {
        candidate
    } else {
        DEFAULT_ANSWER_HOTKEY.to_string()
    };
    let changed = original != normalized;
    *value = normalized;
    changed
}

/// Older/imported profiles can contain UI percentages (for example `70`)
/// instead of the persisted 0.0..=1.0 scale. Normalize once at the settings
/// boundary so runtime audio and every UI surface observe the same value.
fn normalize_persisted_volume(value: &mut f32, fallback: f32) -> bool {
    let original = *value;
    let normalized = if !original.is_finite() {
        fallback
    } else {
        let scaled = if original > LEGACY_PERCENTAGE_THRESHOLD {
            original / 100.0
        } else {
            original
        };
        scaled.clamp(0.0, MAX_PERSISTED_AUDIO_VOLUME)
    };

    *value = normalized;
    original.to_bits() != normalized.to_bits()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_percentage_volumes_are_normalized_once() {
        let settings = AppSettings {
            volume_ring: 100.0,
            volume_output: 80.0,
            volume_input: 70.0,
            ..AppSettings::default()
        };

        let (normalized, changed) = normalize_app_settings(settings);

        assert!(changed);
        assert_eq!(normalized.volume_ring, 1.0);
        assert_eq!(normalized.volume_output, 0.8);
        assert_eq!(normalized.volume_input, 0.7);
    }

    #[test]
    fn explicit_normalized_microphone_value_and_boost_are_preserved() {
        let settings = AppSettings {
            volume_input: 0.93,
            mic_amplification: true,
            ..AppSettings::default()
        };

        let (normalized, changed) = normalize_app_settings(settings);

        assert!(!changed);
        assert_eq!(normalized.volume_input, 0.93);
        assert!(normalized.mic_amplification);
    }

    #[test]
    fn persisted_volume_is_bounded_to_the_ui_contract() {
        let settings = AppSettings {
            volume_output: 1.5,
            volume_input: 2.0,
            ..AppSettings::default()
        };

        let (normalized, changed) = normalize_app_settings(settings);

        assert!(changed);
        assert_eq!(normalized.volume_output, 1.0);
        assert_eq!(normalized.volume_input, 1.0);
    }

    #[test]
    fn codec_and_volume_migrations_apply_in_the_same_pass() {
        let settings = AppSettings {
            audio_codecs: LEGACY_DEFAULT_AUDIO_CODECS.to_string(),
            volume_input: 70.0,
            ..AppSettings::default()
        };

        let (normalized, changed) = normalize_app_settings(settings);

        assert!(changed);
        assert_eq!(normalized.audio_codecs, DEFAULT_AUDIO_CODECS);
        assert_eq!(normalized.volume_input, 0.7);
    }

    #[test]
    fn answer_hotkey_is_trimmed_and_uppercased() {
        let settings = AppSettings {
            answer_hotkey: "  f12\t".to_string(),
            volume_input: 0.83,
            ..AppSettings::default()
        };

        let (normalized, changed) = normalize_app_settings(settings);

        assert!(changed);
        assert_eq!(normalized.answer_hotkey, "F12");
        assert_eq!(normalized.volume_input, 0.83);
    }

    #[test]
    fn invalid_or_empty_answer_hotkey_resets_to_f2() {
        for invalid in ["", " ", "F0", "F13", "F01", "Enter", "Ctrl+F2"] {
            let settings = AppSettings {
                answer_hotkey: invalid.to_string(),
                audio_codecs: "PCMA".to_string(),
                ..AppSettings::default()
            };

            let (normalized, changed) = normalize_app_settings(settings);

            assert!(changed, "{invalid:?} should be normalized");
            assert_eq!(normalized.answer_hotkey, DEFAULT_ANSWER_HOTKEY);
            assert_eq!(normalized.audio_codecs, "PCMA");
        }
    }

    #[test]
    fn legacy_global_stun_srtp_and_crash_upload_are_disabled() {
        let settings = AppSettings {
            enable_stun: true,
            stun_server: "stun.example:19302".to_string(),
            enable_srtp: true,
            send_crash_report: true,
            call_forwarding: CallForwardingMode::Always,
            forwarding_number: "200".to_string(),
            auto_answer: AutoAnswerMode::Always,
            ..AppSettings::default()
        };

        let (normalized, changed) = normalize_app_settings(settings);

        assert!(changed);
        assert!(!normalized.enable_stun);
        assert!(normalized.stun_server.is_empty());
        assert!(!normalized.enable_srtp);
        assert!(!normalized.send_crash_report);
        assert_eq!(normalized.call_forwarding, CallForwardingMode::No);
        assert!(normalized.forwarding_number.is_empty());
        assert_eq!(normalized.auto_answer, AutoAnswerMode::Off);
    }
}
