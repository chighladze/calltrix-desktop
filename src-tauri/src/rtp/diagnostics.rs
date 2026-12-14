//! Local, bounded observations. This module neither persists nor sends data.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::session::RtpQualitySnapshot;
use crate::models::{CallMediaIssue, CallMediaSample, CallRtpCounters, CallRtpPhases};

pub(super) struct AudioTelemetry {
    pub output_callbacks: AtomicU64,
    pub input_errors: AtomicU64,
    pub output_errors: AtomicU64,
    pub output_recoveries: AtomicU64,
    pub input_unavailable: AtomicBool,
    pub output_unavailable: AtomicBool,
}

impl Default for AudioTelemetry {
    fn default() -> Self {
        Self {
            output_callbacks: AtomicU64::new(0),
            input_errors: AtomicU64::new(0),
            output_errors: AtomicU64::new(0),
            output_recoveries: AtomicU64::new(0),
            // Opening the driver does not establish that its callbacks work.
            input_unavailable: AtomicBool::new(true),
            output_unavailable: AtomicBool::new(true),
        }
    }
}

impl AudioTelemetry {
    /// Exactly one atomic operation per callback, independent of block size.
    #[inline]
    pub fn observe_output(&self) {
        self.output_callbacks.fetch_add(1, Ordering::Relaxed);
    }
}

const GRACE: Duration = Duration::from_secs(3);

/// One local reader-owned observation history per session. A first snapshot is
/// a baseline, not evidence of a stall. No audio samples or device names enter
/// this classifier. Both the live view and the report use these issue codes.
pub(super) struct QualityObserver {
    previous: Option<RtpQualitySnapshot>,
    last_rx: Instant,
    last_tx: Instant,
    last_capture: Instant,
    last_playback: Instant,
    input_unavailable_since: Option<Instant>,
    output_unavailable_since: Option<Instant>,
}

impl QualityObserver {
    pub fn new(now: Instant) -> Self {
        Self {
            previous: None,
            last_rx: now,
            last_tx: now,
            last_capture: now,
            last_playback: now,
            input_unavailable_since: None,
            output_unavailable_since: None,
        }
    }

    pub fn observe(&mut self, now: Instant, current: RtpQualitySnapshot) -> Vec<CallMediaIssue> {
        let previous = self.previous.unwrap_or(current);
        let reset = self.previous.is_none()
            || policy(previous) != policy(current)
            || previous.capture_epoch != current.capture_epoch
            || previous.playout_epoch != current.playout_epoch;
        if reset {
            self.last_rx = now;
            self.last_tx = now;
            self.last_capture = now;
            self.last_playback = now;
        }
        if current.jitter_stats.packets_accepted != previous.jitter_stats.packets_accepted {
            self.last_rx = now;
        }
        if current.tx_packets != previous.tx_packets {
            self.last_tx = now;
        }
        if current.input_callbacks != previous.input_callbacks {
            self.last_capture = now;
        }
        if current.output_callbacks != previous.output_callbacks {
            self.last_playback = now;
        }

        let tx = current.tx_media_expected && current.has_remote_addr && !current.is_held;
        let rx = current.rx_media_expected && current.has_remote_addr && !current.is_held;
        let capture = tx && !current.is_muted && current.input_enabled;
        let playback = rx && !current.speaker_muted && current.output_enabled;
        let stalled = |last: Instant| now.saturating_duration_since(last) >= GRACE;
        let mut issues = Vec::new();
        if rx && stalled(self.last_rx) {
            issues.push(CallMediaIssue::NoIncomingRtp);
        }
        if capture && stalled(self.last_tx) {
            issues.push(CallMediaIssue::NoOutgoingRtp);
        }
        if capture && stalled(self.last_capture) {
            issues.push(CallMediaIssue::MicrophoneCapture);
        }
        if playback && !stalled(self.last_rx) && stalled(self.last_playback) {
            issues.push(CallMediaIssue::PlaybackStalled);
        }
        if !reset
            && capture
            && (current.input_overruns > previous.input_overruns
                || current.input_starvation_frames > previous.input_starvation_frames)
        {
            issues.push(CallMediaIssue::InputBuffer);
        }
        if !reset
            && playback
            && current.jitter_stats.packets_accepted > previous.jitter_stats.packets_accepted
            && current.output_underruns > previous.output_underruns
        {
            issues.push(CallMediaIssue::OutputBuffer);
        }
        if !reset
            && rx
            && current.jitter_stats.network_gap_frames > previous.jitter_stats.network_gap_frames
        {
            issues.push(CallMediaIssue::NetworkLoss);
        }
        if !reset
            && tx
            && (current.tx_errors > previous.tx_errors
                || current.tx_would_block > previous.tx_would_block)
        {
            issues.push(CallMediaIssue::SendError);
        }
        if !reset
            && rx
            && (current.rx_wrong_payloads > previous.rx_wrong_payloads
                || current.rx_invalid_payload_sizes > previous.rx_invalid_payload_sizes)
        {
            issues.push(CallMediaIssue::ReceiveContract);
        }
        if unavailable_for_grace(
            &mut self.input_unavailable_since,
            current.input_device_available,
            now,
        ) {
            issues.push(CallMediaIssue::InputDevice);
        }
        if unavailable_for_grace(
            &mut self.output_unavailable_since,
            current.output_device_available,
            now,
        ) {
            issues.push(CallMediaIssue::OutputDevice);
        }
        self.previous = Some(current);
        issues
    }
}

fn unavailable_for_grace(since: &mut Option<Instant>, available: bool, now: Instant) -> bool {
    if available {
        *since = None;
        false
    } else {
        now.saturating_duration_since(*since.get_or_insert(now)) >= GRACE
    }
}

fn policy(snapshot: RtpQualitySnapshot) -> [bool; 8] {
    [
        snapshot.has_remote_addr,
        snapshot.is_muted,
        snapshot.speaker_muted,
        snapshot.is_held,
        snapshot.tx_media_expected,
        snapshot.rx_media_expected,
        snapshot.input_enabled,
        snapshot.output_enabled,
    ]
}

const OBSERVATION_INTERVAL: Duration = Duration::from_secs(1);
const SAMPLE_INTERVAL: Duration = Duration::from_secs(5);
const HISTORY_WINDOW: Duration = Duration::from_secs(180);
const MAX_SAMPLES: usize = (HISTORY_WINDOW.as_secs() / SAMPLE_INTERVAL.as_secs()) as usize + 1;

enum RtpPhase {
    BeforeAnswer,
    AfterAnswer(CallRtpCounters),
    // Early audio was observed, but the session disappeared before the boundary
    // could be read. Later lifetime totals cannot be split reliably.
    MissingBoundary,
}

impl From<&RtpQualitySnapshot> for CallRtpCounters {
    fn from(snapshot: &RtpQualitySnapshot) -> Self {
        Self {
            rx_packets: u64::from(snapshot.jitter_stats.packets_accepted),
            tx_packets: snapshot.tx_packets,
            network_gap_frames: u64::from(snapshot.jitter_stats.network_gap_frames),
        }
    }
}

#[derive(Default)]
struct MediaTotals {
    rtp: CallRtpCounters,
    input_callbacks: u64,
    output_callbacks: u64,
}

impl MediaTotals {
    fn including(&self, snapshot: &RtpQualitySnapshot) -> Self {
        let counters = CallRtpCounters::from(snapshot);
        Self {
            rtp: CallRtpCounters {
                rx_packets: self.rtp.rx_packets.saturating_add(counters.rx_packets),
                tx_packets: self.rtp.tx_packets.saturating_add(counters.tx_packets),
                network_gap_frames: self
                    .rtp
                    .network_gap_frames
                    .saturating_add(counters.network_gap_frames),
            },
            input_callbacks: self
                .input_callbacks
                .saturating_add(snapshot.input_callbacks),
            output_callbacks: self
                .output_callbacks
                .saturating_add(snapshot.output_callbacks),
        }
    }
}

impl CallRtpCounters {
    fn since(self, baseline: Self) -> Self {
        Self {
            rx_packets: self.rx_packets.saturating_sub(baseline.rx_packets),
            tx_packets: self.tx_packets.saturating_sub(baseline.tx_packets),
            network_gap_frames: self
                .network_gap_frames
                .saturating_sub(baseline.network_gap_frames),
        }
    }
}

/// Owned by one call. The SIP maintenance loop samples asynchronously from the
/// media threads, using its own observer regardless of whether the live UI is open.
pub(crate) struct CallMediaTrace {
    started: Instant,
    last_observed: Option<Instant>,
    next_sample: Instant,
    observer: QualityObserver,
    interval_issues: Vec<CallMediaIssue>,
    samples: VecDeque<CallMediaSample>,
    discarded_sessions: MediaTotals,
    rtp_phase: RtpPhase,
    rtp_phases: CallRtpPhases,
    truncated: bool,
    finished: bool,
}

impl CallMediaTrace {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            started: now,
            last_observed: None,
            next_sample: now,
            observer: QualityObserver::new(now),
            interval_issues: Vec::new(),
            samples: VecDeque::new(),
            discarded_sessions: MediaTotals::default(),
            rtp_phase: RtpPhase::BeforeAnswer,
            rtp_phases: CallRtpPhases::default(),
            truncated: false,
            finished: false,
        }
    }

    pub(crate) fn due(&self, now: Instant) -> bool {
        !self.finished
            && self
                .last_observed
                .is_none_or(|last| now.saturating_duration_since(last) >= OBSERVATION_INTERVAL)
    }

    pub(crate) fn observe(&mut self, now: Instant, snapshot: RtpQualitySnapshot) {
        if !self.due(now) {
            return;
        }
        self.observe_snapshot(now, snapshot);
        if now >= self.next_sample {
            self.record(now, snapshot, false);
            self.next_sample = now + SAMPLE_INTERVAL;
        }
    }

    pub(crate) fn mark_connected(&mut self, now: Instant, snapshot: Option<RtpQualitySnapshot>) {
        if self.finished || !matches!(self.rtp_phase, RtpPhase::BeforeAnswer) {
            return;
        }
        // Take the actual answer-time counters, even between two periodic reads.
        // Hold and SDP changes preserve these counters for the session lifetime.
        self.rtp_phase = match snapshot {
            Some(snapshot) => {
                self.observe_snapshot(now, snapshot);
                RtpPhase::AfterAnswer(CallRtpCounters::from(&snapshot))
            }
            None if self.last_observed.is_none() => {
                RtpPhase::AfterAnswer(CallRtpCounters::default())
            }
            None => RtpPhase::MissingBoundary,
        };
    }

    /// Prime the first interval with the permissions and reset epochs that
    /// actually took effect. Preserve the pre-activation counters so even a
    /// send error during activation is visible at an immediate teardown.
    pub(crate) fn prime_answer_interval(
        &mut self,
        now: Instant,
        boundary: RtpQualitySnapshot,
        active: RtpQualitySnapshot,
    ) {
        if self.finished || !matches!(self.rtp_phase, RtpPhase::AfterAnswer(_)) {
            return;
        }
        let baseline = RtpQualitySnapshot {
            has_remote_addr: active.has_remote_addr,
            capture_epoch: active.capture_epoch,
            playout_epoch: active.playout_epoch,
            tx_media_expected: active.tx_media_expected,
            rx_media_expected: active.rx_media_expected,
            ..boundary
        };
        // An unused outgoing socket does not imply measured early media.
        // Leave phase counters and the periodic sample schedule untouched.
        self.observer.observe(now, baseline);
    }

    // The owner calls this once when a failed answer releases its temporary RTP
    // session. A retry opens new devices and starts fresh RTP and callback counters.
    pub(crate) fn discard_pre_answer_session(
        &mut self,
        now: Instant,
        snapshot: RtpQualitySnapshot,
    ) {
        if self.finished || !matches!(self.rtp_phase, RtpPhase::BeforeAnswer) {
            return;
        }
        self.observe_snapshot(now, snapshot);
        self.record(now, snapshot, false);
        self.discarded_sessions = self.discarded_sessions.including(&snapshot);
        self.observer = QualityObserver::new(now);
        self.last_observed = None;
        self.next_sample = now;
    }

    pub(crate) fn rtp_phases(&self) -> CallRtpPhases {
        self.rtp_phases
    }

    pub(crate) fn finish(&mut self, now: Instant, snapshot: Option<RtpQualitySnapshot>) {
        if self.finished {
            return;
        }
        self.finished = true;
        if let Some(snapshot) = snapshot {
            self.observe_snapshot(now, snapshot);
            self.record(now, snapshot, true);
        } else if let Some((at, snapshot)) = self.last_observed.zip(self.observer.previous) {
            // Keep a partial interval at its actual observation time when the
            // session has already disappeared by the time the call ends.
            self.record(at, snapshot, false);
        }
    }

    pub(crate) fn samples(&self) -> Vec<CallMediaSample> {
        self.samples.iter().cloned().collect()
    }

    pub(crate) fn truncated(&self) -> bool {
        self.truncated
    }

    fn observe_snapshot(&mut self, now: Instant, snapshot: RtpQualitySnapshot) {
        match self.rtp_phase {
            RtpPhase::BeforeAnswer => {
                self.rtp_phases.before_answer =
                    Some(self.discarded_sessions.including(&snapshot).rtp);
            }
            RtpPhase::AfterAnswer(baseline) => {
                self.rtp_phases.after_answer =
                    Some(CallRtpCounters::from(&snapshot).since(baseline));
            }
            RtpPhase::MissingBoundary => {}
        }
        self.last_observed = Some(now);
        include_issues(
            &mut self.interval_issues,
            &self.observer.observe(now, snapshot),
        );
    }

    fn record(&mut self, now: Instant, snapshot: RtpQualitySnapshot, final_sample: bool) {
        let elapsed_ms = u64::try_from(now.saturating_duration_since(self.started).as_millis())
            .unwrap_or(u64::MAX);
        let totals = self.discarded_sessions.including(&snapshot);
        let mut sample = CallMediaSample {
            elapsed_ms,
            final_sample,
            rx_packets: totals.rtp.rx_packets,
            tx_packets: totals.rtp.tx_packets,
            input_callbacks: totals.input_callbacks,
            output_callbacks: totals.output_callbacks,
            network_gap_frames: totals.rtp.network_gap_frames,
            rx_expected: snapshot.rx_media_expected
                && snapshot.has_remote_addr
                && !snapshot.is_held,
            tx_expected: snapshot.tx_media_expected
                && snapshot.has_remote_addr
                && !snapshot.is_held,
            held: snapshot.is_held,
            muted: snapshot.is_muted,
            issues: std::mem::take(&mut self.interval_issues),
        };
        if let Some(previous) = self
            .samples
            .back_mut()
            .filter(|s| s.elapsed_ms == elapsed_ms)
        {
            // A final read can coincide with a periodic sample. Keep any issue
            // that was only detectable from the preceding interval's delta.
            include_issues(&mut sample.issues, &previous.issues);
            *previous = sample;
            return;
        }
        let earliest_ms = elapsed_ms.saturating_sub(HISTORY_WINDOW.as_millis() as u64);
        while self.samples.len() >= MAX_SAMPLES
            || self
                .samples
                .front()
                .is_some_and(|s| s.elapsed_ms < earliest_ms)
        {
            self.samples.pop_front();
            self.truncated = true;
        }
        self.samples.push_back(sample);
    }
}

// Each report row holds the unique issues observed since the previous row,
// even when normal media resumes before the interval's counters are recorded.
fn include_issues(interval: &mut Vec<CallMediaIssue>, observed: &[CallMediaIssue]) {
    for issue in observed {
        if !interval.contains(issue) {
            interval.push(*issue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active() -> RtpQualitySnapshot {
        RtpQualitySnapshot {
            has_remote_addr: true,
            tx_media_expected: true,
            rx_media_expected: true,
            input_enabled: true,
            output_enabled: true,
            input_device_available: true,
            output_device_available: true,
            ..Default::default()
        }
    }

    fn traffic(rx: u32, tx: u64, gaps: u32) -> RtpQualitySnapshot {
        let mut snapshot = active();
        snapshot.jitter_stats.packets_accepted = rx;
        snapshot.tx_packets = tx;
        snapshot.jitter_stats.network_gap_frames = gaps;
        snapshot
    }

    fn counts(rx_packets: u64, tx_packets: u64, network_gap_frames: u64) -> CallRtpCounters {
        CallRtpCounters {
            rx_packets,
            tx_packets,
            network_gap_frames,
        }
    }

    #[test]
    fn startup_outgoing_without_early_sdp_keeps_errors_during_activation_and_fast_bye() {
        let now = Instant::now();
        let mut trace = CallMediaTrace::new(now);
        let before = RtpQualitySnapshot {
            has_remote_addr: false,
            tx_media_expected: false,
            rx_wrong_payloads: 7,
            ..active()
        };
        trace.mark_connected(now, None);
        let mut negotiated = RtpQualitySnapshot {
            capture_epoch: 1,
            has_remote_addr: true,
            tx_media_expected: true,
            tx_errors: 1,
            ..before
        };
        trace.prime_answer_interval(now, before, negotiated);
        negotiated.rx_wrong_payloads += 1;
        trace.finish(now + Duration::from_millis(12), Some(negotiated));
        assert_eq!(trace.rtp_phases().before_answer, None);
        assert_eq!(trace.rtp_phases().after_answer, Some(counts(0, 0, 0)));
        assert_eq!(
            trace.samples()[0].issues,
            [CallMediaIssue::SendError, CallMediaIssue::ReceiveContract]
        );
    }

    #[test]
    fn rtp_phases_split_between_periodic_samples_and_ignore_duplicate_answers() {
        let now = Instant::now();
        let mut trace = CallMediaTrace::new(now);
        trace.observe(now, traffic(8, 6, 1));
        trace.mark_connected(now + Duration::from_millis(400), Some(traffic(30, 21, 2)));
        trace.mark_connected(now + Duration::from_millis(500), Some(traffic(64, 40, 3)));
        trace.finish(now + Duration::from_millis(700), Some(traffic(78, 52, 5)));
        trace.mark_connected(now + OBSERVATION_INTERVAL, None);
        trace.finish(now + OBSERVATION_INTERVAL, Some(active()));

        assert_eq!(
            trace.rtp_phases(),
            CallRtpPhases {
                before_answer: Some(counts(30, 21, 2)),
                after_answer: Some(counts(48, 31, 3)),
            }
        );
    }

    #[test]
    fn rtp_phases_distinguish_early_only_missing_and_measured_zero() {
        let now = Instant::now();
        let end = now + OBSERVATION_INTERVAL;
        let mut early_only = CallMediaTrace::new(now);
        early_only.finish(end, Some(traffic(30, 30, 0)));
        assert_eq!(
            early_only.rtp_phases().before_answer,
            Some(counts(30, 30, 0))
        );
        assert_eq!(early_only.rtp_phases().after_answer, None);

        let mut absent = CallMediaTrace::new(now);
        absent.mark_connected(now, None);
        absent.finish(end, None);
        assert_eq!(absent.rtp_phases(), CallRtpPhases::default());

        let mut silent = CallMediaTrace::new(now);
        silent.mark_connected(now, Some(active()));
        silent.finish(end, Some(active()));
        assert_eq!(silent.rtp_phases().before_answer, Some(counts(0, 0, 0)));
        assert_eq!(silent.rtp_phases().after_answer, Some(counts(0, 0, 0)));
    }

    #[test]
    fn rtp_phases_use_first_negotiation_and_retain_the_last_available_observation() {
        let now = Instant::now();
        let mut late_media = CallMediaTrace::new(now);
        late_media.mark_connected(now, None);
        late_media.observe(now + OBSERVATION_INTERVAL, traffic(7, 11, 2));
        late_media.finish(now + SAMPLE_INTERVAL, None);
        assert_eq!(late_media.rtp_phases().before_answer, None);
        assert_eq!(late_media.rtp_phases().after_answer, Some(counts(7, 11, 2)));

        let mut lost_boundary = CallMediaTrace::new(now);
        lost_boundary.observe(now, traffic(4, 5, 1));
        lost_boundary.mark_connected(now + OBSERVATION_INTERVAL, None);
        lost_boundary.finish(now + SAMPLE_INTERVAL, Some(traffic(17, 16, 3)));
        assert_eq!(
            lost_boundary.rtp_phases().before_answer,
            Some(counts(4, 5, 1))
        );
        assert_eq!(lost_boundary.rtp_phases().after_answer, None);
    }

    #[test]
    fn rtp_phases_fold_discarded_answer_media_and_use_the_retry_sessions_own_baseline() {
        let now = Instant::now();
        // A retry can open audio with early packets, with measured silence, or
        // negotiate audio only after the answer. Its counters start at zero.
        for (boundary, expected_before, expected_after) in [
            (Some(traffic(3, 2, 1)), counts(13, 13, 3), counts(4, 6, 1)),
            (Some(active()), counts(10, 11, 2), counts(7, 8, 2)),
            (None, counts(10, 11, 2), counts(7, 8, 2)),
        ] {
            let mut trace = CallMediaTrace::new(now);
            trace.observe(now, traffic(1, 2, 0));
            let mut failed_attempt = traffic(10, 11, 2);
            failed_attempt.output_callbacks = 5;
            trace.discard_pre_answer_session(now + OBSERVATION_INTERVAL, failed_attempt);

            let answer_at = now + Duration::from_secs(10);
            trace.mark_connected(answer_at, boundary);
            let mut final_read = traffic(7, 8, 2);
            final_read.input_callbacks = 1;
            final_read.output_callbacks = 2;
            trace.finish(answer_at + Duration::from_millis(100), Some(final_read));
            assert_eq!(trace.rtp_phases().before_answer, Some(expected_before));
            assert_eq!(trace.rtp_phases().after_answer, Some(expected_after));

            let samples = trace.samples();
            let final_sample = samples.last().unwrap();
            assert_eq!(
                (
                    final_sample.rx_packets,
                    final_sample.tx_packets,
                    final_sample.network_gap_frames
                ),
                (17, 19, 4)
            );
            assert_eq!(
                (final_sample.input_callbacks, final_sample.output_callbacks),
                (1, 7)
            );
            assert!(!final_sample
                .issues
                .contains(&CallMediaIssue::MicrophoneCapture));
        }
    }

    #[test]
    fn rtp_phases_keep_discarded_sessions_when_the_call_ends_without_a_retry() {
        let now = Instant::now();
        let mut trace = CallMediaTrace::new(now);
        trace.discard_pre_answer_session(now, traffic(4, 5, 1));
        trace.discard_pre_answer_session(now + OBSERVATION_INTERVAL, traffic(6, 4, 0));
        trace.finish(now + SAMPLE_INTERVAL, None);
        trace.discard_pre_answer_session(now + SAMPLE_INTERVAL, traffic(100, 100, 1));
        assert_eq!(trace.rtp_phases().before_answer, Some(counts(10, 9, 1)));
        assert_eq!(trace.rtp_phases().after_answer, None);
        let last = trace.samples().pop().unwrap();
        assert_eq!(
            (last.elapsed_ms, last.rx_packets, last.tx_packets),
            (1000, 10, 9)
        );
        assert!(!last.final_sample);
    }

    #[test]
    fn rtp_phases_survive_jitter_reset_and_sample_eviction() {
        use crate::rtp::jitter::JitterBuffer;

        let now = Instant::now();
        let mut trace = CallMediaTrace::new(now);
        let mut jitter = JitterBuffer::new(Default::default());
        jitter.push_slice(1, 160, 1, &[0; 160]);
        let mut snapshot = active();
        snapshot.jitter_stats = jitter.stats();
        trace.observe(now, snapshot);
        trace.mark_connected(now, Some(snapshot));

        jitter.reset();
        snapshot.is_held = true;
        snapshot.jitter_stats = jitter.stats();
        trace.observe(now + SAMPLE_INTERVAL, snapshot);
        jitter.push_slice(2, 320, 1, &[0; 160]);
        snapshot.is_held = false;
        snapshot.jitter_stats = jitter.stats();
        trace.finish(now + HISTORY_WINDOW + SAMPLE_INTERVAL * 2, Some(snapshot));
        assert!(trace.truncated());
        assert_eq!(trace.samples().len(), 1);
        assert_eq!(trace.rtp_phases().before_answer, Some(counts(1, 0, 0)));
        assert_eq!(trace.rtp_phases().after_answer, Some(counts(1, 0, 0)));
    }

    #[test]
    fn callback_counters_do_not_claim_a_device_available_before_confirmation() {
        let telemetry = AudioTelemetry::default();
        telemetry.observe_output();
        assert_eq!(telemetry.output_callbacks.load(Ordering::Relaxed), 1);
        assert!(telemetry.input_unavailable.load(Ordering::Relaxed));
        assert!(telemetry.output_unavailable.load(Ordering::Relaxed));
    }

    #[test]
    fn first_snapshot_is_a_baseline_and_stalls_require_elapsed_grace() {
        let now = Instant::now();
        let mut observer = QualityObserver::new(now);
        assert!(observer
            .observe(now + Duration::from_secs(60), active())
            .is_empty());
        assert!(observer
            .observe(now + Duration::from_secs(62), active())
            .is_empty());
        assert_eq!(
            observer.observe(now + Duration::from_secs(63), active()),
            vec![
                CallMediaIssue::NoIncomingRtp,
                CallMediaIssue::NoOutgoingRtp,
                CallMediaIssue::MicrophoneCapture
            ]
        );
    }

    #[test]
    fn healthy_silent_microphone_is_not_a_capture_problem_but_playback_stall_is() {
        let now = Instant::now();
        let mut observer = QualityObserver::new(now);
        let mut snapshot = active();
        observer.observe(now, snapshot);
        snapshot.input_callbacks = 100;
        snapshot.tx_packets = 100;
        snapshot.jitter_stats.packets_accepted = 100;
        snapshot.uplink_peak_dbfs = Some(-96.0);
        assert_eq!(
            observer.observe(now + GRACE, snapshot),
            vec![CallMediaIssue::PlaybackStalled]
        );
        snapshot.output_callbacks = 1;
        assert!(observer.observe(now + GRACE, snapshot).is_empty());
    }

    #[test]
    fn hold_mute_zero_volume_and_unnegotiated_media_do_not_create_false_stalls() {
        let now = Instant::now();
        let mut snapshot = active();
        snapshot.is_held = true;
        let mut observer = QualityObserver::new(now);
        observer.observe(now, snapshot);
        assert!(observer.observe(now + GRACE, snapshot).is_empty());
        let mut snapshot = active();
        snapshot.is_muted = true;
        snapshot.speaker_muted = true;
        snapshot.rx_media_expected = false;
        let mut observer = QualityObserver::new(now);
        observer.observe(now, snapshot);
        assert!(observer.observe(now + GRACE, snapshot).is_empty());
        snapshot.is_muted = false;
        snapshot.input_enabled = false;
        observer.observe(now + GRACE, snapshot);
        assert!(observer.observe(now + 2 * GRACE, snapshot).is_empty());
        snapshot = active();
        snapshot.has_remote_addr = false;
        observer.observe(now + 2 * GRACE, snapshot);
        assert!(observer.observe(now + 3 * GRACE, snapshot).is_empty());
    }

    #[test]
    fn new_device_epoch_resets_stalls_and_unavailable_devices_have_their_own_grace() {
        let now = Instant::now();
        let mut observer = QualityObserver::new(now);
        let mut snapshot = active();
        observer.observe(now, snapshot);
        snapshot.capture_epoch += 1;
        snapshot.playout_epoch += 1;
        snapshot.input_device_available = false;
        assert!(observer.observe(now + GRACE, snapshot).is_empty());
        let issues = observer.observe(now + 2 * GRACE, snapshot);
        assert!(issues.contains(&CallMediaIssue::InputDevice));
        assert!(!issues.contains(&CallMediaIssue::OutputDevice));
        snapshot.input_device_available = true;
        assert!(!observer
            .observe(now + 2 * GRACE, snapshot)
            .contains(&CallMediaIssue::InputDevice));
    }

    #[test]
    fn packet_loss_buffer_pressure_and_rejected_packets_remain_distinct() {
        let now = Instant::now();
        let mut observer = QualityObserver::new(now);
        let mut snapshot = active();
        observer.observe(now, snapshot);
        snapshot.jitter_stats.network_gap_frames = 1;
        snapshot.jitter_stats.packets_accepted = 1;
        snapshot.input_starvation_frames = 1;
        snapshot.output_underruns = 1;
        snapshot.tx_would_block = 1;
        snapshot.rx_wrong_payloads = 1;
        assert_eq!(
            observer.observe(now + Duration::from_secs(1), snapshot),
            vec![
                CallMediaIssue::InputBuffer,
                CallMediaIssue::OutputBuffer,
                CallMediaIssue::NetworkLoss,
                CallMediaIssue::SendError,
                CallMediaIssue::ReceiveContract
            ]
        );
        // A counter reset is not a huge new delta.
        assert!(observer
            .observe(now + Duration::from_secs(1), active())
            .is_empty());
    }

    #[test]
    fn report_samples_one_calls_counters_on_schedule_and_once_at_teardown() {
        let now = Instant::now();
        let mut trace = CallMediaTrace::new(now);
        let mut snapshot = active();
        assert!(trace.due(now));
        trace.observe(now, snapshot);
        snapshot.tx_packets = 1;
        snapshot.input_callbacks = 1;
        snapshot.output_callbacks = 1;
        snapshot.jitter_stats.packets_accepted = 1;
        snapshot.jitter_stats.network_gap_frames = 1;
        trace.observe(now + OBSERVATION_INTERVAL, snapshot);
        assert!(!trace.due(now + Duration::from_millis(1500)));
        assert!(trace.due(now + 2 * OBSERVATION_INTERVAL));
        assert_eq!(trace.samples().len(), 1);
        snapshot.tx_packets = 10;
        snapshot.input_callbacks = 12;
        snapshot.output_callbacks = 15;
        snapshot.jitter_stats.packets_accepted = 4;
        trace.observe(now + SAMPLE_INTERVAL, snapshot);
        trace.finish(now + SAMPLE_INTERVAL, Some(snapshot));
        trace.finish(now + Duration::from_secs(6), Some(active()));
        trace.observe(now + Duration::from_secs(60), active());
        assert!(!trace.due(now + Duration::from_secs(60)));
        let samples = trace.samples();
        assert_eq!(samples.len(), 2);
        let last = &samples[1];
        assert!(last.final_sample && last.rx_expected && last.tx_expected);
        assert_eq!(
            (last.elapsed_ms, last.rx_packets, last.tx_packets),
            (5000, 4, 10)
        );
        assert_eq!(
            (
                last.input_callbacks,
                last.output_callbacks,
                last.network_gap_frames
            ),
            (12, 15, 1)
        );
        assert_eq!(last.issues, vec![CallMediaIssue::NetworkLoss]);
        assert!(!trace.truncated());
    }

    #[test]
    fn recovered_rtp_and_device_outages_survive_until_the_interval_is_saved() {
        let now = Instant::now();
        let mut trace = CallMediaTrace::new(now);
        let mut snapshot = active();
        trace.observe(now, snapshot);
        for second in 1..=10 {
            snapshot.output_callbacks += 1;
            snapshot.tx_packets += 1;
            snapshot.input_device_available = second >= 5;
            if second >= 5 {
                snapshot.input_callbacks += 1;
                snapshot.jitter_stats.packets_accepted += 1;
            }
            trace.observe(now + second * OBSERVATION_INTERVAL, snapshot);
        }
        let samples = trace.samples();
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[1].elapsed_ms, 5_000);
        assert_eq!(samples[1].rx_packets, 1);
        assert_eq!(
            samples[1].issues,
            [
                CallMediaIssue::NoIncomingRtp,
                CallMediaIssue::MicrophoneCapture,
                CallMediaIssue::InputDevice
            ]
        );
        assert!(samples[2].issues.is_empty());
    }

    #[test]
    fn short_final_interval_detects_stalled_rtp_after_early_progress() {
        let now = Instant::now();
        let mut trace = CallMediaTrace::new(now);
        let mut snapshot = active();
        trace.observe(now, snapshot);
        snapshot.jitter_stats.packets_accepted = 20;
        for second in 1..=3 {
            snapshot.input_callbacks += 1;
            snapshot.output_callbacks += 1;
            snapshot.tx_packets += 1;
            trace.observe(now + second * OBSERVATION_INTERVAL, snapshot);
        }
        trace.finish(now + Duration::from_millis(4100), Some(snapshot));
        let samples = trace.samples();
        assert_eq!(samples.len(), 2);
        assert!(samples[1].final_sample);
        assert_eq!(samples[1].elapsed_ms, 4100);
        assert_eq!(samples[1].issues, [CallMediaIssue::NoIncomingRtp]);
    }

    #[test]
    fn report_preserves_missing_final_and_distinguishes_measured_zero() {
        let now = Instant::now();
        let end = now + Duration::from_millis(400);
        let mut absent = CallMediaTrace::new(now);
        absent.finish(end, None);
        assert!(absent.samples().is_empty());
        let mut short = CallMediaTrace::new(now);
        short.finish(end, Some(active()));
        let samples = short.samples();
        assert_eq!(samples.len(), 1);
        assert_eq!((samples[0].elapsed_ms, samples[0].rx_packets), (400, 0));
        assert!(samples[0].final_sample && samples[0].issues.is_empty());
        let mut earlier = CallMediaTrace::new(now);
        earlier.observe(now, active());
        earlier.finish(end, None);
        assert!(!earlier.samples()[0].final_sample);
        assert_eq!(earlier.samples()[0].elapsed_ms, 0);
        let mut partial = CallMediaTrace::new(now);
        partial.observe(now, active());
        partial.observe(now + Duration::from_secs(3), active());
        partial.finish(now + Duration::from_secs(4), None);
        let samples = partial.samples();
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[1].elapsed_ms, 3000);
        assert!(!samples[1].final_sample);
        assert!(samples[1].issues.contains(&CallMediaIssue::NoIncomingRtp));
    }

    #[test]
    fn report_retains_the_recent_window_without_filling_in_missing_intervals() {
        let now = Instant::now();
        let mut trace = CallMediaTrace::new(now);
        for n in 0..=50 {
            trace.observe(now + SAMPLE_INTERVAL * n, active());
        }
        let samples = trace.samples();
        assert_eq!(samples.len(), MAX_SAMPLES);
        assert_eq!(samples.first().unwrap().elapsed_ms, 70_000);
        assert_eq!(samples.last().unwrap().elapsed_ms, 250_000);
        assert!(trace.truncated());
        trace.finish(now + Duration::from_secs(600), Some(active()));
        let samples = trace.samples();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].elapsed_ms, 600_000);
        assert!(samples[0].final_sample);
    }

    #[test]
    fn report_keeps_calls_independent_and_respects_hold_and_mute() {
        let now = Instant::now();
        let mut first = CallMediaTrace::new(now);
        let mut second = CallMediaTrace::new(now);
        let mut muted = active();
        muted.is_muted = true;
        first.observe(now, active());
        second.observe(now, muted);
        first.observe(now + SAMPLE_INTERVAL, active());
        second.observe(now + SAMPLE_INTERVAL, muted);
        assert!(first.samples()[1]
            .issues
            .contains(&CallMediaIssue::MicrophoneCapture));
        assert_eq!(
            second.samples()[1].issues,
            vec![CallMediaIssue::NoIncomingRtp]
        );
        let mut held = muted;
        held.is_held = true;
        second.finish(now + 2 * SAMPLE_INTERVAL, Some(held));
        let sample = second.samples().pop().unwrap();
        assert!(sample.held && sample.muted && sample.issues.is_empty());
        assert!(!sample.rx_expected && !sample.tx_expected);
    }
}
