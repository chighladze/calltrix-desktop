use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use parking_lot::RwLock;
use tracing::{debug, info};

#[derive(Debug, Clone)]
pub struct VideoRtpSessionConfig {
    pub local_ip: String,
    pub remote_addr: Option<SocketAddr>,
    pub call_id: u32,
    pub codec: Option<String>,
    pub bitrate_kbps: u32,
    pub port_min: u16,
    pub port_max: u16,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub struct VideoRtpQualitySnapshot {
    pub local_port: u16,
    pub has_remote_addr: bool,
}

pub struct VideoRtpSession {
    pub local_port: u16,
    remote_addr: Arc<RwLock<Option<SocketAddr>>>,
    #[allow(dead_code)]
    codec: Option<String>,
    #[allow(dead_code)]
    bitrate_kbps: u32,
    running: Arc<AtomicBool>,
    _socket: Arc<UdpSocket>,
}

impl VideoRtpSession {
    pub fn start(config: VideoRtpSessionConfig) -> Result<Arc<Self>, String> {
        let socket = bind_udp(&config.local_ip, config.port_min, config.port_max)?;
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking: {e}"))?;

        let local_port = socket
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?
            .port();

        let session = Arc::new(Self {
            local_port,
            remote_addr: Arc::new(RwLock::new(config.remote_addr)),
            codec: config.codec,
            bitrate_kbps: config.bitrate_kbps,
            running: Arc::new(AtomicBool::new(true)),
            _socket: Arc::new(socket),
        });

        info!(
            "[RTP-VIDEO] Session started for call {} on port {}",
            config.call_id, local_port
        );

        Ok(session)
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub fn set_remote_addr(&self, addr: SocketAddr) {
        *self.remote_addr.write() = Some(addr);
        debug!("[RTP-VIDEO] Remote address updated: {}", addr);
    }

    #[allow(dead_code)]
    pub fn quality_snapshot(&self) -> VideoRtpQualitySnapshot {
        VideoRtpQualitySnapshot {
            local_port: self.local_port,
            has_remote_addr: self.remote_addr.read().is_some(),
        }
    }

    pub fn stop(&self) {
        if self.running.swap(false, Ordering::SeqCst) {
            info!("[RTP-VIDEO] Session stopped on port {}", self.local_port);
        }
    }
}

impl Drop for VideoRtpSession {
    fn drop(&mut self) {
        self.stop();
    }
}

fn bind_udp(_local_ip: &str, port_min: u16, port_max: u16) -> Result<UdpSocket, String> {
    if port_min == 0 && port_max == 0 {
        return UdpSocket::bind("0.0.0.0:0")
            .map_err(|e| format!("Could not bind UDP ephemeral port: {e}"));
    }

    let effective_min = if port_min == 0 { port_max } else { port_min };
    let effective_max = if port_max == 0 { port_min } else { port_max };

    for port in effective_min..=effective_max {
        if let Ok(socket) = UdpSocket::bind(("0.0.0.0", port)) {
            return Ok(socket);
        }
    }

    UdpSocket::bind("0.0.0.0:0").map_err(|e| {
        format!(
            "Could not bind UDP in range {}-{} and fallback ephemeral failed: {}",
            effective_min, effective_max, e
        )
    })
}
