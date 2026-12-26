use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::wire::SipSocket;
use parking_lot::RwLock;
use tokio::sync::mpsc;
use tracing::{error, info, warn};

use crate::models::{AppSettings, CallStateEvent};

use super::registration::RegistrationContext;
use super::transport::get_local_ip;
use super::types::{CachedMessageResponse, InboundMessageTransactionKey, SipCall, SipEvent};

pub(super) const SIP_EVENT_QUEUE_CAPACITY: usize = 256;
pub(super) const FALLBACK_EVENT_QUEUE_CAPACITY: usize = 128;
pub(super) const MAX_TRACKED_CALLS: usize = 64;
pub(super) const MAX_PENDING_MESSAGES: usize = 128;
pub(super) const MAX_INBOUND_MESSAGE_TRANSACTIONS: usize = 256;
pub(super) const MAX_PENDING_INCOMING_CALLS_PER_ACCOUNT: usize = 4;
pub(super) const MAX_INBOUND_MESSAGE_RATE_KEYS: usize = 128;
pub(super) const MAX_INBOUND_MESSAGES_PER_MINUTE: u32 = 60;
pub(super) const MAX_INBOUND_MESSAGE_BYTES_PER_MINUTE: usize = 256 * 1024;
pub(super) const MAX_INBOUND_MESSAGES_PER_DAY: u32 = 2_000;
pub(super) const MAX_INBOUND_MESSAGE_BYTES_PER_DAY: usize = 8 * 1024 * 1024;
const INBOUND_MESSAGE_RATE_KEY_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const ONE_MINUTE: Duration = Duration::from_secs(60);
const ONE_DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn call_is_reclaimable(
    state: &crate::models::CallState,
    history_recorded: bool,
    under_capacity_pressure: bool,
) -> bool {
    *state == crate::models::CallState::Disconnected
        && (history_recorded || under_capacity_pressure)
}

#[derive(Debug, Clone)]
pub(super) struct PendingMessageTransaction {
    pub(super) message_id: String,
    pub(super) peer_ip: IpAddr,
    pub(super) via_branch: String,
    pub(super) cseq: u32,
    pub(super) deadline: Instant,
}

#[derive(Debug, Clone)]
pub(super) struct InboundMessageRateState {
    minute_started: Instant,
    minute_count: u32,
    minute_bytes: usize,
    day_started: Instant,
    day_count: u32,
    day_bytes: usize,
    last_seen: Instant,
}

impl InboundMessageRateState {
    fn new(now: Instant) -> Self {
        Self {
            minute_started: now,
            minute_count: 0,
            minute_bytes: 0,
            day_started: now,
            day_count: 0,
            day_bytes: 0,
            last_seen: now,
        }
    }

    fn claim(&mut self, now: Instant, bytes: usize) -> bool {
        if now.saturating_duration_since(self.minute_started) >= ONE_MINUTE {
            self.minute_started = now;
            self.minute_count = 0;
            self.minute_bytes = 0;
        }
        if now.saturating_duration_since(self.day_started) >= ONE_DAY {
            self.day_started = now;
            self.day_count = 0;
            self.day_bytes = 0;
        }
        self.last_seen = now;

        let within_minute = self.minute_count < MAX_INBOUND_MESSAGES_PER_MINUTE
            && self
                .minute_bytes
                .checked_add(bytes)
                .is_some_and(|total| total <= MAX_INBOUND_MESSAGE_BYTES_PER_MINUTE);
        let within_day = self.day_count < MAX_INBOUND_MESSAGES_PER_DAY
            && self
                .day_bytes
                .checked_add(bytes)
                .is_some_and(|total| total <= MAX_INBOUND_MESSAGE_BYTES_PER_DAY);
        if !within_minute || !within_day {
            return false;
        }

        self.minute_count += 1;
        self.minute_bytes += bytes;
        self.day_count += 1;
        self.day_bytes += bytes;
        true
    }
}

pub struct SipEngine {
    pub(super) running: Arc<AtomicBool>,
    pub(super) next_call_id: AtomicU32,
    pub(super) calls: Arc<RwLock<HashMap<u32, SipCall>>>,
    pub(super) socket: Option<Arc<SipSocket>>,
    pub(super) local_ip: String,
    pub(super) event_tx: mpsc::Sender<SipEvent>,
    pub(super) event_rx: Arc<tokio::sync::Mutex<mpsc::Receiver<SipEvent>>>,
    pub(super) pending_events: Arc<RwLock<VecDeque<CallStateEvent>>>,
    pub(super) registered_accounts: Arc<RwLock<HashMap<String, RegistrationContext>>>,
    pub(super) lost_tls_binding: Arc<RwLock<Option<super::tls_lifecycle::LostBinding>>>,
    pub(super) pending_messages: Arc<RwLock<HashMap<String, PendingMessageTransaction>>>,
    pub(super) inbound_message_responses:
        Arc<RwLock<HashMap<InboundMessageTransactionKey, CachedMessageResponse>>>,
    pub(super) inbound_messages_inflight: Arc<RwLock<HashSet<InboundMessageTransactionKey>>>,
    pub(super) inbound_message_rate_limits:
        Arc<RwLock<HashMap<(String, IpAddr), InboundMessageRateState>>>,
    pub(super) settings: Arc<RwLock<Option<Arc<crate::settings::SettingsManager>>>>,
    media_claim_hook: Arc<RwLock<Option<Arc<dyn Fn() + Send + Sync>>>>,
    pub(super) call_media_setup_in_progress: Arc<AtomicBool>,
}

pub(super) struct CallMediaSetupGuard {
    flag: Arc<AtomicBool>,
}

impl CallMediaSetupGuard {
    pub(super) fn acquire(flag: Arc<AtomicBool>) -> Result<Self, String> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Another call is already preparing audio media".to_string())?;
        Ok(Self { flag })
    }
}

impl Drop for CallMediaSetupGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

impl SipEngine {
    pub fn new(startup_settings: Option<&AppSettings>) -> Arc<Self> {
        let (event_tx, event_rx) = mpsc::channel(SIP_EVENT_QUEUE_CAPACITY);
        let local_ip = get_local_ip();
        info!("[SIP] Local network interface selected");

        let preferred_source_port = startup_settings.map(|s| s.source_port).unwrap_or(0);

        let socket = tauri::async_runtime::block_on(async {
            let bind_addr = if preferred_source_port == 0 {
                "0.0.0.0:0".to_string()
            } else {
                format!("0.0.0.0:{}", preferred_source_port)
            };

            match tokio::net::UdpSocket::bind(&bind_addr).await {
                Ok(ts) => {
                    info!("[SIP] UDP signaling socket bound");
                    Some(Arc::new(SipSocket::from(ts)))
                }
                Err(_) => {
                    warn!("[SIP] Preferred source port unavailable; using an ephemeral port");
                    match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
                        Ok(ts) => {
                            info!("[SIP] Fallback UDP signaling socket bound");
                            Some(Arc::new(SipSocket::from(ts)))
                        }
                        Err(_) => {
                            error!("[SIP] Failed to bind a UDP signaling socket");
                            None
                        }
                    }
                }
            }
        });

        Arc::new(Self {
            running: Arc::new(AtomicBool::new(true)),
            next_call_id: AtomicU32::new(1),
            calls: Arc::new(RwLock::new(HashMap::new())),
            socket,
            local_ip,
            event_tx,
            event_rx: Arc::new(tokio::sync::Mutex::new(event_rx)),
            pending_events: Arc::new(RwLock::new(VecDeque::new())),
            registered_accounts: Arc::new(RwLock::new(HashMap::new())),
            lost_tls_binding: Arc::default(),
            pending_messages: Arc::new(RwLock::new(HashMap::new())),
            inbound_message_responses: Arc::new(RwLock::new(HashMap::new())),
            inbound_messages_inflight: Arc::new(RwLock::new(HashSet::new())),
            inbound_message_rate_limits: Arc::new(RwLock::new(HashMap::new())),
            settings: Arc::new(RwLock::new(None)),
            media_claim_hook: Arc::new(RwLock::new(None)),
            call_media_setup_in_progress: Arc::new(AtomicBool::new(false)),
        })
    }

    #[cfg(test)]
    pub(super) fn without_transport_for_test() -> Self {
        let (event_tx, event_rx) = mpsc::channel(SIP_EVENT_QUEUE_CAPACITY);
        Self {
            running: Arc::new(AtomicBool::new(true)),
            next_call_id: AtomicU32::new(1),
            calls: Arc::new(RwLock::new(HashMap::new())),
            socket: None,
            local_ip: "127.0.0.1".to_string(),
            event_tx,
            event_rx: Arc::new(tokio::sync::Mutex::new(event_rx)),
            pending_events: Arc::new(RwLock::new(VecDeque::new())),
            registered_accounts: Arc::new(RwLock::new(HashMap::new())),
            lost_tls_binding: Arc::default(),
            pending_messages: Arc::new(RwLock::new(HashMap::new())),
            inbound_message_responses: Arc::new(RwLock::new(HashMap::new())),
            inbound_messages_inflight: Arc::new(RwLock::new(HashSet::new())),
            inbound_message_rate_limits: Arc::new(RwLock::new(HashMap::new())),
            settings: Arc::new(RwLock::new(None)),
            media_claim_hook: Arc::new(RwLock::new(None)),
            call_media_setup_in_progress: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Register an application-level hook that releases any idle audio owner
    /// before a SIP call can claim capture/playback devices.
    pub fn set_media_claim_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self.media_claim_hook.write() = Some(hook);
    }

    pub(super) fn notify_media_claimed(&self) {
        let hook = self.media_claim_hook.read().clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    pub(super) fn begin_call_media_setup(&self) -> Result<CallMediaSetupGuard, String> {
        CallMediaSetupGuard::acquire(Arc::clone(&self.call_media_setup_in_progress))
    }

    pub fn is_call_media_setup_in_progress(&self) -> bool {
        self.call_media_setup_in_progress.load(Ordering::Acquire)
    }

    pub(super) fn ensure_call_capacity(&self) -> Result<(), String> {
        let mut calls = self.calls.write();
        calls.retain(|_, call| {
            call.termination.is_some()
                || call.pending_answer.is_some()
                || call.completed_acks.pending(Instant::now())
                || call
                    .terminal_retention_until
                    .is_some_and(|until| Instant::now() < until)
                || !call_is_reclaimable(&call.state, call.history_recorded, false)
        });
        if calls.len() >= MAX_TRACKED_CALLS {
            let mut reclaimed = false;
            while calls.len() >= MAX_TRACKED_CALLS {
                let Some(call_id) = calls
                    .iter()
                    .filter(|(_, call)| {
                        call.termination.is_none()
                            && call.pending_answer.is_none()
                            && call_is_reclaimable(&call.state, call.history_recorded, true)
                    })
                    .min_by_key(|(_, call)| {
                        (
                            call.unstaged_handoff().is_some(),
                            call.terminal_retention_until,
                        )
                    })
                    .map(|(call_id, _)| *call_id)
                else {
                    break;
                };
                calls.remove(&call_id);
                reclaimed = true;
            }
            if reclaimed {
                warn!("[SIP] Reclaimed terminal calls under capacity pressure");
            }
        }
        if calls.len() >= MAX_TRACKED_CALLS {
            return Err("Call capacity reached; try again after existing calls finish".to_string());
        }
        Ok(())
    }

    pub(super) fn claim_inbound_message_budget(
        &self,
        account_id: &str,
        source_ip: IpAddr,
        bytes: usize,
    ) -> bool {
        let now = Instant::now();
        let mut limits = self.inbound_message_rate_limits.write();
        limits.retain(|_, state| {
            now.saturating_duration_since(state.last_seen) <= INBOUND_MESSAGE_RATE_KEY_TTL
        });

        let key = (account_id.to_string(), source_ip);
        if !limits.contains_key(&key) && limits.len() >= MAX_INBOUND_MESSAGE_RATE_KEYS {
            return false;
        }
        limits
            .entry(key)
            .or_insert_with(|| InboundMessageRateState::new(now))
            .claim(now, bytes)
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(socket) = &self.socket {
            socket.shutdown();
        }
        let mut calls = std::mem::take(&mut *self.calls.write());
        for call in calls.values_mut() {
            if let Some(rtp) = call.rtp_session.take() {
                rtp.stop();
            }
            Self::stop_video_session(call);
        }
        drop(calls);
        {
            let mut registrations = self.registered_accounts.write();
            for context in registrations.values() {
                context.transaction_notify.notify_one();
                context.refresh_timer_notify.notify_one();
            }
            registrations.clear();
        }
        self.pending_messages.write().clear();
        self.inbound_message_responses.write().clear();
        self.inbound_messages_inflight.write().clear();
        self.inbound_message_rate_limits.write().clear();
        self.pending_events.write().clear();
        info!("[SIP] Engine stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_media_setup_guard_is_exclusive_and_releases_on_drop() {
        let flag = Arc::new(AtomicBool::new(false));
        let guard = CallMediaSetupGuard::acquire(Arc::clone(&flag)).unwrap();
        assert!(flag.load(Ordering::Acquire));
        assert!(CallMediaSetupGuard::acquire(Arc::clone(&flag)).is_err());

        drop(guard);
        assert!(!flag.load(Ordering::Acquire));
        assert!(CallMediaSetupGuard::acquire(flag).is_ok());
    }

    #[test]
    fn terminal_call_cleanup_cannot_be_poisoned_by_history_failure() {
        use crate::models::CallState;

        assert!(call_is_reclaimable(&CallState::Disconnected, true, false));
        assert!(!call_is_reclaimable(&CallState::Disconnected, false, false));
        assert!(call_is_reclaimable(&CallState::Disconnected, false, true));
        assert!(!call_is_reclaimable(&CallState::Ringing, false, true));
    }

    #[test]
    fn retained_terminal_calls_yield_capacity_to_new_calls() {
        use crate::models::CallState;
        use crate::sip::hold::tests::pending_call;
        use crate::sip::transaction::NonInviteTransaction;

        let engine = SipEngine::without_transport_for_test();
        let now = Instant::now();
        for id in 1..MAX_TRACKED_CALLS {
            let (mut call, _completion) = pending_call(now);
            call.call_id = id as u32;
            call.state = CallState::Disconnected;
            call.history_recorded = true;
            call.terminal_retention_until = Some(
                now + Duration::from_secs(match id {
                    1 => 59,
                    2 => 60,
                    _ => 64,
                }),
            );
            if id == 1 {
                call.termination = Some(NonInviteTransaction::new(
                    "synthetic BYE".into(),
                    "192.0.2.2:5060".parse().unwrap(),
                    "BYE",
                    11,
                    "z9hG4bK-bye".into(),
                    now,
                    false,
                ));
            }
            engine.calls.write().insert(call.call_id, call);
        }

        engine.ensure_call_capacity().unwrap();
        assert_eq!(engine.calls.read().len(), MAX_TRACKED_CALLS - 1);

        let (mut call, _completion) = pending_call(now);
        call.call_id = MAX_TRACKED_CALLS as u32;
        call.disconnect(crate::models::CallEndReason::LocalHangup, None);
        call.history_recorded = false;
        // This terminal entry is older, but still awaiting durable history.
        call.terminal_retention_until = Some(now + Duration::from_secs(1));
        engine.calls.write().insert(call.call_id, call);

        engine.ensure_call_capacity().unwrap();
        let calls = engine.calls.read();
        assert_eq!(calls.len(), MAX_TRACKED_CALLS - 1);
        assert!(calls.contains_key(&1));
        assert!(!calls.contains_key(&2));
        assert!(calls.contains_key(&(MAX_TRACKED_CALLS as u32)));
    }

    #[test]
    fn inbound_message_budget_enforces_byte_limits_and_resets_windows() {
        let start = Instant::now();
        let mut state = InboundMessageRateState::new(start);

        assert!(state.claim(start, MAX_INBOUND_MESSAGE_BYTES_PER_MINUTE));
        assert!(!state.claim(start, 1));
        assert!(state.claim(start + ONE_MINUTE, 1));

        state.day_bytes = MAX_INBOUND_MESSAGE_BYTES_PER_DAY;
        assert!(!state.claim(start + ONE_MINUTE, 1));
        assert!(state.claim(start + ONE_DAY, 1));
    }

    #[test]
    fn inbound_message_budget_enforces_message_count_limits() {
        let now = Instant::now();
        let mut state = InboundMessageRateState::new(now);
        for _ in 0..MAX_INBOUND_MESSAGES_PER_MINUTE {
            assert!(state.claim(now, 1));
        }
        assert!(!state.claim(now, 1));
    }
}
