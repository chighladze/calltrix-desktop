use std::net::SocketAddr;

use tracing::{info, warn};

use crate::models::AppSettings;
use crate::rtp::video_session::{VideoRtpSession, VideoRtpSessionConfig};

use super::types::SipCall;
use super::SipEngine;

impl SipEngine {
    pub(super) fn ensure_video_session(
        &self,
        call: &mut SipCall,
        settings: &AppSettings,
        remote_video_addr: Option<SocketAddr>,
    ) {
        let should_run = call.local_video_enabled && call.video_negotiated;

        if !should_run {
            if let Some(video) = call.video_rtp_session.take() {
                video.stop();
            }
            return;
        }

        if let Some(video) = &call.video_rtp_session {
            if let Some(addr) = remote_video_addr {
                video.set_remote_addr(addr);
            }
            return;
        }

        let video_cfg = VideoRtpSessionConfig {
            local_ip: self.contact_ip(),
            remote_addr: remote_video_addr,
            call_id: call.call_id,
            codec: call.negotiated_video_codec.clone(),
            bitrate_kbps: settings.video_bitrate,
            port_min: settings.rtp_port_min,
            port_max: settings.rtp_port_max,
        };

        match VideoRtpSession::start(video_cfg) {
            Ok(video_session) => {
                let local_port = video_session.local_port();
                call.video_rtp_session = Some(video_session);
                info!(
                    "[SIP] Video RTP session started for call {} on port {}",
                    call.call_id, local_port
                );
            }
            Err(err) => {
                warn!(
                    "[SIP] Failed to start video RTP for call {}: {}",
                    call.call_id, err
                );
                call.video_negotiated = false;
                call.negotiated_video_codec = None;
            }
        }
    }

    pub(super) fn stop_video_session(call: &mut SipCall) {
        if let Some(video) = call.video_rtp_session.take() {
            video.stop();
        }
    }
}
