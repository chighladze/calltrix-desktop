// Audio device enumeration and mic monitoring via cpal

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::models::AudioDevice;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat};
use ringbuf::{
    traits::{Consumer, Observer, Producer, Split},
    HeapRb,
};

const MAX_AUDIO_VOLUME_SCALE: f32 = 2.0;
const MIC_AMPLIFICATION_MULTIPLIER: f32 = 3.0;
const MAX_INPUT_GAIN_MULTIPLIER: f32 = 4.0;
const LOOPBACK_PREBUFFER_MS: u32 = 40;
const LOOPBACK_MAX_LATENCY_MS: u32 = 120;
const MONITOR_CALLBACK_STALL: Duration = Duration::from_secs(2);
const DEFAULT_DEVICE_PROBE_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct MicMonitorState {
    /// Serializes standalone driver work. SIP and callbacks never wait on this.
    pub driver_gate: Arc<parking_lot::Mutex<()>>,
    retirement: Option<tauri::async_runtime::JoinHandle<()>>,
    /// Also covers a stream still local to a worker opening input or loopback.
    capture: Option<Arc<MonitorHealth>>,
    pub monitor: Option<MicMonitor>,
    pub loopback_requested: bool,
    loopback_generation: u64,
    requested: bool,
    opening: bool,
    generation: u64,
    next_attempt: Option<Instant>,
    pub recovery_pending: bool,
    devices: Option<(String, String)>,
    defaults: Option<(Option<String>, Option<String>)>,
    next_default_probe: Option<Instant>,
}

impl MicMonitorState {
    pub fn request(&mut self) {
        self.requested = true;
    }

    /// Keep only the meter subscription. An idle poll can retry after failed
    /// call setup, but an explicit Stop must always win over a late failure.
    pub fn suspend_for_call(&mut self) {
        self.deactivate_capture();
        self.cancel_loopback();
        self.generation = self.generation.wrapping_add(1);
        self.next_attempt = None;
        self.recovery_pending = false;
        self.defaults = None;
        self.next_default_probe = None;
        if let Some(monitor) = self.monitor.take() {
            self.retire(monitor);
        }
    }

    pub fn stop(&mut self) {
        self.requested = false;
        self.suspend_for_call();
    }

    fn deactivate_capture(&mut self) {
        if let Some(health) = self.capture.take() {
            health.active.store(false, Ordering::Release);
        }
    }

    fn retire<T: Send + 'static>(&mut self, stream: T) {
        // A new monitor cannot open while the one retired stream is closing.
        // Repeated claims have nothing to enqueue, even if CPAL never returns.
        let gate = Arc::clone(&self.driver_gate);
        self.retirement = Some(tauri::async_runtime::spawn_blocking(move || {
            let _driver = gate.lock();
            drop(stream);
        }));
    }

    pub fn request_loopback(&mut self) -> u64 {
        self.loopback_generation = self.loopback_generation.wrapping_add(1);
        self.loopback_requested = true;
        self.loopback_generation
    }

    pub fn has_loopback_request(&self, generation: u64) -> bool {
        self.loopback_requested && self.loopback_generation == generation
    }

    pub fn cancel_loopback(&mut self) {
        self.loopback_generation = self.loopback_generation.wrapping_add(1);
        self.loopback_requested = false;
        if let Some(monitor) = self.monitor.as_mut() {
            monitor.stop_loopback();
        }
    }

    pub fn cancel_failed_loopback_request(&mut self, generation: u64) {
        if self.has_loopback_request(generation) {
            self.cancel_loopback();
        }
    }

    pub fn reconfigure(&mut self) -> Option<MicMonitor> {
        self.deactivate_capture();
        self.generation = self.generation.wrapping_add(1);
        self.next_attempt = None;
        self.recovery_pending = self.requested;
        self.monitor.take()
    }

    pub fn update_devices(&mut self, input: &str, output: &str) -> Option<MicMonitor> {
        if self
            .devices
            .as_ref()
            .is_some_and(|(old_input, old_output)| old_input == input && old_output == output)
        {
            return None;
        }
        self.devices = Some((input.to_string(), output.to_string()));
        self.defaults = None;
        self.next_default_probe = None;
        self.reconfigure()
    }

    /// Device lookup is done by the control worker, at most once per second.
    pub fn default_device_probe(
        &mut self,
        now: Instant,
        input: &str,
        output: &str,
    ) -> Option<(bool, bool)> {
        let watch_input = input.is_empty();
        let watch_output = output.is_empty();
        if !self.requested
            || (!watch_input && !watch_output)
            || self
                .next_default_probe
                .is_some_and(|deadline| now < deadline)
        {
            return None;
        }
        self.next_default_probe = Some(now + DEFAULT_DEVICE_PROBE_INTERVAL);
        Some((watch_input, watch_output))
    }

    pub fn update_default_devices(
        &mut self,
        input: Option<String>,
        output: Option<String>,
        watch_input: bool,
        watch_output: bool,
    ) -> Option<MicMonitor> {
        if !self.requested {
            return None;
        }
        let current = (input, output);
        let changed = self.defaults.as_ref().is_some_and(|previous| {
            (watch_input && previous.0 != current.0)
                || (watch_output && self.loopback_requested && previous.1 != current.1)
        });
        self.defaults = Some(current);
        if changed {
            self.reconfigure()
        } else {
            None
        }
    }

    pub fn begin_open(
        &mut self,
        now: Instant,
        call_owns_audio: bool,
    ) -> Option<(u64, Arc<MonitorHealth>)> {
        if !self.requested
            || self.opening
            || call_owns_audio
            || self
                .retirement
                .as_ref()
                .is_some_and(|worker| !worker.inner().is_finished())
            || self
                .monitor
                .as_mut()
                .is_some_and(|monitor| monitor.is_healthy_at(now))
            || self.next_attempt.is_some_and(|deadline| now < deadline)
        {
            return None;
        }
        self.opening = true;
        self.next_attempt = Some(now + Duration::from_secs(2));
        self.deactivate_capture();
        let health = Arc::new(MonitorHealth::new());
        self.capture = Some(Arc::clone(&health));
        Some((self.generation, health))
    }

    pub fn complete_open(&mut self, generation: u64, call_owns_audio: bool) -> bool {
        self.opening = false;
        self.requested && self.generation == generation && !call_owns_audio
    }

    pub fn opened(&mut self) -> bool {
        self.next_attempt = None;
        std::mem::take(&mut self.recovery_pending)
    }
}

pub(crate) struct MonitorHealth {
    active: AtomicBool,
    failure: AtomicU8,
    input_callbacks: AtomicU64,
    output_callbacks: AtomicU64,
}

impl MonitorHealth {
    fn check_active(&self) -> Result<(), String> {
        if self.active.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err("Microphone monitor was stopped".into())
        }
    }

    fn new() -> Self {
        Self {
            active: AtomicBool::new(true),
            failure: AtomicU8::new(0),
            input_callbacks: AtomicU64::new(0),
            output_callbacks: AtomicU64::new(0),
        }
    }

    fn fail(&self, error: &cpal::StreamError) -> bool {
        let kind = match error {
            cpal::StreamError::DeviceNotAvailable => 1,
            cpal::StreamError::BackendSpecific { .. } => 2,
        };
        self.active.load(Ordering::Acquire)
            && self
                .failure
                .compare_exchange(0, kind, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }

    #[cfg(test)]
    fn failure_code(&self) -> &'static str {
        match self.failure.load(Ordering::Acquire) {
            1 => "device_unavailable",
            2 => "backend_error",
            _ => "none",
        }
    }
}

struct CallbackProgress {
    observed: u64,
    last_progress: Instant,
}

impl CallbackProgress {
    fn new(now: Instant, observed: u64) -> Self {
        Self {
            observed,
            last_progress: now,
        }
    }

    fn healthy_at(&mut self, now: Instant, current: u64) -> bool {
        if current != self.observed {
            self.observed = current;
            self.last_progress = now;
        }
        now.saturating_duration_since(self.last_progress) < MONITOR_CALLBACK_STALL
    }
}

struct LoopbackTelemetry {
    underruns: Arc<AtomicU64>,
    health: Arc<MonitorHealth>,
}

// cpal::Stream is !Send on some platforms because backend handles can have
// thread affinity. We never call methods on the stream through these wrappers
// after construction; the wrapper only keeps the stream alive until drop.
struct SendStream(#[allow(dead_code)] cpal::Stream);
// SAFETY: the wrapped Stream is only stored/dropped as an opaque handle. All
// callback execution and backend interaction remains owned by cpal.
unsafe impl Send for SendStream {}
// SAFETY: shared references to SendStream do not expose cpal::Stream methods,
// mutation, or backend state. The handle is kept alive only.
unsafe impl Sync for SendStream {}

/// Standalone mic monitor: captures input audio, tracks peak level,
/// and optionally plays back mic audio through the speaker (loopback test).
pub struct MicMonitor {
    health: Arc<MonitorHealth>,
    input_progress: CallbackProgress,
    output_progress: Option<CallbackProgress>,
    _input_stream: SendStream,
    level: Arc<AtomicU32>,
    /// Input stream sample rate used to resample loopback playback.
    input_sample_rate: u32,
    /// Consumer half of the lock-free loopback ring until the output stream owns it.
    loopback_consumer: Option<ringbuf::HeapCons<f32>>,
    /// When true, samples are accumulated in the ring for the output to consume.
    loopback_active: Arc<AtomicBool>,
    /// The output stream for loopback, created on demand and kept warm.
    loopback_stream: Option<SendStream>,
    /// Cached output device id for creating the loopback stream later.
    output_device_id: Option<String>,
    /// Mic gain (0.0..1.0) as f32 bits applied to captured audio before loopback.
    input_gain: Arc<AtomicU32>,
    /// Speaker volume (0.0..1.0) as f32 bits applied to loopback output.
    output_scale: Arc<AtomicU32>,
    /// Loopback samples dropped because the output side could not keep up.
    #[allow(dead_code)]
    loopback_overruns: Arc<AtomicU64>,
    /// Loopback output frames filled with silence because input was not ready.
    #[allow(dead_code)]
    loopback_underruns: Arc<AtomicU64>,
}

impl MicMonitor {
    /// Open an input stream on the given device (or default) and start tracking peak level.
    pub(crate) fn start(
        health: Arc<MonitorHealth>,
        input_device_id: Option<&str>,
        output_device_id: Option<&str>,
        volume_input: f32,
        volume_output: f32,
        mic_amplification: bool,
    ) -> Result<Self, String> {
        health.check_active()?;
        let host = cpal::default_host();

        let device = if let Some(id) = input_device_id.filter(|s| !s.is_empty()) {
            let name = id.strip_prefix("input:").unwrap_or(id);
            host.input_devices()
                .map_err(|_| "Could not enumerate audio devices")?
                .find(|d| d.name().ok().as_deref() == Some(name))
                .ok_or("Selected microphone is unavailable")?
        } else {
            host.default_input_device()
                .ok_or("No default input device")?
        };

        let supported = device
            .default_input_config()
            .map_err(|_| "Could not read microphone configuration".to_string())?;
        let input_sample_format = supported.sample_format();
        let input_sample_rate = supported.sample_rate().0;
        let channels = supported.channels() as usize;
        let input_config: cpal::StreamConfig = supported.into();

        let level = Arc::new(AtomicU32::new(0u32));
        let level_cb = Arc::clone(&level);
        let health_cb = Arc::clone(&health);
        let capture_health = Arc::clone(&health);

        let loopback_ring = HeapRb::<f32>::new(24_000);
        let (mut loopback_producer, loopback_consumer) = loopback_ring.split();
        if channels == 0 || input_sample_rate == 0 {
            return Err("Invalid microphone configuration".into());
        }

        let loopback_active = Arc::new(AtomicBool::new(false));
        let loopback_active_cb = Arc::clone(&loopback_active);

        let input_gain = Arc::new(AtomicU32::new(
            input_gain_multiplier(volume_input, mic_amplification).to_bits(),
        ));
        let input_gain_cb = Arc::clone(&input_gain);
        let output_scale = Arc::new(AtomicU32::new(
            output_scale_from_setting(volume_output).to_bits(),
        ));
        let loopback_overruns = Arc::new(AtomicU64::new(0));
        let loopback_overruns_cb = Arc::clone(&loopback_overruns);
        let loopback_underruns = Arc::new(AtomicU64::new(0));

        macro_rules! build_monitor_input {
            ($sample_type:ty) => {
                device.build_input_stream(
                    &input_config,
                    move |data: &[$sample_type], _: &cpal::InputCallbackInfo| {
                        if !capture_health.active.load(Ordering::Acquire) {
                            return;
                        }
                        capture_health
                            .input_callbacks
                            .fetch_add(1, Ordering::Relaxed);
                        let frames = data.len() / channels;
                        let mut local_max: f32 = 0.0;
                        let mut dropped_samples: u64 = 0;

                        let gain = f32::from_bits(input_gain_cb.load(Ordering::Relaxed));
                        let loopback_enabled = loopback_active_cb.load(Ordering::Relaxed);

                        for f in 0..frames {
                            let mut acc = 0.0f32;
                            for ch in 0..channels {
                                let s = monitor_sample(data[f * channels + ch]);
                                let abs = s.abs();
                                if abs > local_max {
                                    local_max = abs;
                                }
                                acc += s;
                            }

                            if loopback_enabled {
                                let sample = ((acc / channels as f32) * gain).clamp(-1.0, 1.0);
                                if loopback_producer.try_push(sample).is_err() {
                                    dropped_samples += 1;
                                }
                            }
                        }

                        if dropped_samples > 0 {
                            loopback_overruns_cb.fetch_add(dropped_samples, Ordering::Relaxed);
                        }

                        if local_max.is_finite() {
                            level_cb
                                .fetch_max(local_max.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
                        }
                    },
                    move |error| {
                        health_cb.fail(&error);
                    },
                    None,
                )
            };
        }
        health.check_active()?;
        let stream = match input_sample_format {
            SampleFormat::F32 => build_monitor_input!(f32),
            SampleFormat::I16 => build_monitor_input!(i16),
            SampleFormat::U16 => build_monitor_input!(u16),
            _ => return Err("Unsupported microphone sample format".into()),
        }
        .map_err(|_| "Could not open microphone".to_string())?;

        health.check_active()?;
        stream
            .play()
            .map_err(|_| "Could not start microphone".to_string())?;

        Ok(Self {
            input_progress: CallbackProgress::new(
                Instant::now(),
                health.input_callbacks.load(Ordering::Acquire),
            ),
            output_progress: None,
            health,
            _input_stream: SendStream(stream),
            level,
            input_sample_rate,
            loopback_consumer: Some(loopback_consumer),
            loopback_active,
            loopback_stream: None,
            output_device_id: output_device_id
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string()),
            input_gain,
            output_scale,
            loopback_overruns,
            loopback_underruns,
        })
    }

    /// Read the current peak level (0.0..1.0) and reset to 0.
    pub fn get_level(&self) -> f32 {
        if self.health.failure.load(Ordering::Acquire) != 0 {
            return 0.0;
        }
        let bits = self.level.swap(0, Ordering::Relaxed);
        f32::from_bits(bits).clamp(0.0, 1.0)
    }

    pub(crate) fn is_healthy_at(&mut self, now: Instant) -> bool {
        if self.health.failure.load(Ordering::Acquire) != 0
            || !self
                .input_progress
                .healthy_at(now, self.health.input_callbacks.load(Ordering::Acquire))
        {
            return false;
        }
        !self.loopback_active.load(Ordering::Acquire)
            || self.output_progress.as_mut().is_some_and(|progress| {
                progress.healthy_at(now, self.health.output_callbacks.load(Ordering::Acquire))
            })
    }

    /// Enable loopback: mic audio is played through the speaker.
    pub fn start_loopback(&mut self) -> Result<(), String> {
        let result = self.try_start_loopback();
        if result.is_err() {
            // Even an early device lookup/configuration failure must retry when
            // the speaker returns; the input stream alone may still be healthy.
            let _ = self
                .health
                .failure
                .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire);
        }
        result
    }

    fn try_start_loopback(&mut self) -> Result<(), String> {
        self.health.check_active()?;
        if self.loopback_stream.is_some() {
            self.output_progress = Some(CallbackProgress::new(
                Instant::now(),
                self.health.output_callbacks.load(Ordering::Acquire),
            ));
            self.loopback_active.store(true, Ordering::Relaxed);
            return Ok(());
        }

        let host = cpal::default_host();
        let device = if let Some(ref id) = self.output_device_id {
            let name = id.strip_prefix("output:").unwrap_or(id);
            host.output_devices()
                .map_err(|_| "Could not enumerate audio devices")?
                .find(|d| d.name().ok().as_deref() == Some(name))
                .ok_or("Selected speaker is unavailable")?
        } else {
            host.default_output_device()
                .ok_or("No default output device")?
        };

        let supported = device
            .default_output_config()
            .map_err(|_| "Could not read speaker configuration".to_string())?;

        let output_sample_format = supported.sample_format();
        if !matches!(
            output_sample_format,
            SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16
        ) {
            return Err("Unsupported speaker sample format".into());
        }
        let consumer = self
            .loopback_consumer
            .take()
            .ok_or_else(|| "Loopback audio buffer is not available".to_string())?;

        self.health.check_active()?;
        let stream = build_loopback_output_stream(
            &device,
            supported,
            self.input_sample_rate,
            consumer,
            Arc::clone(&self.loopback_active),
            Arc::clone(&self.output_scale),
            LoopbackTelemetry {
                underruns: Arc::clone(&self.loopback_underruns),
                health: Arc::clone(&self.health),
            },
        )?;

        self.health.check_active()?;
        stream
            .play()
            .map_err(|_| "Could not start speaker test".to_string())?;

        self.output_progress = Some(CallbackProgress::new(
            Instant::now(),
            self.health.output_callbacks.load(Ordering::Acquire),
        ));
        self.loopback_active.store(true, Ordering::Relaxed);
        self.loopback_stream = Some(SendStream(stream));
        Ok(())
    }

    pub(crate) fn is_active(&self) -> bool {
        self.health.active.load(Ordering::Acquire)
    }

    /// Disable loopback.
    pub fn stop_loopback(&mut self) {
        self.loopback_active.store(false, Ordering::Relaxed);
        self.output_progress = None;
    }

    /// Update volume levels in real-time.
    pub fn set_volumes(&self, volume_input: f32, volume_output: f32, mic_amplification: bool) {
        self.input_gain.store(
            input_gain_multiplier(volume_input, mic_amplification).to_bits(),
            Ordering::Relaxed,
        );
        self.output_scale.store(
            output_scale_from_setting(volume_output).to_bits(),
            Ordering::Relaxed,
        );
    }

    #[allow(dead_code)]
    pub fn is_loopback_active(&self) -> bool {
        self.loopback_active.load(Ordering::Relaxed)
    }
}

impl Drop for MicMonitor {
    fn drop(&mut self) {
        // CPAL may report a backend error while its stream is being released.
        // Retired monitor callbacks must not create new device incidents.
        self.health.active.store(false, Ordering::Release);
    }
}

fn normalize_volume_setting(value: f32) -> f32 {
    if !value.is_finite() {
        return 1.0;
    }

    let normalized = if value > MAX_AUDIO_VOLUME_SCALE {
        value / 100.0
    } else {
        value
    };

    normalized.clamp(0.0, MAX_AUDIO_VOLUME_SCALE)
}

fn input_gain_multiplier(volume_input: f32, mic_amplification: bool) -> f32 {
    let boost = if mic_amplification {
        MIC_AMPLIFICATION_MULTIPLIER
    } else {
        1.0
    };

    (normalize_volume_setting(volume_input) * boost).clamp(0.0, MAX_INPUT_GAIN_MULTIPLIER)
}

fn output_scale_from_setting(volume_output: f32) -> f32 {
    normalize_volume_setting(volume_output)
}

// CPAL integer devices use biased unsigned silence and normalized signed PCM.
// Convert at the callback boundary without allocating or locking.
fn monitor_sample<T: Sample>(value: T) -> f32
where
    f32: FromSample<T>,
{
    let value: f32 = value.to_sample();
    if value.is_finite() {
        value.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn loopback_sample<T: Sample + FromSample<f32>>(value: f32) -> T {
    value.to_sample()
}

fn samples_for_millis(sample_rate: u32, millis: u32) -> usize {
    let samples = (sample_rate as usize).saturating_mul(millis as usize) / 1000;
    samples.max(1)
}

fn build_loopback_output_stream(
    device: &cpal::Device,
    supported: cpal::SupportedStreamConfig,
    input_sample_rate: u32,
    mut consumer: ringbuf::HeapCons<f32>,
    loopback_active: Arc<AtomicBool>,
    output_scale: Arc<AtomicU32>,
    telemetry: LoopbackTelemetry,
) -> Result<cpal::Stream, String> {
    let sample_format = supported.sample_format();
    let stream_config = supported.config();
    let LoopbackTelemetry { underruns, health } = telemetry;
    let playback_health = Arc::clone(&health);
    let out_channels = stream_config.channels as usize;
    let output_sample_rate = stream_config.sample_rate.0;
    if out_channels == 0 || output_sample_rate == 0 || input_sample_rate == 0 {
        return Err("Invalid loopback audio configuration".into());
    }
    let step = if input_sample_rate == 0 || output_sample_rate == 0 {
        1.0
    } else {
        input_sample_rate as f32 / output_sample_rate as f32
    };
    let prebuffer_samples = samples_for_millis(input_sample_rate, LOOPBACK_PREBUFFER_MS);
    let max_queue_samples = samples_for_millis(input_sample_rate, LOOPBACK_MAX_LATENCY_MS);
    let mut source_queue = VecDeque::<f32>::with_capacity(max_queue_samples);
    let mut resample_phase = 0.0f32;
    let mut primed = false;

    macro_rules! build_loopback_output {
        ($sample_type:ty) => {
            device.build_output_stream(
                &stream_config,
                move |data: &mut [$sample_type], _: &cpal::OutputCallbackInfo| {
                    playback_health
                        .output_callbacks
                        .fetch_add(1, Ordering::Relaxed);
                    let frames = data.len() / out_channels;
                    if !playback_health.active.load(Ordering::Acquire)
                        || !loopback_active.load(Ordering::Relaxed)
                    {
                        for _ in 0..consumer.occupied_len() {
                            let _ = consumer.try_pop();
                        }
                        source_queue.clear();
                        resample_phase = 0.0;
                        primed = false;
                        data.fill(loopback_sample(0.0));
                        return;
                    }

                    // Drain only the initial bounded occupancy, even if capture
                    // continues producing while this callback runs.
                    for _ in 0..consumer.occupied_len() {
                        let Some(sample) = consumer.try_pop() else {
                            break;
                        };
                        if source_queue.len() >= max_queue_samples {
                            source_queue.pop_front();
                            if resample_phase >= 1.0 {
                                resample_phase -= 1.0;
                            }
                        }
                        source_queue.push_back(sample);
                    }

                    if !primed {
                        if source_queue.len() < prebuffer_samples {
                            underruns.fetch_add(frames as u64, Ordering::Relaxed);
                            data.fill(loopback_sample(0.0));
                            return;
                        }
                        primed = true;
                    }

                    let needed_src = (resample_phase + (frames as f32 * step)).ceil() as usize + 2;
                    if source_queue.len() < needed_src {
                        underruns
                            .fetch_add((needed_src - source_queue.len()) as u64, Ordering::Relaxed);
                        data.fill(loopback_sample(0.0));
                        resample_phase = 0.0;
                        primed = false;
                        return;
                    }

                    let scale = f32::from_bits(output_scale.load(Ordering::Relaxed));
                    for f in 0..frames {
                        let idx = resample_phase.floor() as usize;
                        let frac = resample_phase - idx as f32;
                        let s0 = *source_queue.get(idx).unwrap_or(&0.0);
                        let s1 = *source_queue.get(idx + 1).unwrap_or(&s0);
                        let sample = ((s0 + (s1 - s0) * frac) * scale).clamp(-1.0, 1.0);
                        for ch in 0..out_channels {
                            data[f * out_channels + ch] = loopback_sample(sample);
                        }
                        resample_phase += step;
                    }

                    let consumed = resample_phase.floor() as usize;
                    for _ in 0..consumed.min(source_queue.len()) {
                        source_queue.pop_front();
                    }
                    resample_phase -= consumed as f32;
                },
                move |error| {
                    health.fail(&error);
                },
                None,
            )
        };
    }
    match sample_format {
        SampleFormat::F32 => build_loopback_output!(f32),
        SampleFormat::I16 => build_loopback_output!(i16),
        SampleFormat::U16 => build_loopback_output!(u16),
        _ => return Err("Unsupported speaker sample format".into()),
    }
    .map_err(|_| "Could not open speaker".to_string())
}

/// Resolve OS defaults on a control worker, never in an audio callback.
pub(crate) fn current_default_device_names(
    watch_input: bool,
    watch_output: bool,
) -> (Option<String>, Option<String>) {
    let host = cpal::default_host();
    let input = watch_input
        .then(|| {
            host.default_input_device()
                .and_then(|device| device.name().ok())
        })
        .flatten();
    let output = watch_output
        .then(|| {
            host.default_output_device()
                .and_then(|device| device.name().ok())
        })
        .flatten();
    (input, output)
}

pub fn get_audio_devices() -> Vec<AudioDevice> {
    let host = cpal::default_host();
    let mut devices = Vec::new();

    let default_input_name = host
        .default_input_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    let default_output_name = host
        .default_output_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();

    // Input devices
    if let Ok(input_devices) = host.input_devices() {
        for device in input_devices {
            if let Ok(name) = device.name() {
                let is_default = name == default_input_name;
                let id = format!("input:{name}");
                devices.push(AudioDevice {
                    id,
                    name: name.clone(),
                    is_input: true,
                    is_output: false,
                    is_default,
                });
            }
        }
    }

    // Output devices
    if let Ok(output_devices) = host.output_devices() {
        for device in output_devices {
            if let Ok(name) = device.name() {
                let is_default = name == default_output_name;
                let id = format!("output:{name}");
                if let Some(existing) = devices.iter_mut().find(|d| d.name == name) {
                    existing.is_output = true;
                    if is_default {
                        existing.is_default = true;
                    }
                } else {
                    devices.push(AudioDevice {
                        id,
                        name,
                        is_input: false,
                        is_output: true,
                        is_default,
                    });
                }
            }
        }
    }

    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_normalizes_signed_unsigned_and_float_pcm() {
        for value in [0.0f32, -0.5, 0.5] {
            assert!((monitor_sample(loopback_sample::<i16>(value)) - value).abs() < 0.0001);
            assert!((monitor_sample(loopback_sample::<u16>(value)) - value).abs() < 0.0001);
            assert_eq!(monitor_sample(value), value);
        }
        assert_eq!(monitor_sample(i16::MIN), -1.0);
        assert_eq!(monitor_sample(0u16), -1.0);
    }

    #[test]
    fn loopback_integer_silence_is_not_unsigned_full_scale() {
        assert_eq!(loopback_sample::<i16>(0.0), 0);
        assert_eq!(loopback_sample::<u16>(0.0), 32768);
        assert_eq!(loopback_sample::<f32>(0.0), 0.0);
        assert_eq!(monitor_sample(f32::NAN), 0.0);
        assert_eq!(monitor_sample(f32::INFINITY), 0.0);
    }

    #[test]
    fn loopback_sample_windows_are_rate_based() {
        assert_eq!(samples_for_millis(48_000, 40), 1_920);
        assert_eq!(samples_for_millis(8_000, 20), 160);
        assert_eq!(samples_for_millis(0, 40), 1);
    }

    #[test]
    fn loopback_gain_is_normalized_and_bounded() {
        assert!((output_scale_from_setting(150.0) - 1.5).abs() < f32::EPSILON);
        assert!((input_gain_multiplier(1.0, true) - 3.0).abs() < f32::EPSILON);
        assert!((input_gain_multiplier(2.0, true) - 4.0).abs() < f32::EPSILON);
    }
    #[test]
    fn retired_monitor_callbacks_do_not_report_device_errors() {
        let health = MonitorHealth::new();
        health.active.store(false, Ordering::Release);
        assert!(!health.fail(&cpal::StreamError::DeviceNotAvailable));
        assert_eq!(health.failure_code(), "none");
    }

    #[test]
    fn monitor_errors_are_classified_once_without_backend_text() {
        let health = MonitorHealth::new();
        let error = cpal::StreamError::BackendSpecific {
            err: cpal::BackendSpecificError {
                description: "private-device-error".into(),
            },
        };
        assert!(health.fail(&error));
        assert!(!health.fail(&error));
        assert_eq!(health.failure_code(), "backend_error");
        let unavailable = MonitorHealth::new();
        assert!(unavailable.fail(&cpal::StreamError::DeviceNotAvailable));
        assert_eq!(unavailable.failure_code(), "device_unavailable");
    }

    #[test]
    fn callback_progress_detects_stalls_without_driver_errors_and_resets_after_progress() {
        let now = Instant::now();
        let mut progress = CallbackProgress::new(now, 0);
        assert!(progress.healthy_at(now + Duration::from_secs(1), 0));
        assert!(progress.healthy_at(now + Duration::from_secs(1), 1));
        assert!(progress.healthy_at(now + Duration::from_secs(2), 1));
        assert!(!progress.healthy_at(now + Duration::from_secs(3), 1));
        assert!(progress.healthy_at(now + Duration::from_secs(3), 2));
    }

    #[test]
    fn monitor_retry_is_bounded_and_cannot_restart_after_stop_or_during_call_ownership() {
        let now = Instant::now();
        let mut state = MicMonitorState::default();
        assert!(state.begin_open(now, false).is_none());
        state.request();
        assert!(state.begin_open(now, true).is_none());
        let (generation, _) = state.begin_open(now, false).unwrap();
        assert!(state.begin_open(now, false).is_none());
        assert!(state.complete_open(generation, false));
        assert!(state
            .begin_open(now + Duration::from_secs(1), false)
            .is_none());
        let (generation, _) = state
            .begin_open(now + Duration::from_secs(2), false)
            .unwrap();
        state.stop();
        state.request();
        assert!(!state.complete_open(generation, false));
        let (generation, _) = state
            .begin_open(now + Duration::from_secs(3), false)
            .unwrap();
        assert!(!state.complete_open(generation, true));
    }

    #[test]
    fn sip_claim_revokes_inflight_capture_without_waiting_for_driver() {
        let now = Instant::now();
        let mut state = MicMonitorState::default();
        state.request();
        let loopback = state.request_loopback();
        let (generation, health) = state.begin_open(now, false).unwrap();
        let gate = Arc::clone(&state.driver_gate);
        let stalled_open = gate.lock();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            state.suspend_for_call();
            tx.send(state).unwrap();
        });
        let claimed = rx.recv_timeout(Duration::from_secs(2));
        drop(stalled_open);
        worker.join().unwrap();
        let mut state = claimed.expect("SIP must never wait on the monitor driver");
        assert!(health.check_active().is_err());
        assert!(!state.has_loopback_request(loopback));
        assert!(!state.complete_open(generation, false));
        assert!(state.begin_open(now, true).is_none());

        // A failed call leaves the meter subscribed. The next idle poll can
        // recover capture, but cannot revive the old stream or speaker test.
        let (retry, fresh) = state.begin_open(now, false).unwrap();
        assert!(fresh.check_active().is_ok());
        assert!(state.complete_open(retry, false));
        assert!(!state.loopback_requested);
        state.suspend_for_call();
        state.stop();
        assert!(fresh.check_active().is_err());
        assert!(state.begin_open(now, false).is_none());
    }

    #[test]
    fn stalled_retirement_prevents_another_open_until_driver_release() {
        let now = Instant::now();
        let mut state = MicMonitorState::default();
        state.request();
        let gate = Arc::clone(&state.driver_gate);
        let stalled_driver = gate.lock();
        let (stream, closed) = std::sync::mpsc::channel::<()>();
        state.retire(stream);
        for _ in 0..10 {
            state.suspend_for_call();
            assert!(state.begin_open(now, false).is_none());
        }
        assert_eq!(closed.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
        drop(stalled_driver);
        tauri::async_runtime::block_on(state.retirement.take().unwrap()).unwrap();
        assert_eq!(
            closed.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        );
        assert!(state.begin_open(now, false).is_some());
    }

    #[test]
    fn capture_retry_retains_loopback_intent_until_stop() {
        let mut state = MicMonitorState::default();
        let now = Instant::now();
        state.request();
        state.loopback_requested = true;
        let (generation, _) = state.begin_open(now, false).unwrap();
        assert!(state.complete_open(generation, false));
        assert!(state.loopback_requested);
        state.stop();
        assert!(!state.loopback_requested);
        assert!(state
            .begin_open(now + Duration::from_secs(5), false)
            .is_none());
    }

    #[test]
    fn failed_loopback_start_clears_only_its_own_request() {
        let mut state = MicMonitorState::default();
        let first = state.request_loopback();
        state.cancel_failed_loopback_request(first);
        assert!(!state.loopback_requested);

        let second = state.request_loopback();
        state.cancel_failed_loopback_request(first);
        assert!(state.has_loopback_request(second));
        state.cancel_loopback();
        assert!(!state.has_loopback_request(second));
    }

    #[test]
    fn selection_changes_fence_an_open_but_volume_only_updates_preserve_it() {
        let now = Instant::now();
        let mut state = MicMonitorState::default();
        state.request();
        state.loopback_requested = true;
        state.update_devices("input:Built-in", "");
        let (generation, _) = state.begin_open(now, false).unwrap();
        state.update_devices("input:Built-in", "");
        assert!(state.complete_open(generation, false));
        state.update_devices("input:USB", "output:USB");
        assert!(!state.complete_open(generation, false));
        assert!(state.loopback_requested);
        let (replacement, _) = state.begin_open(now, false).unwrap();
        assert!(state.complete_open(replacement, false));
        state.stop();
        assert!(!state.complete_open(replacement, false));
        assert!(!state.loopback_requested);
        state.stop();
        state.request();
        assert!(!state.complete_open(replacement, false));
        assert!(state.begin_open(now, false).is_some());
    }

    #[test]
    fn default_device_changes_reopen_only_the_selected_standalone_paths() {
        let now = Instant::now();
        let mut state = MicMonitorState::default();
        state.request();
        state.update_devices("", "");
        assert_eq!(state.default_device_probe(now, "", ""), Some((true, true)));
        state.update_default_devices(Some("Built-in".into()), Some("Speaker".into()), true, true);
        let (generation, _) = state.begin_open(now, false).unwrap();
        assert!(state.complete_open(generation, false));

        assert_eq!(
            state.default_device_probe(now + Duration::from_millis(500), "", ""),
            None
        );
        assert_eq!(
            state.default_device_probe(now + Duration::from_secs(1), "", ""),
            Some((true, true))
        );
        state.update_default_devices(Some("Built-in".into()), Some("Headset".into()), true, true);
        assert!(state.complete_open(generation, false));

        state.loopback_requested = true;
        state.update_default_devices(Some("Built-in".into()), Some("USB".into()), true, true);
        assert!(!state.complete_open(generation, false));
        let (output_replacement, _) = state
            .begin_open(now + Duration::from_secs(1), false)
            .unwrap();
        assert!(state.complete_open(output_replacement, false));

        state.update_default_devices(Some("USB mic".into()), Some("USB".into()), true, true);
        assert!(!state.complete_open(output_replacement, false));
        assert!(state.loopback_requested);

        state.update_devices("input:Fixed", "output:Fixed");
        assert_eq!(
            state.default_device_probe(now + Duration::from_secs(2), "input:Fixed", "output:Fixed"),
            None
        );
    }
}
