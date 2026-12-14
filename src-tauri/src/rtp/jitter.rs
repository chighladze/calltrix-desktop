//! Fixed-capacity adaptive jitter buffer for 20 ms RTP audio frames.
//!
//! Storage is allocated once in [`JitterBuffer::new`]. Removing a frame only
//! marks its slot vacant, so the production `pop_into()` path does not free a
//! map node or a per-frame sample allocation.

const MAX_MISORDER_FRAMES: i64 = 100;
const MAX_DROPOUT_FRAMES: i64 = 3_000;
const REBUFFER_AFTER_UNAVAILABLE_FRAMES: u8 = 3;
const STABLE_DECREASE_FRAMES: u32 = 250;
const QUIET_DISCARD_THRESHOLD: i32 = 256;
/// A candidate source must provide its sequential successor within five
/// nominal packet intervals (100 ms for 20 ms G.711). A source that resumes
/// after a longer silence simply starts fresh probation with its next packet.
const SSRC_PROBATION_MAX_FRAME_INTERVALS: u64 = 5;
/// Legacy callers do not provide a receive timestamp. Anchor their synthetic
/// receive clock one full RTP timestamp cycle above the packet timestamp so
/// even a packet reordered across zero remains representable as `u64`.
#[allow(dead_code)]
const SYNTHETIC_ARRIVAL_EPOCH: i128 = 1_i128 << 32;
/// Five milliseconds at the 8 kHz G.711 clock. The configured frame can be
/// shorter in tests, so every use clamps this to the actual output length.
const PLC_CROSSFADE_SAMPLES: usize = 40;

/// Configuration for the jitter buffer.
#[derive(Debug, Clone, Copy)]
pub struct JitterConfig {
    /// Minimum startup/recovery prefetch in frames.
    pub min_depth: u16,
    /// Maximum number of decoded frames retained at once.
    pub max_depth: u16,
    /// Samples in one playout frame (160 for G.711 at 20 ms).
    pub frame_size: usize,
}

impl Default for JitterConfig {
    fn default() -> Self {
        Self {
            min_depth: 3,
            max_depth: 10,
            frame_size: 160,
        }
    }
}

/// Cumulative counters plus the current adaptive state.
///
/// `packets_lost` is retained for the existing diagnostics contract and has
/// the same meaning as `network_gap_frames`. `underruns` is retained as the
/// number of frames for which PLC was generated. Neither counter includes
/// startup prefetch, rebuffer silence, or intentional/capacity discards.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct JitterStats {
    pub packets_received: u32,
    pub packets_accepted: u32,
    pub packets_played: u32,
    pub packets_lost: u32,
    pub packets_late: u32,
    pub packets_duplicate: u32,
    pub underruns: u32,
    pub current_depth: u16,
    pub target_depth: u16,
    pub network_gap_frames: u32,
    pub plc_generated: u32,
    pub empty_frames: u32,
    pub prefetch_frames: u32,
    pub rebuffer_events: u32,
    pub rebuffer_frames: u32,
    pub capacity_discards: u32,
    pub intentional_discards: u32,
    pub stream_resets: u32,
    pub manual_resets: u32,
    pub ssrc_switches: u32,
    /// RFC3550 interarrival jitter in RTP timestamp units (8 kHz for G.711).
    pub rfc_jitter: u32,
    /// Highest RFC3550 interarrival jitter observed during this call.
    pub rfc_jitter_peak: u32,
}

/// Why the current playout frame was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JitterPopOutcome {
    /// A queued RTP frame was played normally.
    Normal,
    /// The expected sequence was absent while a later frame was queued; PLC
    /// was generated for the confirmed playout gap.
    Missing,
    /// Initial startup prefetch has not reached the adaptive target yet.
    Prefetch,
    /// Playback was active but the queue was empty; PLC was generated.
    Empty,
    /// One quiet queued frame was deliberately skipped while safely reducing
    /// excess latency, and the following real frame was played.
    IntentionalDiscard,
    /// Playback is waiting for enough frames after repeated unavailability or
    /// capacity pressure.
    Rebuffer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BufferPhase {
    InitialPrefetch,
    Playing,
    Rebuffering,
}

struct FrameSlot {
    occupied: bool,
    extended_sequence: i64,
    _timestamp: u32,
    samples: Box<[i16]>,
}

/// One preallocated packet retained while a new RTP source proves continuity.
///
/// Keeping probation outside `slots` prevents an unconfirmed source from
/// disturbing the active stream or its interarrival-jitter estimator.
struct SsrcCandidate {
    ssrc: Option<u32>,
    sequence: u16,
    timestamp: u32,
    arrival_clock_ticks: u64,
    samples: Box<[i16]>,
}

impl SsrcCandidate {
    fn new(frame_size: usize) -> Self {
        Self {
            ssrc: None,
            sequence: 0,
            timestamp: 0,
            arrival_clock_ticks: 0,
            samples: vec![0; frame_size].into_boxed_slice(),
        }
    }
}

/// RFC3550 A.8 interarrival-jitter estimator.
///
/// `jitter_q4` stores sixteen times the jitter value. This preserves the
/// fractional part while keeping the receive hot path integer-only:
///
/// `J += (|D| - J) / 16`
///
/// becomes `J_q4 += |D| - round(J_q4 / 16)`.
#[derive(Default)]
struct InterarrivalJitter {
    previous_transit: Option<i128>,
    timestamp_reference: Option<i64>,
    jitter_q4: u64,
}

impl InterarrivalJitter {
    fn observe(&mut self, timestamp: u32, arrival_clock_ticks: u64) -> u32 {
        let extended_timestamp = self
            .timestamp_reference
            .map_or(timestamp as i64, |reference| {
                extend_timestamp(timestamp, reference)
            });
        self.timestamp_reference = Some(
            self.timestamp_reference
                .map_or(extended_timestamp, |reference| {
                    reference.max(extended_timestamp)
                }),
        );

        let transit = i128::from(arrival_clock_ticks) - i128::from(extended_timestamp);
        if let Some(previous_transit) = self.previous_transit {
            let transit_delta = transit.abs_diff(previous_transit).min(u128::from(u64::MAX)) as u64;
            let rounded_sixteenth = self.jitter_q4.saturating_add(8) >> 4;
            self.jitter_q4 = self
                .jitter_q4
                .saturating_add(transit_delta)
                .saturating_sub(rounded_sixteenth);
        }
        self.previous_transit = Some(transit);

        (self.jitter_q4.saturating_add(8) >> 4).min(u64::from(u32::MAX)) as u32
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

impl FrameSlot {
    fn new(frame_size: usize) -> Self {
        Self {
            occupied: false,
            extended_sequence: 0,
            _timestamp: 0,
            samples: vec![0; frame_size].into_boxed_slice(),
        }
    }
}

/// Adaptive RTP jitter buffer with wrap-aware sequence ordering.
pub struct JitterBuffer {
    config: JitterConfig,
    slots: Vec<FrameSlot>,
    depth: usize,
    play_sequence: Option<i64>,
    /// Lowest sequence that has not already consumed a playout tick. Unlike
    /// `play_sequence`, this survives ordinary rebuffering so delayed packets
    /// cannot rewind audio that the user has already heard.
    playout_floor: Option<i64>,
    highest_sequence: Option<i64>,
    last_frame: Box<[i16]>,
    last_frame_valid: bool,
    /// True after at least one PLC frame and until the next real frame has
    /// completed its short recovery crossfade.
    plc_active: bool,
    /// Last sample actually handed to playout. This is deliberately separate
    /// from `last_frame`, which remains the real frame used as the PLC source.
    last_output_sample: i16,
    last_output_sample_valid: bool,
    phase: BufferPhase,
    stats: JitterStats,
    consecutive_unavailable: u8,
    current_ssrc: Option<u32>,
    ssrc_candidate: SsrcCandidate,
    target_depth: usize,
    accepted_since_pop: usize,
    stable_playout_frames: u32,
    pending_shrink: bool,
    /// A suspicious sequence jump is accepted as a restart only when the next
    /// packet continues the new sequence, avoiding a reset on one stray packet.
    restart_candidate_next: Option<u16>,
    interarrival_jitter: InterarrivalJitter,
    /// Timestamp-cycle reference used only by the compatibility wrappers that
    /// synthesize a zero-jitter receive clock.
    #[allow(dead_code)]
    synthetic_timestamp_reference: Option<i64>,
}

impl JitterBuffer {
    pub fn new(mut config: JitterConfig) -> Self {
        config.max_depth = config.max_depth.max(1);
        config.min_depth = config.min_depth.clamp(1, config.max_depth);
        config.frame_size = config.frame_size.max(1);

        let target_depth = config.min_depth as usize;
        let frame_size = config.frame_size;
        let slots = (0..config.max_depth)
            .map(|_| FrameSlot::new(config.frame_size))
            .collect();
        let stats = JitterStats {
            target_depth: config.min_depth,
            ..JitterStats::default()
        };

        Self {
            config,
            slots,
            depth: 0,
            play_sequence: None,
            playout_floor: None,
            highest_sequence: None,
            last_frame: vec![0; frame_size].into_boxed_slice(),
            last_frame_valid: false,
            plc_active: false,
            last_output_sample: 0,
            last_output_sample_valid: false,
            phase: BufferPhase::InitialPrefetch,
            stats,
            consecutive_unavailable: 0,
            current_ssrc: None,
            ssrc_candidate: SsrcCandidate::new(frame_size),
            target_depth,
            accepted_since_pop: 0,
            stable_playout_frames: 0,
            pending_shrink: false,
            restart_candidate_next: None,
            interarrival_jitter: InterarrivalJitter::default(),
            synthetic_timestamp_reference: None,
        }
    }

    /// Compatibility wrapper for callers that own a decoded frame.
    ///
    /// The frame is copied into preallocated storage through [`Self::push_slice`]
    /// and the supplied `Vec` is then dropped on the receive thread, never by
    /// the playout path.
    #[allow(dead_code)]
    pub fn push(&mut self, sequence: u16, timestamp: u32, ssrc: u32, samples: Vec<i16>) {
        self.push_slice(sequence, timestamp, ssrc, &samples);
    }

    /// Copy one decoded RTP frame into a preallocated jitter-buffer slot.
    ///
    /// This is the allocation-free receive path for callers that reuse their
    /// own decode buffer. Short frames are zero-padded and oversized frames are
    /// truncated to the configured frame size, matching [`Self::push`].
    #[allow(dead_code)]
    pub fn push_slice(&mut self, sequence: u16, timestamp: u32, ssrc: u32, samples: &[i16]) {
        let arrival_clock_ticks = self.synthetic_arrival_clock(timestamp);
        self.push_slice_at(sequence, timestamp, ssrc, arrival_clock_ticks, samples);
    }

    /// Copy a decoded RTP frame while observing its receive time.
    ///
    /// `arrival_clock_ticks` must use the same clock rate as the RTP timestamp
    /// (8 kHz for G.711) and should be monotonic. The method performs no heap
    /// allocation and updates the RFC3550 interarrival-jitter estimator only
    /// after the packet has passed source, restart, late, and duplicate checks.
    pub fn push_slice_at(
        &mut self,
        sequence: u16,
        timestamp: u32,
        ssrc: u32,
        arrival_clock_ticks: u64,
        samples: &[i16],
    ) {
        self.stats.packets_received = self.stats.packets_received.saturating_add(1);

        if let Some(current) = self.current_ssrc {
            if ssrc != current {
                if !self.ssrc_candidate_is_confirmed(sequence, timestamp, ssrc, arrival_clock_ticks)
                {
                    self.start_ssrc_candidate(
                        sequence,
                        timestamp,
                        ssrc,
                        arrival_clock_ticks,
                        samples,
                    );
                    return;
                }

                self.current_ssrc = Some(ssrc);
                self.stats.ssrc_switches = self.stats.ssrc_switches.saturating_add(1);
                self.reset_for_stream_change();
                self.accept_ssrc_candidate();
                self.ssrc_candidate.ssrc = None;
            } else {
                // Any packet from the active source disproves an outstanding
                // candidate, even if that candidate used a previously active
                // SSRC.
                self.ssrc_candidate.ssrc = None;
            }
        } else {
            self.current_ssrc = Some(ssrc);
            self.ssrc_candidate.ssrc = None;
        }

        let mut extended = self.highest_sequence.map_or(sequence as i64, |reference| {
            extend_sequence(sequence, reference)
        });

        if self.is_suspicious_jump(extended) {
            if self.restart_candidate_next == Some(sequence) {
                self.stats.stream_resets = self.stats.stream_resets.saturating_add(1);
                self.reset_for_stream_change();
                extended = sequence as i64;
            } else {
                self.restart_candidate_next = Some(sequence.wrapping_add(1));
                if self
                    .playout_floor
                    .or(self.play_sequence)
                    .is_some_and(|floor| extended < floor)
                {
                    self.stats.packets_late = self.stats.packets_late.saturating_add(1);
                }
                return;
            }
        } else {
            self.restart_candidate_next = None;
        }

        if let Some(playout_floor) = self.playout_floor.or(self.play_sequence) {
            if extended < playout_floor {
                self.stats.packets_late = self.stats.packets_late.saturating_add(1);
                self.increase_target_by(1);
                return;
            }
        }

        let slot_index = self.slot_index(extended);
        if self.slots[slot_index].occupied {
            let stored_sequence = self.slots[slot_index].extended_sequence;
            if stored_sequence == extended {
                self.stats.packets_duplicate = self.stats.packets_duplicate.saturating_add(1);
                return;
            }

            if stored_sequence > extended {
                self.stats.capacity_discards = self.stats.capacity_discards.saturating_add(1);
                return;
            }

            self.discard_for_capacity(slot_index);
        } else if self.depth == self.slots.len() {
            let Some((oldest_index, oldest_sequence)) = self.earliest_slot() else {
                return;
            };
            if oldest_sequence > extended {
                self.stats.capacity_discards = self.stats.capacity_discards.saturating_add(1);
                return;
            }
            self.discard_for_capacity(oldest_index);
        }

        let slot = &mut self.slots[slot_index];
        slot.samples.fill(0);
        let copy_len = samples.len().min(self.config.frame_size);
        slot.samples[..copy_len].copy_from_slice(&samples[..copy_len]);
        slot.occupied = true;
        slot.extended_sequence = extended;
        slot._timestamp = timestamp;
        self.depth += 1;
        self.highest_sequence = Some(
            self.highest_sequence
                .map_or(extended, |highest| highest.max(extended)),
        );
        self.accepted_since_pop = self.accepted_since_pop.saturating_add(1);
        self.stats.packets_accepted = self.stats.packets_accepted.saturating_add(1);
        self.observe_interarrival_jitter(timestamp, arrival_clock_ticks);
        self.sync_live_stats();
    }

    /// Allocate a convenience result and delegate to the canonical pop path.
    #[allow(dead_code)]
    pub fn pop(&mut self) -> Vec<i16> {
        let mut output = Vec::with_capacity(self.config.frame_size);
        let _ = self.pop_into(&mut output);
        output
    }

    /// Write exactly `frame_size` samples and return the playout cause.
    ///
    /// The caller should reserve at least `frame_size` elements once before
    /// repeated calls when allocation-free steady-state operation is needed.
    pub fn pop_into(&mut self, output: &mut Vec<i16>) -> JitterPopOutcome {
        output.clear();
        self.observe_arrival_burst();

        match self.phase {
            BufferPhase::InitialPrefetch => {
                if !self.start_playback_if_ready() {
                    self.write_silence(output);
                    self.stats.prefetch_frames = self.stats.prefetch_frames.saturating_add(1);
                    self.sync_live_stats();
                    return JitterPopOutcome::Prefetch;
                }
            }
            BufferPhase::Rebuffering => {
                if !self.start_playback_if_ready() {
                    self.write_silence(output);
                    self.stats.rebuffer_frames = self.stats.rebuffer_frames.saturating_add(1);
                    self.sync_live_stats();
                    return JitterPopOutcome::Rebuffer;
                }
            }
            BufferPhase::Playing => {}
        }

        let expected = self
            .play_sequence
            .or_else(|| self.earliest_slot().map(|(_, sequence)| sequence))
            .unwrap_or(0);
        self.play_sequence = Some(expected);

        if self.pending_shrink && self.can_safely_discard(expected) {
            let discarded_index = self.slot_index(expected);
            let _ = self.vacate_slot(discarded_index);
            self.stats.intentional_discards = self.stats.intentional_discards.saturating_add(1);
            let next_sequence = expected + 1;
            let played = self.take_slot_into(next_sequence, output);
            debug_assert!(played);
            self.play_sequence = Some(next_sequence + 1);
            self.playout_floor = Some(next_sequence + 1);
            self.pending_shrink = false;
            self.stable_playout_frames = 0;
            self.record_normal_frame(output);
            self.sync_live_stats();
            return JitterPopOutcome::IntentionalDiscard;
        }

        if self.take_slot_into(expected, output) {
            self.play_sequence = Some(expected + 1);
            self.playout_floor = Some(expected + 1);
            self.record_normal_frame(output);
            self.record_stable_playout();
            self.sync_live_stats();
            return JitterPopOutcome::Normal;
        }

        let gap_confirmed = self.has_sequence_after(expected);
        if gap_confirmed {
            self.stats.network_gap_frames = self.stats.network_gap_frames.saturating_add(1);
            self.stats.packets_lost = self.stats.packets_lost.saturating_add(1);
        } else {
            self.stats.empty_frames = self.stats.empty_frames.saturating_add(1);
        }

        self.consecutive_unavailable = self.consecutive_unavailable.saturating_add(1);
        self.stable_playout_frames = 0;
        self.pending_shrink = false;
        self.increase_target_by(1);
        self.generate_plc_into(output);
        self.play_sequence = Some(expected + 1);
        self.playout_floor = Some(expected + 1);

        if self.consecutive_unavailable >= REBUFFER_AFTER_UNAVAILABLE_FRAMES {
            self.enter_rebuffering();
            self.stats.rebuffer_frames = self.stats.rebuffer_frames.saturating_add(1);
            self.sync_live_stats();
            JitterPopOutcome::Rebuffer
        } else {
            self.sync_live_stats();
            if gap_confirmed {
                JitterPopOutcome::Missing
            } else {
                JitterPopOutcome::Empty
            }
        }
    }

    /// Clear queued media and adaptive state while keeping cumulative stats.
    pub fn reset(&mut self) {
        self.stats.manual_resets = self.stats.manual_resets.saturating_add(1);
        self.ssrc_candidate.ssrc = None;
        self.reset_media_state_preserving_sequence();
    }

    pub fn stats(&self) -> JitterStats {
        self.stats
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.depth == 0
    }

    #[allow(dead_code)]
    pub fn depth(&self) -> usize {
        self.depth
    }

    fn is_suspicious_jump(&self, extended: i64) -> bool {
        if let Some(playout_floor) = self.playout_floor.or(self.play_sequence) {
            let delta = extended - playout_floor;
            let practical_limit = (self.slots.len() as i64 * 8).max(64);
            let forward_limit = MAX_DROPOUT_FRAMES.min(practical_limit);
            return !(-MAX_MISORDER_FRAMES..=forward_limit).contains(&delta);
        }

        self.highest_sequence.is_some_and(|highest| {
            let delta = extended - highest;
            let practical_limit = (self.slots.len() as i64 * 8).max(64);
            let forward_limit = MAX_DROPOUT_FRAMES.min(practical_limit);
            !(-MAX_MISORDER_FRAMES..=forward_limit).contains(&delta)
        })
    }

    fn reset_for_stream_change(&mut self) {
        self.reset_media_state();
        self.phase = BufferPhase::Rebuffering;
        self.stats.rebuffer_events = self.stats.rebuffer_events.saturating_add(1);
    }

    /// Clear playout state without allowing packets from before a local
    /// hold/direction transition to become the new start of the same stream.
    /// A confirmed sequence restart still uses `reset_for_stream_change()` and
    /// intentionally drops this watermark.
    fn reset_media_state_preserving_sequence(&mut self) {
        let next_after_highest = self
            .highest_sequence
            .map(|sequence| sequence.saturating_add(1));
        let sequence_floor = [self.playout_floor, self.play_sequence, next_after_highest]
            .into_iter()
            .flatten()
            .max();

        self.reset_media_state();
        self.playout_floor = sequence_floor;
        self.highest_sequence = sequence_floor.map(|floor| floor.saturating_sub(1));
    }

    fn start_ssrc_candidate(
        &mut self,
        sequence: u16,
        timestamp: u32,
        ssrc: u32,
        arrival_clock_ticks: u64,
        samples: &[i16],
    ) {
        self.ssrc_candidate.samples.fill(0);
        let copy_len = samples.len().min(self.config.frame_size);
        self.ssrc_candidate.samples[..copy_len].copy_from_slice(&samples[..copy_len]);
        self.ssrc_candidate.ssrc = Some(ssrc);
        self.ssrc_candidate.sequence = sequence;
        self.ssrc_candidate.timestamp = timestamp;
        self.ssrc_candidate.arrival_clock_ticks = arrival_clock_ticks;
    }

    fn ssrc_candidate_is_confirmed(
        &self,
        sequence: u16,
        timestamp: u32,
        ssrc: u32,
        arrival_clock_ticks: u64,
    ) -> bool {
        if self.ssrc_candidate.ssrc != Some(ssrc)
            || sequence != self.ssrc_candidate.sequence.wrapping_add(1)
            || arrival_clock_ticks < self.ssrc_candidate.arrival_clock_ticks
        {
            return false;
        }

        let maximum_age =
            (self.config.frame_size as u64).saturating_mul(SSRC_PROBATION_MAX_FRAME_INTERVALS);
        let age = arrival_clock_ticks - self.ssrc_candidate.arrival_clock_ticks;
        let expected_timestamp = self
            .ssrc_candidate
            .timestamp
            .wrapping_add(self.config.frame_size as u32);

        age <= maximum_age && timestamp == expected_timestamp
    }

    /// Admit the first probation packet after its successor confirmed the new
    /// source. A source switch has just emptied the regular slots, so this path
    /// cannot collide with queued media and performs no allocation.
    fn accept_ssrc_candidate(&mut self) {
        let extended = i64::from(self.ssrc_candidate.sequence);
        let slot_index = self.slot_index(extended);
        let slot = &mut self.slots[slot_index];
        debug_assert!(!slot.occupied);
        slot.samples.copy_from_slice(&self.ssrc_candidate.samples);
        slot.occupied = true;
        slot.extended_sequence = extended;
        slot._timestamp = self.ssrc_candidate.timestamp;
        self.depth = 1;
        self.highest_sequence = Some(extended);
        self.accepted_since_pop = self.accepted_since_pop.saturating_add(1);
        self.stats.packets_accepted = self.stats.packets_accepted.saturating_add(1);
        self.observe_interarrival_jitter(
            self.ssrc_candidate.timestamp,
            self.ssrc_candidate.arrival_clock_ticks,
        );
        self.sync_live_stats();
    }

    fn reset_media_state(&mut self) {
        for slot in &mut self.slots {
            slot.occupied = false;
        }
        self.depth = 0;
        self.play_sequence = None;
        self.playout_floor = None;
        self.highest_sequence = None;
        self.last_frame.fill(0);
        self.last_frame_valid = false;
        self.plc_active = false;
        self.last_output_sample = 0;
        self.last_output_sample_valid = false;
        self.phase = BufferPhase::InitialPrefetch;
        self.consecutive_unavailable = 0;
        self.target_depth = self.config.min_depth as usize;
        self.accepted_since_pop = 0;
        self.stable_playout_frames = 0;
        self.pending_shrink = false;
        self.restart_candidate_next = None;
        self.interarrival_jitter.reset();
        self.stats.rfc_jitter = 0;
        self.sync_live_stats();
    }

    #[allow(dead_code)]
    fn synthetic_arrival_clock(&mut self, timestamp: u32) -> u64 {
        let extended_timestamp = self
            .synthetic_timestamp_reference
            .map_or(timestamp as i64, |reference| {
                extend_timestamp(timestamp, reference)
            });
        self.synthetic_timestamp_reference = Some(extended_timestamp);

        (SYNTHETIC_ARRIVAL_EPOCH + i128::from(extended_timestamp)).clamp(0, i128::from(u64::MAX))
            as u64
    }

    fn observe_interarrival_jitter(&mut self, timestamp: u32, arrival_clock_ticks: u64) {
        let current = self
            .interarrival_jitter
            .observe(timestamp, arrival_clock_ticks);
        self.stats.rfc_jitter = current;
        self.stats.rfc_jitter_peak = self.stats.rfc_jitter_peak.max(current);

        // Four times the smoothed interarrival variation is a conservative,
        // bounded safety margin. Convert it to whole playout frames, then only raise the target here;
        // established burst/underrun growth and stable shrink remain authoritative.
        let frame_size = self.config.frame_size as u64;
        let four_jitter = u64::from(current).saturating_mul(4);
        let recommended_frames =
            four_jitter.saturating_add(frame_size.saturating_sub(1)) / frame_size;
        let recommended_frames = recommended_frames
            .min(self.slots.len() as u64)
            .max(u64::from(self.config.min_depth)) as usize;
        if recommended_frames > self.target_depth {
            self.set_target(recommended_frames);
            self.stable_playout_frames = 0;
            self.pending_shrink = false;
        }
    }

    fn discard_for_capacity(&mut self, slot_index: usize) {
        let discarded_sequence = self.vacate_slot(slot_index);
        self.stats.capacity_discards = self.stats.capacity_discards.saturating_add(1);
        self.stable_playout_frames = 0;
        self.pending_shrink = false;

        if self.phase == BufferPhase::Playing
            && discarded_sequence.is_some_and(|sequence| {
                self.play_sequence
                    .is_some_and(|play_sequence| sequence >= play_sequence)
            })
        {
            self.target_depth = self.slots.len();
            self.enter_rebuffering();
        }
    }

    fn enter_rebuffering(&mut self) {
        if self.phase != BufferPhase::Rebuffering {
            self.stats.rebuffer_events = self.stats.rebuffer_events.saturating_add(1);
        }
        self.phase = BufferPhase::Rebuffering;
        self.play_sequence = None;
        self.consecutive_unavailable = 0;
        self.stable_playout_frames = 0;
        self.pending_shrink = false;
    }

    fn start_playback_if_ready(&mut self) -> bool {
        self.discard_stale_slots();
        if self.depth < self.target_depth {
            return false;
        }
        let Some((_, earliest_sequence)) = self.earliest_slot() else {
            return false;
        };

        self.play_sequence = Some(earliest_sequence);
        self.phase = BufferPhase::Playing;
        self.consecutive_unavailable = 0;
        true
    }

    fn observe_arrival_burst(&mut self) {
        if self.accepted_since_pop > self.target_depth {
            self.set_target(self.accepted_since_pop.min(self.slots.len()));
        }
        self.accepted_since_pop = 0;
    }

    fn increase_target_by(&mut self, frames: usize) {
        self.set_target(
            self.target_depth
                .saturating_add(frames)
                .min(self.slots.len()),
        );
        self.stable_playout_frames = 0;
        self.pending_shrink = false;
    }

    fn set_target(&mut self, target: usize) {
        self.target_depth = target.clamp(self.config.min_depth as usize, self.slots.len());
        self.stats.target_depth = self.target_depth as u16;
    }

    fn record_stable_playout(&mut self) {
        if self.pending_shrink {
            self.stable_playout_frames = 0;
            return;
        }
        if self.depth.saturating_add(1) < self.target_depth {
            self.stable_playout_frames = 0;
            return;
        }

        self.stable_playout_frames = self.stable_playout_frames.saturating_add(1);
        if self.stable_playout_frames >= STABLE_DECREASE_FRAMES
            && self.target_depth > self.config.min_depth as usize
        {
            self.set_target(self.target_depth - 1);
            self.stable_playout_frames = 0;
            self.pending_shrink = true;
        }
    }

    fn record_normal_frame(&mut self, output: &mut [i16]) {
        if self.plc_active {
            // Preserve the unmodified RTP payload as the source for any later
            // concealment. Only the samples handed to playout are blended.
            self.last_frame.copy_from_slice(output);
            if self.last_output_sample_valid {
                crossfade_from(self.last_output_sample, output);
            }
            self.plc_active = false;
        } else {
            self.last_frame.copy_from_slice(output);
        }
        self.last_frame_valid = true;
        if let Some(&sample) = output.last() {
            self.last_output_sample = sample;
            self.last_output_sample_valid = true;
        }
        self.consecutive_unavailable = 0;
        self.stats.packets_played = self.stats.packets_played.saturating_add(1);
    }

    fn generate_plc_into(&mut self, output: &mut Vec<i16>) {
        output.resize(self.config.frame_size, 0);
        if self.last_frame_valid {
            let attenuation_percent = match self.consecutive_unavailable {
                1 => 90,
                2 => 70,
                3 => 40,
                _ => 0,
            };

            for (concealed, &source) in output.iter_mut().zip(self.last_frame.iter()) {
                *concealed = attenuate(source, attenuation_percent);
            }
        }

        if self.last_output_sample_valid {
            crossfade_from(self.last_output_sample, output);
        }
        if let Some(&sample) = output.last() {
            self.last_output_sample = sample;
            self.last_output_sample_valid = true;
        }
        self.plc_active = true;
        self.stats.plc_generated = self.stats.plc_generated.saturating_add(1);
        self.stats.underruns = self.stats.underruns.saturating_add(1);
    }

    fn write_silence(&mut self, output: &mut Vec<i16>) {
        output.resize(self.config.frame_size, 0);
        if self.plc_active && self.last_output_sample_valid {
            crossfade_from(self.last_output_sample, output);
        }
        if let Some(&sample) = output.last() {
            self.last_output_sample = sample;
            self.last_output_sample_valid = true;
        }
    }

    fn can_safely_discard(&self, sequence: i64) -> bool {
        if self.depth <= self.target_depth {
            return false;
        }
        let current_index = self.slot_index(sequence);
        let next_index = self.slot_index(sequence + 1);
        let current = &self.slots[current_index];
        let next = &self.slots[next_index];
        current.occupied
            && current.extended_sequence == sequence
            && next.occupied
            && next.extended_sequence == sequence + 1
            && current
                .samples
                .iter()
                .all(|&sample| i32::from(sample).abs() <= QUIET_DISCARD_THRESHOLD)
    }

    fn take_slot_into(&mut self, sequence: i64, output: &mut Vec<i16>) -> bool {
        let slot_index = self.slot_index(sequence);
        let slot = &mut self.slots[slot_index];
        if !slot.occupied || slot.extended_sequence != sequence {
            return false;
        }

        output.extend_from_slice(&slot.samples);
        slot.occupied = false;
        self.depth = self.depth.saturating_sub(1);
        true
    }

    fn vacate_slot(&mut self, slot_index: usize) -> Option<i64> {
        let slot = &mut self.slots[slot_index];
        if !slot.occupied {
            return None;
        }
        slot.occupied = false;
        self.depth = self.depth.saturating_sub(1);
        Some(slot.extended_sequence)
    }

    fn has_sequence_after(&self, sequence: i64) -> bool {
        self.slots
            .iter()
            .any(|slot| slot.occupied && slot.extended_sequence > sequence)
    }

    fn discard_stale_slots(&mut self) {
        let Some(playout_floor) = self.playout_floor else {
            return;
        };
        for index in 0..self.slots.len() {
            if self.slots[index].occupied && self.slots[index].extended_sequence < playout_floor {
                let _ = self.vacate_slot(index);
                self.stats.packets_late = self.stats.packets_late.saturating_add(1);
            }
        }
    }

    fn earliest_slot(&self) -> Option<(usize, i64)> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.occupied)
            .min_by_key(|(_, slot)| slot.extended_sequence)
            .map(|(index, slot)| (index, slot.extended_sequence))
    }

    fn slot_index(&self, sequence: i64) -> usize {
        sequence.rem_euclid(self.slots.len() as i64) as usize
    }

    fn sync_live_stats(&mut self) {
        self.stats.current_depth = self.depth as u16;
        self.stats.target_depth = self.target_depth as u16;
    }
}

fn extend_sequence(sequence: u16, reference: i64) -> i64 {
    let reference_low = reference as u16;
    let delta = sequence.wrapping_sub(reference_low) as i16 as i64;
    reference + delta
}

fn extend_timestamp(timestamp: u32, reference: i64) -> i64 {
    let reference_low = reference as u32;
    let delta = timestamp.wrapping_sub(reference_low) as i32 as i64;
    reference + delta
}

fn attenuate(sample: i16, percent: i32) -> i16 {
    ((i32::from(sample) * percent) / 100) as i16
}

/// Blend the first few samples from the exact previously emitted boundary
/// sample into the new signal. The final crossfade sample and everything after
/// it are bit-exact copies of the target signal.
fn crossfade_from(previous: i16, target: &mut [i16]) {
    let fade_len = target.len().min(PLC_CROSSFADE_SAMPLES);
    if fade_len == 0 {
        return;
    }
    if fade_len == 1 {
        target[0] = previous;
        return;
    }

    let denominator = (fade_len - 1) as i32;
    for (index, sample) in target[..fade_len].iter_mut().enumerate() {
        let target_weight = index as i32;
        let previous_weight = denominator - target_weight;
        let blended = i32::from(previous) * previous_weight + i32::from(*sample) * target_weight;
        *sample = (blended / denominator) as i16;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SSRC_A: u32 = 0x1111_1111;
    const SSRC_B: u32 = 0x2222_2222;

    #[derive(Debug, Clone, Copy)]
    enum TraceStep {
        Push {
            sequence: u16,
            value: i16,
            ssrc: u32,
        },
        Pop {
            outcome: JitterPopOutcome,
            first_sample: i16,
        },
        Reset,
    }

    fn config(min_depth: u16, max_depth: u16) -> JitterConfig {
        JitterConfig {
            min_depth,
            max_depth,
            frame_size: 160,
        }
    }

    fn push(jitter: &mut JitterBuffer, sequence: u16, value: i16, ssrc: u32) {
        jitter.push(sequence, sequence as u32 * 160, ssrc, vec![value; 160]);
        assert!(jitter.depth() <= jitter.config.max_depth as usize);
    }

    fn push_at(
        jitter: &mut JitterBuffer,
        sequence: u16,
        timestamp: u32,
        arrival_clock_ticks: u64,
        ssrc: u32,
    ) {
        let samples = [sequence as i16; 160];
        jitter.push_slice_at(sequence, timestamp, ssrc, arrival_clock_ticks, &samples);
        assert!(jitter.depth() <= jitter.config.max_depth as usize);
    }

    fn pop(jitter: &mut JitterBuffer) -> (JitterPopOutcome, Vec<i16>) {
        let mut output = Vec::with_capacity(jitter.config.frame_size);
        let outcome = jitter.pop_into(&mut output);
        assert_eq!(output.len(), jitter.config.frame_size);
        assert!(jitter.depth() <= jitter.config.max_depth as usize);
        (outcome, output)
    }

    fn run_trace(name: &str, config: JitterConfig, steps: &[TraceStep]) -> JitterStats {
        let mut jitter = JitterBuffer::new(config);
        for (index, step) in steps.iter().enumerate() {
            match *step {
                TraceStep::Push {
                    sequence,
                    value,
                    ssrc,
                } => push(&mut jitter, sequence, value, ssrc),
                TraceStep::Pop {
                    outcome,
                    first_sample,
                } => {
                    let (actual, output) = pop(&mut jitter);
                    assert_eq!(actual, outcome, "trace={name} step={index}");
                    assert_eq!(output[0], first_sample, "trace={name} step={index}");
                }
                TraceStep::Reset => jitter.reset(),
            }
        }
        jitter.stats()
    }

    #[test]
    fn deterministic_ideal_burst_and_reorder_traces_play_in_order() {
        const IDEAL: &[TraceStep] = &[
            TraceStep::Push {
                sequence: 100,
                value: 1,
                ssrc: SSRC_A,
            },
            TraceStep::Push {
                sequence: 101,
                value: 2,
                ssrc: SSRC_A,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 1,
            },
            TraceStep::Push {
                sequence: 102,
                value: 3,
                ssrc: SSRC_A,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 2,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 3,
            },
        ];
        const BURST: &[TraceStep] = &[
            TraceStep::Push {
                sequence: 200,
                value: 1,
                ssrc: SSRC_A,
            },
            TraceStep::Push {
                sequence: 201,
                value: 2,
                ssrc: SSRC_A,
            },
            TraceStep::Push {
                sequence: 202,
                value: 3,
                ssrc: SSRC_A,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 1,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 2,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 3,
            },
        ];
        const REORDER: &[TraceStep] = &[
            TraceStep::Push {
                sequence: 302,
                value: 3,
                ssrc: SSRC_A,
            },
            TraceStep::Push {
                sequence: 300,
                value: 1,
                ssrc: SSRC_A,
            },
            TraceStep::Push {
                sequence: 301,
                value: 2,
                ssrc: SSRC_A,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 1,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 2,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 3,
            },
        ];

        for (name, trace) in [("ideal", IDEAL), ("burst", BURST), ("reorder", REORDER)] {
            let stats = run_trace(name, config(2, 5), trace);
            assert_eq!(stats.packets_lost, 0, "trace={name}");
            assert_eq!(stats.plc_generated, 0, "trace={name}");
        }
    }

    #[test]
    fn isolated_and_burst_loss_have_distinct_gap_plc_and_rebuffer_stats() {
        let mut isolated = JitterBuffer::new(config(2, 5));
        push(&mut isolated, 100, 1_000, SSRC_A);
        push(&mut isolated, 102, 3_000, SSRC_A);
        assert_eq!(pop(&mut isolated).0, JitterPopOutcome::Normal);
        let (missing, plc) = pop(&mut isolated);
        assert_eq!(missing, JitterPopOutcome::Missing);
        assert_eq!(plc[0], 1_000);
        assert_eq!(plc[PLC_CROSSFADE_SAMPLES - 1], 900);
        let (recovered, frame) = pop(&mut isolated);
        assert_eq!(recovered, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 900);
        assert_eq!(frame[PLC_CROSSFADE_SAMPLES - 1], 3_000);
        assert_eq!(isolated.stats().network_gap_frames, 1);
        assert_eq!(isolated.stats().plc_generated, 1);
        assert_eq!(isolated.stats().empty_frames, 0);

        let mut burst = JitterBuffer::new(config(2, 5));
        push(&mut burst, 100, 1_000, SSRC_A);
        push(&mut burst, 104, 5_000, SSRC_A);
        assert_eq!(pop(&mut burst).0, JitterPopOutcome::Normal);
        assert_eq!(pop(&mut burst).0, JitterPopOutcome::Missing);
        assert_eq!(pop(&mut burst).0, JitterPopOutcome::Missing);
        assert_eq!(pop(&mut burst).0, JitterPopOutcome::Rebuffer);
        assert_eq!(pop(&mut burst).0, JitterPopOutcome::Rebuffer);
        for sequence in 105..=108 {
            push(&mut burst, sequence, sequence as i16, SSRC_A);
        }
        let (outcome, frame) = pop(&mut burst);
        assert_eq!(outcome, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 0);
        assert_eq!(frame[PLC_CROSSFADE_SAMPLES - 1], 5_000);
        let stats = burst.stats();
        assert_eq!(stats.network_gap_frames, 3);
        assert_eq!(stats.plc_generated, 3);
        assert_eq!(stats.rebuffer_events, 1);
        assert_eq!(stats.rebuffer_frames, 2);
    }

    #[test]
    fn plc_crossfades_both_boundaries_then_returns_to_exact_real_audio() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        let source: Vec<i16> = (0..160).map(|index| -12_000 + index * 150).collect();
        let recovered = vec![-16_000; 160];
        jitter.push_slice(100, 16_000, SSRC_A, &source);
        jitter.push_slice(102, 16_320, SSRC_A, &recovered);

        let (normal, played_source) = pop(&mut jitter);
        assert_eq!(normal, JitterPopOutcome::Normal);
        assert_eq!(played_source, source);

        let (missing, concealed) = pop(&mut jitter);
        assert_eq!(missing, JitterPopOutcome::Missing);
        let previous_real_tail = *source.last().expect("source frame is non-empty");
        let naive_plc_jump =
            (i32::from(attenuate(source[0], 90)) - i32::from(previous_real_tail)).abs();
        let actual_plc_jump = (i32::from(concealed[0]) - i32::from(previous_real_tail)).abs();
        assert!(naive_plc_jump > 20_000);
        assert_eq!(actual_plc_jump, 0);
        assert_eq!(
            concealed[PLC_CROSSFADE_SAMPLES - 1],
            attenuate(source[PLC_CROSSFADE_SAMPLES - 1], 90)
        );
        for index in PLC_CROSSFADE_SAMPLES..source.len() {
            assert_eq!(concealed[index], attenuate(source[index], 90));
        }

        let (normal, played_recovery) = pop(&mut jitter);
        assert_eq!(normal, JitterPopOutcome::Normal);
        let concealed_tail = *concealed.last().expect("concealed frame is non-empty");
        let naive_recovery_jump = (i32::from(recovered[0]) - i32::from(concealed_tail)).abs();
        let actual_recovery_jump =
            (i32::from(played_recovery[0]) - i32::from(concealed_tail)).abs();
        assert!(naive_recovery_jump > 20_000);
        assert_eq!(actual_recovery_jump, 0);
        assert_eq!(
            &played_recovery[PLC_CROSSFADE_SAMPLES - 1..],
            &recovered[PLC_CROSSFADE_SAMPLES - 1..]
        );
        assert_eq!(jitter.stats().network_gap_frames, 1);
        assert_eq!(jitter.stats().plc_generated, 1);
    }

    #[test]
    fn consecutive_plc_frames_attenuate_without_boundary_steps() {
        let mut jitter = JitterBuffer::new(config(2, 6));
        push(&mut jitter, 100, 10_000, SSRC_A);
        push(&mut jitter, 104, 20_000, SSRC_A);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);

        let (first_outcome, first) = pop(&mut jitter);
        let (second_outcome, second) = pop(&mut jitter);
        let (third_outcome, third) = pop(&mut jitter);
        assert_eq!(first_outcome, JitterPopOutcome::Missing);
        assert_eq!(second_outcome, JitterPopOutcome::Missing);
        assert_eq!(third_outcome, JitterPopOutcome::Rebuffer);

        assert_eq!(first[0], 10_000);
        assert_eq!(first[PLC_CROSSFADE_SAMPLES - 1], 9_000);
        assert_eq!(*first.last().expect("first PLC frame"), 9_000);
        assert_eq!(second[0], 9_000);
        assert_eq!(second[PLC_CROSSFADE_SAMPLES - 1], 7_000);
        assert_eq!(*second.last().expect("second PLC frame"), 7_000);
        assert_eq!(third[0], 7_000);
        assert_eq!(third[PLC_CROSSFADE_SAMPLES - 1], 4_000);
        assert_eq!(*third.last().expect("third PLC frame"), 4_000);

        let (rebuffer_outcome, rebuffer_silence) = pop(&mut jitter);
        assert_eq!(rebuffer_outcome, JitterPopOutcome::Rebuffer);
        assert_eq!(rebuffer_silence[0], 4_000);
        assert_eq!(rebuffer_silence[PLC_CROSSFADE_SAMPLES - 1], 0);
        assert!(rebuffer_silence[PLC_CROSSFADE_SAMPLES..]
            .iter()
            .all(|&sample| sample == 0));

        let stats = jitter.stats();
        assert_eq!(stats.network_gap_frames, 3);
        assert_eq!(stats.plc_generated, 3);
        assert_eq!(stats.underruns, 3);
    }

    #[test]
    fn hold_reset_and_ssrc_switch_clear_pending_plc_crossfade() {
        let mut jitter = JitterBuffer::new(config(1, 4));
        push(&mut jitter, 100, 10_000, SSRC_A);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Empty);

        // `reset` is the same media reset used by the hold transition.
        jitter.reset();
        push(&mut jitter, 102, -7_000, SSRC_A);
        let (normal, after_hold) = pop(&mut jitter);
        assert_eq!(normal, JitterPopOutcome::Normal);
        assert!(after_hold.iter().all(|&sample| sample == -7_000));

        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Empty);
        push(&mut jitter, 500, 6_000, SSRC_B);
        push(&mut jitter, 501, 6_000, SSRC_B);
        let (normal, after_ssrc_switch) = pop(&mut jitter);
        assert_eq!(normal, JitterPopOutcome::Normal);
        assert!(after_ssrc_switch.iter().all(|&sample| sample == 6_000));

        let stats = jitter.stats();
        assert_eq!(stats.manual_resets, 1);
        assert_eq!(stats.ssrc_switches, 1);
    }

    #[test]
    fn duplicate_and_late_packets_are_independent() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        push(&mut jitter, 100, 1, SSRC_A);
        push(&mut jitter, 100, 1, SSRC_A);
        push(&mut jitter, 101, 2, SSRC_A);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);
        push(&mut jitter, 100, 1, SSRC_A);

        let stats = jitter.stats();
        assert_eq!(stats.packets_received, 4);
        assert_eq!(stats.packets_accepted, 2);
        assert_eq!(stats.packets_duplicate, 1);
        assert_eq!(stats.packets_late, 1);
        assert_eq!(stats.network_gap_frames, 0);
    }

    #[test]
    fn extended_sequence_orders_the_65535_to_zero_wrap() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        for (sequence, value) in [(65_534, 1), (65_535, 2), (0, 3), (1, 4)] {
            push(&mut jitter, sequence, value, SSRC_A);
        }
        for expected in 1..=4 {
            let (outcome, frame) = pop(&mut jitter);
            assert_eq!(outcome, JitterPopOutcome::Normal);
            assert_eq!(frame[0], expected);
        }
        assert_eq!(jitter.stats().stream_resets, 0);
    }

    #[test]
    fn sequence_restart_and_far_jump_resynchronize_without_fake_network_loss() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        push(&mut jitter, 100, 1, SSRC_A);
        push(&mut jitter, 101, 2, SSRC_A);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);

        push(&mut jitter, 5_000, 50, SSRC_A);
        push(&mut jitter, 5_001, 51, SSRC_A);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Rebuffer);
        push(&mut jitter, 5_002, 52, SSRC_A);
        let (outcome, frame) = pop(&mut jitter);
        assert_eq!(outcome, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 51);

        push(&mut jitter, 2_000, 10, SSRC_A);
        push(&mut jitter, 2_001, 11, SSRC_A);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Rebuffer);
        push(&mut jitter, 2_002, 12, SSRC_A);
        let (outcome, frame) = pop(&mut jitter);
        assert_eq!(outcome, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 11);

        let stats = jitter.stats();
        assert_eq!(stats.stream_resets, 2);
        assert_eq!(stats.network_gap_frames, 0);
        assert_eq!(stats.rebuffer_events, 2);
    }

    #[test]
    fn rogue_ssrc_singleton_does_not_replace_active_stream() {
        let mut jitter = JitterBuffer::new(config(1, 5));
        push(&mut jitter, 100, 1, SSRC_A);
        assert_eq!(pop(&mut jitter).1[0], 1);

        push(&mut jitter, 500, 5, SSRC_B);
        push(&mut jitter, 101, 2, SSRC_A);
        assert_eq!(pop(&mut jitter).1[0], 2);
        push(&mut jitter, 501, 6, SSRC_B);
        push(&mut jitter, 102, 3, SSRC_A);
        assert_eq!(pop(&mut jitter).1[0], 3);

        let stats = jitter.stats();
        assert_eq!(stats.ssrc_switches, 0);
        assert_eq!(stats.packets_accepted, 3);
        assert_eq!(stats.network_gap_frames, 0);
        assert_eq!(stats.rebuffer_events, 0);
    }

    #[test]
    fn sequential_ssrc_candidate_confirms_switch_and_clears_old_media() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        push(&mut jitter, 100, 1, SSRC_A);
        push(&mut jitter, 101, 2, SSRC_A);

        push(&mut jitter, 500, 5, SSRC_B);
        assert_eq!(jitter.stats().ssrc_switches, 0);
        push(&mut jitter, 501, 6, SSRC_B);

        let (outcome, frame) = pop(&mut jitter);
        assert_eq!(outcome, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 5);
        let stats = jitter.stats();
        assert_eq!(stats.ssrc_switches, 1);
        assert_eq!(stats.packets_accepted, 4);
        assert_eq!(stats.rebuffer_events, 1);
    }

    #[test]
    fn sequential_probation_allows_confirmed_return_to_earlier_ssrc() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        push(&mut jitter, 100, 1, SSRC_A);
        push(&mut jitter, 101, 2, SSRC_A);
        push(&mut jitter, 500, 5, SSRC_B);
        push(&mut jitter, 501, 6, SSRC_B);
        assert_eq!(pop(&mut jitter).1[0], 5);

        push(&mut jitter, 900, 9, SSRC_A);
        push(&mut jitter, 901, 10, SSRC_A);
        let (outcome, frame) = pop(&mut jitter);
        assert_eq!(outcome, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 9);
        assert_eq!(jitter.stats().ssrc_switches, 2);
    }

    #[test]
    fn discontinuous_ssrc_candidate_restarts_probation() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        push(&mut jitter, 100, 1, SSRC_A);
        push(&mut jitter, 101, 2, SSRC_A);

        push(&mut jitter, 500, 5, SSRC_B);
        push(&mut jitter, 502, 7, SSRC_B);
        assert_eq!(jitter.stats().ssrc_switches, 0);
        push(&mut jitter, 503, 8, SSRC_B);

        let (outcome, frame) = pop(&mut jitter);
        assert_eq!(outcome, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 7);
        assert_eq!(jitter.stats().ssrc_switches, 1);
    }

    #[test]
    fn ssrc_candidate_expires_before_sequential_successor() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        push_at(&mut jitter, 100, 16_000, 1_000_000, SSRC_A);
        push_at(&mut jitter, 101, 16_160, 1_000_160, SSRC_A);

        push_at(&mut jitter, 500, 80_000, 2_000_000, SSRC_B);
        let expired_arrival = 2_000_000 + 160 * SSRC_PROBATION_MAX_FRAME_INTERVALS + 1;
        push_at(&mut jitter, 501, 80_160, expired_arrival, SSRC_B);
        assert_eq!(jitter.stats().ssrc_switches, 0);

        push_at(&mut jitter, 502, 80_320, expired_arrival + 160, SSRC_B);
        assert_eq!(pop(&mut jitter).1[0], 501);
        assert_eq!(jitter.stats().ssrc_switches, 1);
    }

    #[test]
    fn ssrc_candidate_timestamp_discontinuity_restarts_probation() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        push_at(&mut jitter, 100, 16_000, 1_000_000, SSRC_A);
        push_at(&mut jitter, 101, 16_160, 1_000_160, SSRC_A);

        push_at(&mut jitter, 500, 80_000, 2_000_000, SSRC_B);
        push_at(&mut jitter, 501, 90_000, 2_000_160, SSRC_B);
        assert_eq!(jitter.stats().ssrc_switches, 0);

        push_at(&mut jitter, 502, 90_160, 2_000_320, SSRC_B);
        assert_eq!(pop(&mut jitter).1[0], 501);
        assert_eq!(jitter.stats().ssrc_switches, 1);
    }

    #[test]
    fn rebuffer_preserves_playout_floor_and_rejects_delayed_replay() {
        let mut jitter = JitterBuffer::new(config(1, 4));
        push(&mut jitter, 100, 100, SSRC_A);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Empty);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Empty);
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Rebuffer);

        for sequence in 100..104 {
            push(&mut jitter, sequence, -1, SSRC_A);
        }
        for sequence in 104..108 {
            push(&mut jitter, sequence, sequence as i16, SSRC_A);
        }

        let (outcome, frame) = pop(&mut jitter);
        assert_eq!(outcome, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 40);
        assert_eq!(frame[PLC_CROSSFADE_SAMPLES - 1], 104);
        let stats = jitter.stats();
        assert_eq!(stats.packets_late, 4);
        assert_eq!(stats.network_gap_frames, 0);
        assert_eq!(stats.stream_resets, 0);
    }

    #[test]
    fn initial_prefetch_and_active_empty_are_not_reported_as_network_loss() {
        let mut initial = JitterBuffer::new(config(3, 5));
        push(&mut initial, 100, 1, SSRC_A);
        push(&mut initial, 101, 2, SSRC_A);
        assert_eq!(pop(&mut initial).0, JitterPopOutcome::Prefetch);
        push(&mut initial, 102, 3, SSRC_A);
        assert_eq!(pop(&mut initial).1[0], 1);
        assert_eq!(initial.stats().prefetch_frames, 1);
        assert_eq!(initial.stats().plc_generated, 0);

        let mut empty = JitterBuffer::new(config(1, 4));
        push(&mut empty, 10, 1_000, SSRC_A);
        assert_eq!(pop(&mut empty).0, JitterPopOutcome::Normal);
        assert_eq!(pop(&mut empty).0, JitterPopOutcome::Empty);
        assert_eq!(pop(&mut empty).0, JitterPopOutcome::Empty);
        assert_eq!(pop(&mut empty).0, JitterPopOutcome::Rebuffer);
        let stats = empty.stats();
        assert_eq!(stats.empty_frames, 3);
        assert_eq!(stats.network_gap_frames, 0);
        assert_eq!(stats.plc_generated, 3);
        assert_eq!(stats.rebuffer_events, 1);
    }

    #[test]
    fn initial_burst_adapts_target_and_overflow_discards_oldest_capacity() {
        let mut burst = JitterBuffer::new(config(2, 5));
        for sequence in 100..105 {
            push(&mut burst, sequence, sequence as i16, SSRC_A);
        }
        let (outcome, frame) = pop(&mut burst);
        assert_eq!(outcome, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 100);
        assert_eq!(burst.stats().target_depth, 5);

        let mut overflow = JitterBuffer::new(config(2, 3));
        for sequence in 100..106 {
            push(&mut overflow, sequence, sequence as i16, SSRC_A);
        }
        assert_eq!(overflow.depth(), 3);
        let (outcome, frame) = pop(&mut overflow);
        assert_eq!(outcome, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 103);
        assert_eq!(overflow.stats().capacity_discards, 3);
        assert_eq!(overflow.stats().network_gap_frames, 0);
    }

    #[test]
    fn reset_returns_to_initial_prefetch_without_erasing_cumulative_stats() {
        const TRACE: &[TraceStep] = &[
            TraceStep::Push {
                sequence: 100,
                value: 1,
                ssrc: SSRC_A,
            },
            TraceStep::Push {
                sequence: 101,
                value: 2,
                ssrc: SSRC_A,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 1,
            },
            TraceStep::Reset,
            TraceStep::Push {
                sequence: 102,
                value: 3,
                ssrc: SSRC_A,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Prefetch,
                first_sample: 0,
            },
            TraceStep::Push {
                sequence: 103,
                value: 4,
                ssrc: SSRC_A,
            },
            TraceStep::Pop {
                outcome: JitterPopOutcome::Normal,
                first_sample: 3,
            },
        ];
        let stats = run_trace("manual-reset", config(2, 5), TRACE);
        assert_eq!(stats.manual_resets, 1);
        assert_eq!(stats.packets_played, 2);
        assert_eq!(stats.network_gap_frames, 0);
    }

    #[test]
    fn manual_reset_rejects_pre_reset_replay_but_allows_confirmed_long_gap_restart() {
        let mut jitter = JitterBuffer::new(config(1, 5));
        push(&mut jitter, 100, 1, SSRC_A);
        push(&mut jitter, 101, 2, SSRC_A);
        assert_eq!(pop(&mut jitter).1[0], 1);

        jitter.reset();
        push(&mut jitter, 101, 99, SSRC_A);
        push(&mut jitter, 102, 3, SSRC_A);
        push(&mut jitter, 103, 4, SSRC_A);
        assert_eq!(pop(&mut jitter).1[0], 3);
        assert_eq!(jitter.stats().packets_late, 1);

        jitter.reset();
        push(&mut jitter, 5_000, 50, SSRC_A);
        push(&mut jitter, 5_001, 51, SSRC_A);
        let (outcome, frame) = pop(&mut jitter);
        assert_eq!(outcome, JitterPopOutcome::Normal);
        assert_eq!(frame[0], 51);
        assert_eq!(jitter.stats().stream_resets, 1);
    }

    #[test]
    fn adaptive_target_decreases_slowly_and_discards_only_a_quiet_frame() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        for sequence in 100..105 {
            push(&mut jitter, sequence, 0, SSRC_A);
        }
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);
        assert_eq!(jitter.stats().target_depth, 5);

        let mut next_sequence = 105u16;
        for _ in 0..(STABLE_DECREASE_FRAMES - 1) {
            push(&mut jitter, next_sequence, 0, SSRC_A);
            next_sequence = next_sequence.wrapping_add(1);
            assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);
        }
        assert_eq!(jitter.stats().target_depth, 4);

        push(&mut jitter, next_sequence, 0, SSRC_A);
        let (outcome, output) = pop(&mut jitter);
        assert_eq!(outcome, JitterPopOutcome::IntentionalDiscard);
        assert!(output.iter().all(|&sample| sample == 0));
        assert_eq!(jitter.stats().intentional_discards, 1);
        assert_eq!(jitter.stats().network_gap_frames, 0);
    }

    #[test]
    fn pending_shrink_does_not_outrun_actual_latency_on_loud_audio() {
        let mut jitter = JitterBuffer::new(config(2, 5));
        for sequence in 100..105 {
            push(&mut jitter, sequence, 2_000, SSRC_A);
        }
        assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);
        assert_eq!(jitter.stats().target_depth, 5);

        let mut next_sequence = 105u16;
        for _ in 0..(STABLE_DECREASE_FRAMES - 1) {
            push(&mut jitter, next_sequence, 2_000, SSRC_A);
            next_sequence = next_sequence.wrapping_add(1);
            assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);
        }
        assert_eq!(jitter.stats().target_depth, 4);

        for _ in 0..(STABLE_DECREASE_FRAMES * 2) {
            push(&mut jitter, next_sequence, 2_000, SSRC_A);
            next_sequence = next_sequence.wrapping_add(1);
            assert_eq!(pop(&mut jitter).0, JitterPopOutcome::Normal);
        }
        assert_eq!(jitter.stats().target_depth, 4);
        assert_eq!(jitter.stats().intentional_discards, 0);

        let mut discarded = false;
        for _ in 0..10 {
            push(&mut jitter, next_sequence, 0, SSRC_A);
            next_sequence = next_sequence.wrapping_add(1);
            if pop(&mut jitter).0 == JitterPopOutcome::IntentionalDiscard {
                discarded = true;
                break;
            }
        }
        assert!(discarded);
        assert_eq!(jitter.stats().target_depth, 4);
        assert_eq!(jitter.stats().intentional_discards, 1);
        assert_eq!(jitter.stats().network_gap_frames, 0);
    }

    #[test]
    fn push_slice_matches_owned_push_and_normalizes_frame_length() {
        let short = [1, 2];
        let long = [3, 4, 5, 6, 7];
        let small_config = JitterConfig {
            min_depth: 1,
            max_depth: 2,
            frame_size: 4,
        };
        let mut borrowed = JitterBuffer::new(small_config);
        let mut owned = JitterBuffer::new(small_config);

        borrowed.push_slice(100, 1_000, SSRC_A, &short);
        owned.push(100, 1_000, SSRC_A, short.to_vec());
        let borrowed_first = pop(&mut borrowed);
        let owned_first = pop(&mut owned);
        assert_eq!(borrowed_first, owned_first);
        assert_eq!(borrowed_first.1, [1, 2, 0, 0]);

        borrowed.push_slice(101, 1_160, SSRC_A, &long);
        owned.push(101, 1_160, SSRC_A, long.to_vec());
        let borrowed_second = pop(&mut borrowed);
        let owned_second = pop(&mut owned);
        assert_eq!(borrowed_second, owned_second);
        assert_eq!(borrowed_second.1, [3, 4, 5, 6]);
        assert_eq!(borrowed.stats(), owned.stats());
    }

    #[test]
    fn rfc_jitter_is_zero_for_ideal_cadence_and_legacy_synthetic_arrivals() {
        let mut timed = JitterBuffer::new(config(2, 10));
        for index in 0..20u16 {
            push_at(
                &mut timed,
                1_000 + index,
                40_000 + u32::from(index) * 160,
                900_000 + u64::from(index) * 160,
                SSRC_A,
            );
        }
        assert_eq!(timed.stats().rfc_jitter, 0);
        assert_eq!(timed.stats().rfc_jitter_peak, 0);
        assert_eq!(timed.stats().target_depth, 2);

        let mut synthetic = JitterBuffer::new(config(2, 10));
        for sequence in [2_000, 2_002, 2_001, 2_003] {
            push(&mut synthetic, sequence, sequence as i16, SSRC_A);
        }
        assert_eq!(synthetic.stats().rfc_jitter, 0);
        assert_eq!(synthetic.stats().rfc_jitter_peak, 0);
    }

    #[test]
    fn variable_arrivals_raise_rfc_jitter_and_only_increase_target_depth() {
        let mut jitter = JitterBuffer::new(config(2, 10));
        let mut arrival = 1_000_000u64;

        push_at(&mut jitter, 100, 80_000, arrival, SSRC_A);
        for index in 1..40u16 {
            // Alternating 0/400-tick packet spacing is monotonic but varies
            // around the nominal 160-tick (20 ms) RTP cadence.
            arrival += if index % 2 == 0 { 400 } else { 0 };
            push_at(
                &mut jitter,
                100 + index,
                80_000 + u32::from(index) * 160,
                arrival,
                SSRC_A,
            );
        }

        let stats = jitter.stats();
        assert!(stats.rfc_jitter >= 150, "stats={stats:?}");
        assert!(stats.rfc_jitter_peak >= stats.rfc_jitter);
        assert!(stats.target_depth >= 4, "stats={stats:?}");
        assert!(stats.target_depth <= 10);
        assert_eq!(stats.network_gap_frames, 0);
        assert_eq!(stats.packets_lost, 0);
    }

    #[test]
    fn stable_arrivals_decay_current_rfc_jitter_without_erasing_peak() {
        let mut jitter = JitterBuffer::new(config(2, 10));
        let mut sequence = 100u16;
        let mut timestamp = 80_000u32;
        let mut arrival = 1_000_000u64;
        push_at(&mut jitter, sequence, timestamp, arrival, SSRC_A);

        for index in 1..40u16 {
            sequence = sequence.wrapping_add(1);
            timestamp = timestamp.wrapping_add(160);
            arrival += if index % 2 == 0 { 400 } else { 0 };
            push_at(&mut jitter, sequence, timestamp, arrival, SSRC_A);
        }
        let elevated = jitter.stats().rfc_jitter;
        let peak = jitter.stats().rfc_jitter_peak;
        assert!(elevated > 0);

        for _ in 0..160 {
            sequence = sequence.wrapping_add(1);
            timestamp = timestamp.wrapping_add(160);
            arrival += 160;
            push_at(&mut jitter, sequence, timestamp, arrival, SSRC_A);
        }

        let recovered = jitter.stats();
        assert!(recovered.rfc_jitter < elevated / 4, "stats={recovered:?}");
        assert_eq!(recovered.rfc_jitter_peak, peak);
        assert_eq!(recovered.network_gap_frames, 0);
    }

    #[test]
    fn rfc_jitter_timestamp_extension_handles_u32_wrap() {
        let mut jitter = JitterBuffer::new(config(2, 6));
        let timestamps = [u32::MAX - 319, u32::MAX - 159, 0, 160, 320];
        for (index, timestamp) in timestamps.into_iter().enumerate() {
            push_at(
                &mut jitter,
                65_533u16.wrapping_add(index as u16),
                timestamp,
                5_000_000 + index as u64 * 160,
                SSRC_A,
            );
        }

        assert_eq!(jitter.stats().rfc_jitter, 0);
        assert_eq!(jitter.stats().rfc_jitter_peak, 0);
        assert_eq!(jitter.stats().stream_resets, 0);
    }

    #[test]
    fn resets_isolate_current_jitter_but_preserve_call_lifetime_peak() {
        let mut jitter = JitterBuffer::new(config(2, 10));
        push_at(&mut jitter, 100, 10_000, 100_000, SSRC_A);
        push_at(&mut jitter, 101, 10_160, 100_640, SSRC_A);
        assert!(jitter.stats().rfc_jitter > 0);
        let call_peak = jitter.stats().rfc_jitter_peak;

        jitter.reset();
        assert_eq!(jitter.stats().rfc_jitter, 0);
        assert_eq!(jitter.stats().rfc_jitter_peak, call_peak);
        assert_eq!(jitter.stats().target_depth, 2);
        push_at(&mut jitter, 102, 20_000, 200_000, SSRC_A);
        push_at(&mut jitter, 103, 20_160, 200_160, SSRC_A);
        assert_eq!(jitter.stats().rfc_jitter, 0);
        assert_eq!(jitter.stats().rfc_jitter_peak, call_peak);

        push_at(&mut jitter, 500, 30_000, 300_000, SSRC_B);
        push_at(&mut jitter, 501, 30_160, 300_160, SSRC_B);
        assert_eq!(jitter.stats().rfc_jitter, 0);
        assert_eq!(jitter.stats().rfc_jitter_peak, call_peak);

        // A far sequence jump is confirmed by the next contiguous packet.
        push_at(&mut jitter, 5_000, 40_000, 400_000, SSRC_B);
        push_at(&mut jitter, 5_001, 40_160, 400_160, SSRC_B);
        assert_eq!(jitter.stats().stream_resets, 1);
        assert_eq!(jitter.stats().rfc_jitter, 0);
        assert_eq!(jitter.stats().rfc_jitter_peak, call_peak);
        push_at(&mut jitter, 5_002, 40_320, 400_320, SSRC_B);
        assert_eq!(jitter.stats().rfc_jitter, 0);
        assert_eq!(jitter.stats().network_gap_frames, 0);
    }

    #[test]
    fn sequence_extension_is_nearest_to_the_reference_cycle() {
        assert_eq!(extend_sequence(0, 65_535), 65_536);
        assert_eq!(extend_sequence(65_535, 65_536), 65_535);
        assert_eq!(extend_sequence(10, 10), 10);
        assert_eq!(extend_timestamp(0, i64::from(u32::MAX)), 1_i64 << 32);
        assert_eq!(extend_timestamp(u32::MAX, 1_i64 << 32), i64::from(u32::MAX));
    }
}
