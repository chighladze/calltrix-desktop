use std::sync::Arc;

use crate::models::CallState;
use crate::rtp::session::RtpSession;

use super::{types::SipCall, SipEngine};

impl SipCall {
    pub(super) fn owns_call_media(&self) -> bool {
        !matches!(self.state, CallState::Idle | CallState::Disconnected)
    }
}

impl SipEngine {
    /// Request a device change without holding the call registry while a
    /// control worker enumerates or opens platform audio devices.
    pub fn apply_audio_devices_to_active_calls(&self, input: &str, output: &str) {
        let sessions: Vec<Arc<RtpSession>> = self
            .calls
            .read()
            .values()
            .filter_map(|call| call.rtp_session.as_ref().map(Arc::clone))
            .collect();
        for session in sessions {
            session.update_audio_devices(Some(input), Some(output));
        }
    }

    pub fn apply_audio_levels_to_active_calls(
        &self,
        volume_output: f32,
        volume_input: f32,
        mic_amplification: bool,
    ) {
        let sessions: Vec<Arc<RtpSession>> = {
            let calls = self.calls.read();
            calls
                .values()
                .filter_map(|call| call.rtp_session.as_ref().map(Arc::clone))
                .collect()
        };

        for session in sessions {
            session.update_volume_levels(volume_output, volume_input, mic_amplification);
        }
    }

    /// Return the active RTP microphone level, including an exact zero while
    /// the user is silent. `None` means that no call currently owns the
    /// microphone capture path.
    pub fn get_active_mic_level(&self) -> Option<f32> {
        let calls = self.calls.read();
        for call in calls.values() {
            if let Some(rtp) = &call.rtp_session {
                return Some(rtp.get_mic_level());
            }
        }
        None
    }

    /// Whether a live SIP call owns or is about to own application audio.
    /// Ringing is included so immediate auto-answer cannot race the idle
    /// microphone monitor before its RTP session is installed.
    pub fn has_call_media_ownership(&self) -> bool {
        self.calls.read().values().any(SipCall::owns_call_media)
    }

    pub fn has_other_call_media_ownership(&self, call_id: u32) -> bool {
        self.calls
            .read()
            .values()
            .any(|call| call.call_id != call_id && call.owns_call_media())
    }

    pub fn get_speaker_level(&self) -> f32 {
        let calls = self.calls.read();
        for call in calls.values() {
            if let Some(rtp) = &call.rtp_session {
                return rtp.get_speaker_level();
            }
        }
        0.0
    }

    pub fn mute_call(&self, call_id: u32, muted: bool) -> Result<(), String> {
        let calls = self.calls.read();
        let call = calls
            .get(&call_id)
            .ok_or_else(|| format!("Call {call_id} not found"))?;
        if let Some(rtp) = &call.rtp_session {
            rtp.set_muted(muted);
        }
        Ok(())
    }

    pub fn set_call_output_muted(&self, call_id: u32, muted: bool) -> Result<(), String> {
        let calls = self.calls.read();
        let call = calls
            .get(&call_id)
            .ok_or_else(|| format!("Call {call_id} not found"))?;
        if let Some(rtp) = &call.rtp_session {
            rtp.set_output_muted(muted);
        }
        Ok(())
    }
}
