//! Per-session observations made by the two RTP workers, never by device callbacks.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::models::{CallRtpCounters, CallRtpStartup};

const STARTUP_WINDOW: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct RtpStartup {
    start: OnceLock<Connected>,
    rx: Direction,
    tx: Direction,
}

struct Connected {
    at: Instant,
    rx_expected: bool,
    tx_expected: bool,
}

#[derive(Default)]
struct Direction {
    early: AtomicU64,
    first_ms: OnceLock<u64>,
    packets: AtomicU64,
    complete: AtomicBool,
}

fn millis(elapsed: Duration) -> u64 {
    elapsed.as_millis().try_into().unwrap_or(u64::MAX)
}

impl Direction {
    // An outgoing stream may already be running at the final 2xx. Classify
    // each packet on one side of that boundary with one atomic operation.
    // The upper bit closes the count (over 5 billion years at 50 packets/s).
    const ANSWERED: u64 = 1 << 63;

    fn close_early_count(&self) -> u64 {
        self.early.fetch_or(Self::ANSWERED, Ordering::AcqRel) & !Self::ANSWERED
    }

    // Each direction has one writer. Stop reading the clock after the first
    // packet outside the window, even on calls lasting many hours.
    fn observe(&self, start: &OnceLock<Connected>, accepted: u32, clock: impl FnOnce() -> Instant) {
        if accepted == 0 || self.complete.load(Ordering::Relaxed) {
            return;
        }
        if self
            .early
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < Self::ANSWERED).then(|| count + u64::from(accepted))
            })
            .is_ok()
        {
            return;
        }
        // The answer timestamp is published before either direction opens.
        let Some(start) = start.get() else { return };
        let elapsed = clock().saturating_duration_since(start.at);
        self.first_ms.get_or_init(|| millis(elapsed));
        if elapsed < STARTUP_WINDOW {
            self.packets
                .fetch_add(u64::from(accepted), Ordering::Release);
        } else {
            self.complete.store(true, Ordering::Relaxed);
        }
    }
}

impl RtpStartup {
    pub(crate) fn mark_connected(
        &self,
        at: Instant,
        rx_expected: bool,
        tx_expected: bool,
    ) -> (u32, u64) {
        self.start.get_or_init(|| Connected {
            at,
            rx_expected,
            tx_expected,
        });
        (
            self.rx.close_early_count().min(u64::from(u32::MAX)) as u32,
            self.tx.close_early_count(),
        )
    }

    pub(crate) fn record_rx(&self, accepted: u32) {
        self.rx.observe(&self.start, accepted, Instant::now);
    }

    pub(crate) fn record_tx(&self) {
        self.tx.observe(&self.start, 1, Instant::now);
    }

    pub(crate) fn snapshot(&self, now: Instant) -> Option<CallRtpStartup> {
        let start = self.start.get()?;
        Some(CallRtpStartup {
            connected_duration_ms: millis(now.saturating_duration_since(start.at)),
            rx_expected: start.rx_expected,
            tx_expected: start.tx_expected,
            rx_packets_first3s: self.rx.packets.load(Ordering::Acquire),
            tx_packets_first3s: self.tx.packets.load(Ordering::Acquire),
            first_rx_ms: self.rx.first_ms.get().copied(),
            first_tx_ms: self.tx.first_ms.get().copied(),
        })
    }
}

impl CallRtpStartup {
    /// Workers publish startup data before the lifetime count is visible.
    /// A packet admitted after the terminal count was read belongs outside
    /// that report, including when it would have been the first packet.
    pub(crate) fn through(mut self, after: CallRtpCounters) -> Self {
        self.rx_packets_first3s = self.rx_packets_first3s.min(after.rx_packets);
        self.tx_packets_first3s = self.tx_packets_first3s.min(after.tx_packets);
        if after.rx_packets == 0 {
            self.first_rx_ms = None;
        }
        if after.tx_packets == 0 {
            self.first_tx_ms = None;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_excludes_early_media_and_survives_repeated_answers_and_long_calls() {
        let at = Instant::now();
        let tracker = RtpStartup::default();
        tracker.record_rx(2);
        tracker.record_tx();
        assert!(tracker.snapshot(at).is_none());
        assert_eq!(tracker.mark_connected(at, true, true), (2, 1));
        tracker.rx.observe(&tracker.start, 0, || at);
        tracker
            .rx
            .observe(&tracker.start, 2, || at + Duration::from_millis(12));
        tracker.tx.observe(&tracker.start, 1, || at);
        assert_eq!(
            tracker.mark_connected(at + Duration::from_secs(1), false, false),
            (2, 1)
        );
        tracker
            .tx
            .observe(&tracker.start, 1, || at + Duration::from_millis(2999));
        tracker
            .tx
            .observe(&tracker.start, 1, || at + STARTUP_WINDOW);
        tracker.tx.observe(&tracker.start, 1, || {
            panic!("startup observation should have stopped")
        });
        tracker
            .rx
            .observe(&tracker.start, 1, || at + Duration::from_secs(4));
        let report = tracker.snapshot(at + Duration::from_secs(7200)).unwrap();
        assert!(report.rx_expected && report.tx_expected);
        assert_eq!(report.connected_duration_ms, 7_200_000);
        assert_eq!(report.first_rx_ms, Some(12));
        assert_eq!(report.first_tx_ms, Some(0));
        assert_eq!(report.rx_packets_first3s, 2);
        assert_eq!(report.tx_packets_first3s, 2);
    }

    #[test]
    fn startup_distinguishes_short_silence_from_a_late_first_packet_after_resume() {
        let at = Instant::now();
        let tracker = RtpStartup::default();
        tracker.mark_connected(at, false, true);
        let early = tracker.snapshot(at + Duration::from_millis(40)).unwrap();
        assert_eq!(early.connected_duration_ms, 40);
        assert_eq!((early.first_rx_ms, early.first_tx_ms), (None, None));
        tracker
            .rx
            .observe(&tracker.start, 1, || at + Duration::from_millis(3456));
        let late = tracker.snapshot(at + Duration::from_secs(4)).unwrap();
        assert!(!late.rx_expected && late.tx_expected);
        assert_eq!(late.first_rx_ms, Some(3456));
        assert_eq!(late.first_tx_ms, None);
        assert_eq!((late.rx_packets_first3s, late.tx_packets_first3s), (0, 0));
    }

    #[test]
    fn startup_terminal_cut_excludes_a_concurrent_first_packet_and_a_later_batch() {
        let at = Instant::now();
        let tracker = RtpStartup::default();
        tracker.mark_connected(at, true, true);
        tracker.rx.observe(&tracker.start, 1, || at);
        let after = CallRtpCounters {
            rx_packets: 1,
            tx_packets: 0,
            network_gap_frames: 0,
        };
        let end = at + Duration::from_millis(10);
        tracker
            .tx
            .observe(&tracker.start, 1, || end + Duration::from_millis(1));
        tracker
            .rx
            .observe(&tracker.start, 2, || end + Duration::from_millis(2));
        let report = tracker.snapshot(end).unwrap().through(after);
        assert_eq!(report.first_rx_ms, Some(0));
        assert_eq!(report.first_tx_ms, None);
        assert_eq!(
            (report.rx_packets_first3s, report.tx_packets_first3s),
            (1, 0)
        );
    }
}
