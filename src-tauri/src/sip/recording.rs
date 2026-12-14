use std::sync::Arc;

use tracing::info;

use crate::models::RecordingFormat;
use crate::recording::CallRecording;

use super::SipEngine;

impl SipEngine {
    pub fn start_recording(
        &self,
        call_id: u32,
        recording_path: &str,
        recording_format: RecordingFormat,
    ) -> Result<String, String> {
        crate::capabilities::ensure_local_recording_available()?;
        let mut calls = self.calls.write();
        let call = calls
            .get_mut(&call_id)
            .ok_or_else(|| format!("Call {call_id} not found"))?;

        if call.recording.is_some() {
            return Err("Call is already being recorded".to_string());
        }

        let base_dir = std::path::Path::new(recording_path);
        let rec = CallRecording::start(base_dir, call_id, &call.remote_number, recording_format)?;
        let file_path = rec.file_path().to_string_lossy().to_string();

        if let Some(rtp) = &call.rtp_session {
            rtp.set_recording(Arc::clone(&rec));
        }

        call.recording = Some(rec);
        info!("[SIP] Recording started for call {call_id}");
        Ok(file_path)
    }

    pub fn stop_recording(&self, call_id: u32) -> Result<(), String> {
        let mut calls = self.calls.write();
        let call = calls
            .get_mut(&call_id)
            .ok_or_else(|| format!("Call {call_id} not found"))?;

        if let Some(rec) = call.recording.take() {
            rec.stop();
            if let Some(rtp) = &call.rtp_session {
                rtp.clear_recording();
            }
            info!("[SIP] Recording stopped for call {call_id}");
        }
        Ok(())
    }
}
