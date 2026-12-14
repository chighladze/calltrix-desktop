const TELEPHONE_SAMPLE_RATE_HZ: u32 = 8_000;
const TELEPHONE_CUTOFF_HZ: f32 = 3_400.0;
const VOICE_HIGHPASS_HZ: f32 = 90.0;
const LIMITER_THRESHOLD: f32 = 0.90;
const LIMITER_HEADROOM: f32 = 0.09;
const LIMITER_CEILING: f32 = 0.99;
const UNDERRUN_DECAY: f32 = 0.85;
const SILENCE_FLOOR: f32 = 0.000_01;
const UPLINK_LEVEL_WINDOW_FRAMES: usize = 50;
const DBFS_FLOOR: f32 = -96.0;

#[derive(Clone)]
pub struct TelephoneBandLimit {
    stages: Option<[Biquad; 2]>,
}

impl TelephoneBandLimit {
    pub fn for_capture(sample_rate_hz: u32) -> Self {
        Self::new(sample_rate_hz)
    }

    pub fn for_playback(sample_rate_hz: u32) -> Self {
        Self::new(sample_rate_hz)
    }

    fn new(sample_rate_hz: u32) -> Self {
        if sample_rate_hz <= TELEPHONE_SAMPLE_RATE_HZ {
            return Self { stages: None };
        }

        let nyquist = sample_rate_hz as f32 * 0.5;
        let cutoff = TELEPHONE_CUTOFF_HZ.min(nyquist * 0.9).max(10.0);
        Self {
            stages: Some([
                Biquad::lowpass(sample_rate_hz as f32, cutoff, 0.541_196_1),
                Biquad::lowpass(sample_rate_hz as f32, cutoff, 1.306_563),
            ]),
        }
    }

    #[inline]
    pub fn process(&mut self, sample: f32) -> f32 {
        match &mut self.stages {
            Some(stages) => {
                let mut filtered = sample;
                for stage in stages {
                    filtered = stage.process(filtered);
                }
                filtered
            }
            None => sample,
        }
    }

    pub fn reset(&mut self) {
        if let Some(stages) = &mut self.stages {
            for stage in stages {
                stage.reset();
            }
        }
    }
}

#[derive(Clone)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Biquad {
    fn lowpass(sample_rate_hz: f32, cutoff_hz: f32, q: f32) -> Self {
        let w0 = 2.0 * std::f32::consts::PI * cutoff_hz / sample_rate_hz;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;

        Self {
            b0: ((1.0 - cos) * 0.5) / a0,
            b1: (1.0 - cos) / a0,
            b2: ((1.0 - cos) * 0.5) / a0,
            a1: (-2.0 * cos) / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn highpass(sample_rate_hz: f32, cutoff_hz: f32, q: f32) -> Self {
        let w0 = 2.0 * std::f32::consts::PI * cutoff_hz / sample_rate_hz;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;

        Self {
            b0: ((1.0 + cos) * 0.5) / a0,
            b1: -(1.0 + cos) / a0,
            b2: ((1.0 + cos) * 0.5) / a0,
            a1: (-2.0 * cos) / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, sample: f32) -> f32 {
        let out = self.b0 * sample + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = sample;
        self.y2 = self.y1;
        self.y1 = out;
        out
    }

    fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }
}

#[derive(Clone)]
pub struct VoiceInputConditioner {
    highpass: Option<Biquad>,
}

impl VoiceInputConditioner {
    pub fn new(sample_rate_hz: u32) -> Self {
        let nyquist = sample_rate_hz as f32 * 0.5;
        if nyquist <= VOICE_HIGHPASS_HZ {
            return Self { highpass: None };
        }

        Self {
            highpass: Some(Biquad::highpass(
                sample_rate_hz as f32,
                VOICE_HIGHPASS_HZ,
                std::f32::consts::FRAC_1_SQRT_2,
            )),
        }
    }

    #[inline]
    pub fn process(&mut self, sample: f32) -> f32 {
        match &mut self.highpass {
            Some(highpass) => highpass.process(sample),
            None => sample,
        }
    }

    pub fn reset(&mut self) {
        if let Some(highpass) = &mut self.highpass {
            highpass.reset();
        }
    }
}

#[inline]
pub fn soft_limit_sample(sample: f32) -> f32 {
    let abs = sample.abs();
    if abs <= LIMITER_THRESHOLD {
        return sample;
    }

    let over = (abs - LIMITER_THRESHOLD) / LIMITER_HEADROOM;
    let compressed = LIMITER_THRESHOLD + LIMITER_HEADROOM * (1.0 - (-over).exp());
    sample.signum() * compressed.min(LIMITER_CEILING)
}

#[inline]
pub fn soft_limit_to_i16_with_activity(sample: f32) -> (i16, bool) {
    let limiter_active = sample.abs() > LIMITER_THRESHOLD;
    let pcm = (soft_limit_sample(sample) * i16::MAX as f32).round() as i16;
    (pcm, limiter_active)
}

/// Allocation-free one-second level window for the exact PCM sent to G.711.
///
/// RTP emits 50 frames per second at a 20 ms packetization interval. Keeping
/// per-frame energy and peak values lets an expired peak leave the window
/// without retaining or rescanning PCM samples.
pub struct UplinkLevelWindow {
    frame_energy: [u64; UPLINK_LEVEL_WINDOW_FRAMES],
    frame_samples: [u16; UPLINK_LEVEL_WINDOW_FRAMES],
    frame_peaks: [u16; UPLINK_LEVEL_WINDOW_FRAMES],
    next_frame: usize,
    frame_count: usize,
    total_energy: u64,
    total_samples: u32,
}

impl Default for UplinkLevelWindow {
    fn default() -> Self {
        Self {
            frame_energy: [0; UPLINK_LEVEL_WINDOW_FRAMES],
            frame_samples: [0; UPLINK_LEVEL_WINDOW_FRAMES],
            frame_peaks: [0; UPLINK_LEVEL_WINDOW_FRAMES],
            next_frame: 0,
            frame_count: 0,
            total_energy: 0,
            total_samples: 0,
        }
    }
}

impl UplinkLevelWindow {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one outbound PCM frame and return `(rms_dbfs, peak_dbfs)` for the
    /// current window. Returned values are always finite and clamped to
    /// `-96..=0 dBFS`, making them safe for JSON diagnostics.
    pub fn push_frame(&mut self, samples: &[i16]) -> (f32, f32) {
        let slot = self.next_frame;
        if self.frame_count == UPLINK_LEVEL_WINDOW_FRAMES {
            self.total_energy = self.total_energy.saturating_sub(self.frame_energy[slot]);
            self.total_samples = self
                .total_samples
                .saturating_sub(self.frame_samples[slot] as u32);
        } else {
            self.frame_count += 1;
        }

        let mut energy = 0u64;
        let mut peak = 0u16;
        for &sample in samples {
            let magnitude = (sample as i32).unsigned_abs();
            energy = energy.saturating_add((magnitude as u64).saturating_mul(magnitude as u64));
            peak = peak.max(magnitude.min(i16::MIN.unsigned_abs() as u32) as u16);
        }

        let sample_count = samples.len().min(u16::MAX as usize) as u16;
        self.frame_energy[slot] = energy;
        self.frame_samples[slot] = sample_count;
        self.frame_peaks[slot] = peak;
        self.total_energy = self.total_energy.saturating_add(energy);
        self.total_samples = self.total_samples.saturating_add(sample_count as u32);
        self.next_frame = (slot + 1) % UPLINK_LEVEL_WINDOW_FRAMES;

        let rms = if self.total_samples == 0 {
            0.0
        } else {
            (self.total_energy as f64 / self.total_samples as f64).sqrt() / 32768.0
        };
        let window_peak = self.frame_peaks.iter().copied().max().unwrap_or(0) as f64 / 32768.0;

        (amplitude_to_dbfs(rms), amplitude_to_dbfs(window_peak))
    }
}

fn amplitude_to_dbfs(amplitude: f64) -> f32 {
    if !amplitude.is_finite() || amplitude <= 0.0 {
        return DBFS_FLOOR;
    }

    (20.0 * amplitude.log10() as f32).clamp(DBFS_FLOOR, 0.0)
}

#[derive(Default)]
pub struct UnderrunSmoother {
    last_sample: f32,
}

impl UnderrunSmoother {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn remember(&mut self, sample: f32) {
        self.last_sample = sample.clamp(-1.0, 1.0);
    }

    #[inline]
    pub fn decay(&mut self) -> f32 {
        self.last_sample *= UNDERRUN_DECAY;
        if self.last_sample.abs() < SILENCE_FLOOR {
            self.last_sample = 0.0;
        }
        self.last_sample
    }

    pub fn reset(&mut self) {
        self.last_sample = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telephone_filter_preserves_voice_band_more_than_alias_band() {
        let sample_rate = 48_000;
        let mut voice_filter = TelephoneBandLimit::for_capture(sample_rate);
        let mut alias_filter = TelephoneBandLimit::for_capture(sample_rate);

        let voice_rms = filtered_sine_rms(&mut voice_filter, sample_rate, 1_000.0);
        let alias_rms = filtered_sine_rms(&mut alias_filter, sample_rate, 7_000.0);

        assert!(
            voice_rms > alias_rms * 4.0,
            "voice_rms={voice_rms}, alias_rms={alias_rms}"
        );
        assert!(voice_rms > 0.45, "voice band should remain usable");
    }

    #[test]
    fn telephone_filter_is_bypass_at_native_narrowband_rate() {
        let mut filter = TelephoneBandLimit::for_capture(8_000);
        assert!((filter.process(0.42) - 0.42).abs() < f32::EPSILON);
        assert!((filter.process(-0.25) + 0.25).abs() < f32::EPSILON);
    }

    #[test]
    fn voice_conditioner_removes_dc_bias() {
        let mut conditioner = VoiceInputConditioner::new(48_000);
        let samples = 48_000usize;
        let warmup = 4_000usize;
        let mut sum = 0.0f32;
        let mut count = 0usize;

        for i in 0..samples {
            let filtered = conditioner.process(0.25);
            if i >= warmup {
                sum += filtered.abs();
                count += 1;
            }
        }

        let avg_abs = sum / count as f32;
        assert!(avg_abs < 0.005, "avg_abs={avg_abs}");
    }

    #[test]
    fn soft_limiter_preserves_normal_voice_and_caps_boosted_peaks() {
        assert!((soft_limit_sample(0.5) - 0.5).abs() < f32::EPSILON);
        assert!((soft_limit_sample(-0.5) + 0.5).abs() < f32::EPSILON);

        let limited = soft_limit_sample(3.0);
        let limited_negative = soft_limit_sample(-3.0);

        assert!(limited > LIMITER_THRESHOLD);
        assert!(limited <= LIMITER_CEILING);
        assert!(limited_negative < -LIMITER_THRESHOLD);
        assert!(limited_negative >= -LIMITER_CEILING);
    }

    #[test]
    fn limiter_activity_starts_above_the_threshold() {
        let (_, at_threshold) = soft_limit_to_i16_with_activity(LIMITER_THRESHOLD);
        let (_, above_threshold) = soft_limit_to_i16_with_activity(LIMITER_THRESHOLD + 0.001);

        assert!(!at_threshold);
        assert!(above_threshold);
    }

    #[test]
    fn uplink_level_window_reports_finite_dbfs() {
        let mut levels = UplinkLevelWindow::new();
        let half_scale = [16_384i16; 160];
        let (rms, peak) = levels.push_frame(&half_scale);

        assert!((rms + 6.0206).abs() < 0.01, "rms={rms}");
        assert!((peak + 6.0206).abs() < 0.01, "peak={peak}");

        let (silence_rms, _) = UplinkLevelWindow::new().push_frame(&[0; 160]);
        assert_eq!(silence_rms, DBFS_FLOOR);
    }

    #[test]
    fn uplink_level_window_expires_old_peaks() {
        let mut levels = UplinkLevelWindow::new();
        levels.push_frame(&[i16::MAX; 160]);

        let mut peak = 0.0;
        for _ in 0..UPLINK_LEVEL_WINDOW_FRAMES {
            (_, peak) = levels.push_frame(&[0; 160]);
        }

        assert_eq!(peak, DBFS_FLOOR);
    }

    #[test]
    fn underrun_smoother_decays_toward_silence() {
        let mut smoother = UnderrunSmoother::new();
        smoother.remember(1.0);

        let first = smoother.decay();
        let second = smoother.decay();

        assert!(first < 1.0);
        assert!(second < first);

        let mut last = second;
        for _ in 0..100 {
            last = smoother.decay();
        }
        assert_eq!(last, 0.0);
    }

    fn filtered_sine_rms(filter: &mut TelephoneBandLimit, sample_rate: u32, hz: f32) -> f32 {
        let samples = sample_rate as usize / 4;
        let warmup = 512usize;
        let mut sum = 0.0f32;
        let mut count = 0usize;

        for i in 0..samples {
            let t = i as f32 / sample_rate as f32;
            let sample = (2.0 * std::f32::consts::PI * hz * t).sin();
            let filtered = filter.process(sample);
            if i >= warmup {
                sum += filtered * filtered;
                count += 1;
            }
        }

        (sum / count as f32).sqrt()
    }
}
