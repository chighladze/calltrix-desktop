//! One IPv4 UDP endpoint and bounded TCP and authenticated TLS flows.
//!
//! A stream dialog never looks up "the currently selected account" to send.
//! Internal addresses have a unique generation in the IP part because
//! existing transaction and dialog checks permit UDP source-port changes.
//! These tokens are never passed to an OS socket or serialized on the wire.

mod framing;
#[cfg(test)]
pub(super) mod tests;

use std::collections::HashMap;
use std::future::poll_fn;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use rustls_platform_verifier::BuilderVerifierExt;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{mpsc, oneshot, watch, OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;
use tokio_rustls::rustls::{self, pki_types::ServerName, ClientConfig};
use tokio_rustls::TlsConnector;
use zeroize::Zeroizing;

const MAX_FLOWS: usize = 8;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const FRAME_TIMEOUT: Duration = Duration::from_secs(10);
const QUEUED_WRITES: usize = 32;
const QUEUED_EVENTS: usize = 64;
type Packet = Zeroizing<Vec<u8>>;

pub(super) enum WireEvent {
    Packet(usize, SocketAddr),
    Closed(SocketAddr),
}

enum StreamEvent {
    Message(SocketAddr, Packet),
    Closed(SocketAddr),
}

struct Flow {
    local: SocketAddr,
    writes: mpsc::Sender<Packet>,
    // Dropping this sender cancels pending reads, writes and event dispatch.
    _cancel: oneshot::Sender<()>,
}

#[derive(Default)]
struct Registry {
    generation: u64,
    flows: HashMap<SocketAddr, Flow>,
}

pub(super) struct SipSocket {
    udp: UdpSocket,
    registry: Mutex<Registry>,
    slots: Arc<Semaphore>,
    stopping: watch::Sender<bool>,
    events: mpsc::Sender<StreamEvent>,
    incoming: Mutex<mpsc::Receiver<StreamEvent>>,
    #[cfg(test)]
    test_config: Mutex<Option<Arc<ClientConfig>>>,
}

impl From<UdpSocket> for SipSocket {
    fn from(udp: UdpSocket) -> Self {
        let (events, incoming) = mpsc::channel(QUEUED_EVENTS);
        Self {
            udp,
            registry: Mutex::default(),
            slots: Arc::new(Semaphore::new(MAX_FLOWS)),
            stopping: watch::channel(false).0,
            events,
            incoming: Mutex::new(incoming),
            #[cfg(test)]
            test_config: Mutex::default(),
        }
    }
}

// Stream identities hold a protocol prefix, generation and real IPv4 address.
// TCP and TLS must never share identities even for the same destination.
const TLS_PREFIX: u32 = 0xfd43_5458;
const TCP_PREFIX: u32 = 0xfd43_5443;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Tcp,
    Tls,
}

impl StreamKind {
    fn flow_token(self, peer: SocketAddrV4, generation: u64) -> SocketAddr {
        let prefix = match self {
            Self::Tls => TLS_PREFIX,
            Self::Tcp => TCP_PREFIX,
        };
        let token = (u128::from(prefix) << 96)
            | (u128::from(generation) << 32)
            | u128::from(u32::from(*peer.ip()));
        SocketAddr::new(Ipv6Addr::from(token).into(), peer.port())
    }

    fn from_token(address: SocketAddr) -> Option<Self> {
        let IpAddr::V6(ip) = address.ip() else {
            return None;
        };
        match (u128::from(ip) >> 96) as u32 {
            TLS_PREFIX => Some(Self::Tls),
            TCP_PREFIX => Some(Self::Tcp),
            _ => None,
        }
    }

    fn via(self) -> &'static str {
        match self {
            Self::Tls => "SIP/2.0/TLS",
            Self::Tcp => "SIP/2.0/TCP",
        }
    }
}

pub(super) fn via_protocol(address: SocketAddr) -> &'static str {
    if address.is_ipv4() {
        "SIP/2.0/UDP"
    } else {
        StreamKind::from_token(address).map_or("", StreamKind::via)
    }
}

// RFC 3261 §18.1.1 when no path MTU is known. Apply to the complete
// serialized request for mixed mode only, before pinning a transaction.
pub(super) fn uses_tcp_for_size(bytes: usize) -> bool {
    bytes > 1300
}

pub(super) fn is_tcp(address: SocketAddr) -> bool {
    StreamKind::from_token(address) == Some(StreamKind::Tcp)
}

pub(super) fn is_tls(address: SocketAddr) -> bool {
    StreamKind::from_token(address) == Some(StreamKind::Tls)
}

pub(super) fn is_stream(address: SocketAddr) -> bool {
    // Every IPv6 destination is excluded from UDP, even an unknown token.
    address.is_ipv6()
}

pub(super) fn matches_peer(expected: SocketAddr, source: SocketAddr) -> bool {
    expected == source || (!is_stream(expected) && expected.ip() == source.ip())
}

pub(super) fn physical_peer(address: SocketAddr) -> SocketAddr {
    match address.ip() {
        IpAddr::V6(ip) => {
            SocketAddr::new(Ipv4Addr::from(u128::from(ip) as u32).into(), address.port())
        }
        IpAddr::V4(_) => address,
    }
}

fn disconnected() -> io::Error {
    io::ErrorKind::NotConnected.into()
}

impl SipSocket {
    pub(super) fn local_addr(&self) -> io::Result<SocketAddr> {
        self.udp.local_addr()
    }

    #[cfg(test)]
    pub(super) async fn writable(&self) -> io::Result<()> {
        self.udp.writable().await
    }

    pub(super) fn local_stream_addr(&self, token: SocketAddr) -> Option<SocketAddr> {
        self.registry
            .lock()
            .flows
            .get(&token)
            .map(|flow| flow.local)
    }

    pub(super) fn stream_flows(&self) -> Vec<SocketAddr> {
        self.registry.lock().flows.keys().copied().collect()
    }

    pub(super) fn close_stream(&self, token: SocketAddr) {
        self.registry.lock().flows.remove(&token);
    }

    pub(super) fn shutdown(&self) {
        self.stopping.send_replace(true);
        self.slots.close();
        self.registry.lock().flows.clear();
    }

    #[cfg(test)]
    pub(super) fn set_test_client_config(&self, config: Arc<ClientConfig>) {
        *self.test_config.lock() = Some(config);
    }

    pub(super) async fn connect_tls(
        &self,
        server: &str,
        peer: SocketAddr,
    ) -> Result<SocketAddr, String> {
        #[cfg(test)]
        let test_config = self.test_config.lock().clone();
        #[cfg(test)]
        if let Some(config) = test_config {
            return self.connect_tls_with_config(server, peer, config).await;
        }
        let config =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .and_then(|builder| builder.with_platform_verifier())
                .map_err(|_| "TLS certificate verification is unavailable")?
                .with_no_client_auth();
        self.connect_tls_with_config(server, peer, Arc::new(config))
            .await
    }

    // The only production caller uses the platform verifier above.
    async fn connect_tls_with_config(
        &self,
        server: &str,
        peer: SocketAddr,
        config: Arc<ClientConfig>,
    ) -> Result<SocketAddr, String> {
        let name = ServerName::try_from(server.to_owned())
            .map_err(|_| "Invalid TLS certificate server name")?;
        self.connect_stream(peer, Some((name, config))).await
    }

    pub(super) async fn connect_tcp(&self, peer: SocketAddr) -> Result<SocketAddr, String> {
        self.connect_stream(peer, None).await
    }

    async fn connect_stream(
        &self,
        peer: SocketAddr,
        tls: Option<(ServerName<'static>, Arc<ClientConfig>)>,
    ) -> Result<SocketAddr, String> {
        let SocketAddr::V4(peer) = peer else {
            return Err("SIP streams require an IPv4 server".into());
        };
        let permit = Arc::clone(&self.slots)
            .try_acquire_owned()
            .map_err(|_| "No SIP connection slot available")?;
        let mut stopping = self.stopping.subscribe();
        let connect = async {
            let stream = TcpStream::connect(peer)
                .await
                .map_err(|_| "Cannot connect to the SIP server. Check the server and port.")?;
            stream
                .set_nodelay(true)
                .map_err(|_| "Cannot configure SIP connection")?;
            let local = stream
                .local_addr()
                .map_err(|_| "Cannot determine SIP local address")?;
            let Some((name, config)) = tls else {
                return self.start_stream(StreamKind::Tcp, peer, local, stream, permit);
            };
            let tls = TlsConnector::from(config).connect(name, stream).await.map_err(|error| {
                if error.kind() == io::ErrorKind::InvalidData {
                    "TLS verification failed. Check the server name, certificate and trust chain."
                } else {
                    "TLS handshake failed. Check the server and TLS port."
                }
            })?;
            self.start_stream(StreamKind::Tls, peer, local, tls, permit)
        };
        tokio::select! {
            biased;
            _ = stopping.wait_for(|value| *value) => Err("SIP engine has stopped".into()),
            result = timeout(CONNECT_TIMEOUT, connect) => result.map_err(|_| "SIP connection timed out")?,
        }
    }

    fn start_stream(
        &self,
        kind: StreamKind,
        peer: SocketAddrV4,
        local: SocketAddr,
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
        permit: OwnedSemaphorePermit,
    ) -> Result<SocketAddr, String> {
        let (writes, mut outgoing) = mpsc::channel(QUEUED_WRITES);
        let (cancel, cancelled) = oneshot::channel();
        let token = {
            let mut registry = self.registry.lock();
            if self.slots.is_closed() {
                return Err("SIP engine has stopped".into());
            }
            if registry.flows.len() >= MAX_FLOWS {
                return Err("No SIP connection slot available".into());
            }
            registry.generation = registry
                .generation
                .checked_add(1)
                .ok_or("SIP flow limit reached")?;
            let token = kind.flow_token(peer, registry.generation);
            registry.flows.insert(
                token,
                Flow {
                    local,
                    writes: writes.clone(),
                    _cancel: cancel,
                },
            );
            token
        };
        let events = self.events.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let run = async {
                let (reader, mut writer) = tokio::io::split(stream);
                let read = async {
                    let mut reader = BufReader::new(reader);
                    let mut crlf = false;
                    loop {
                        let Ok(frame) = framing::next_packet(&mut reader, FRAME_TIMEOUT).await
                        else {
                            break;
                        };
                        if frame.is_empty() {
                            // A single CRLF is a pong. Answer a double CRLF
                            // ping on this same connection, even if fragmented.
                            if crlf && writes.try_send(Zeroizing::new(b"\r\n".to_vec())).is_err() {
                                break;
                            }
                            crlf = !crlf;
                            continue;
                        }
                        crlf = false;
                        if !framing::matches_via(&frame, kind.via()) {
                            continue;
                        }
                        if events.try_send(StreamEvent::Message(token, frame)).is_err() {
                            // A congested consumer must not grow the queue or
                            // silently lose part of an ordered signaling stream.
                            break;
                        }
                    }
                };
                let write = async {
                    while let Some(packet) = outgoing.recv().await {
                        let send = async {
                            writer.write_all(&packet).await?;
                            writer.flush().await
                        };
                        if !matches!(timeout(WRITE_TIMEOUT, send).await, Ok(Ok(()))) {
                            break;
                        }
                    }
                };
                tokio::select! { _ = read => (), _ = write => () }
                drop(outgoing);
                let _ = events.send(StreamEvent::Closed(token)).await;
            };
            tokio::select! { biased; _ = cancelled => (), _ = run => () }
        });
        Ok(token)
    }

    fn enqueue(&self, bytes: &[u8], destination: SocketAddr) -> io::Result<usize> {
        let (local, writes) = {
            let registry = self.registry.lock();
            let flow = registry.flows.get(&destination).ok_or_else(disconnected)?;
            (flow.local, flow.writes.clone())
        };
        let slot = writes.try_reserve().map_err(|error| match error {
            mpsc::error::TrySendError::Closed(_) => disconnected(),
            mpsc::error::TrySendError::Full(_) => io::Error::from(io::ErrorKind::WouldBlock),
        })?;
        let kind = StreamKind::from_token(destination).ok_or_else(disconnected)?;
        let frame = framing::stream_packet(bytes, local, self.local_addr()?.port(), kind)?;
        slot.send(frame);
        // SIP callers compare the count with the original message length.
        // Queue acceptance is followed by Closed on any async I/O failure.
        Ok(bytes.len())
    }

    pub(super) fn try_send_to(&self, bytes: &[u8], destination: SocketAddr) -> io::Result<usize> {
        if is_stream(destination) {
            return self.enqueue(bytes, destination);
        }
        framing::check_udp(bytes)?;
        self.udp.try_send_to(bytes, destination)
    }

    pub(super) async fn send_to(&self, bytes: &[u8], destination: SocketAddr) -> io::Result<usize> {
        if is_stream(destination) {
            return self.enqueue(bytes, destination);
        }
        framing::check_udp(bytes)?;
        self.udp.send_to(bytes, destination).await
    }

    // Only the engine receive loop polls this channel. Neither branch removes a
    // frame until it wins the select, so periodic timer sweeps cannot split it.
    pub(super) async fn receive(&self, buffer: &mut [u8]) -> io::Result<WireEvent> {
        loop {
            tokio::select! {
                result = self.udp.recv_from(buffer) => {
                    let (length, source) = result?;
                    if source.is_ipv4() && (length <= 4 || framing::matches_via(&buffer[..length], "SIP/2.0/UDP")) {
                        return Ok(WireEvent::Packet(length, source));
                    }
                }
                result = poll_fn(|cx| self.incoming.lock().poll_recv(cx)) => {
                    match result.ok_or_else(disconnected)? {
                        StreamEvent::Message(token, frame) => {
                            if self.local_stream_addr(token).is_none() {
                                continue;
                            }
                            let output = buffer.get_mut(..frame.len()).ok_or(io::ErrorKind::InvalidInput)?;
                            output.copy_from_slice(&frame);
                            return Ok(WireEvent::Packet(frame.len(), token));
                        }
                        StreamEvent::Closed(token) => {
                            if self.registry.lock().flows.remove(&token).is_some() {
                                return Ok(WireEvent::Closed(token));
                            }
                        }
                    }
                }
            }
        }
    }
}
