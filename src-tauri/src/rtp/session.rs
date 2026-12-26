// RTP session implementation for bidirectional audio transport.
// Includes jitter handling, buffering, and packet loss concealment.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, FromSample, SampleFormat, SampleRate, SizedSample, StreamConfig};
use parking_lot::RwLock;
use ringbuf::{
    traits::{Consumer, Observer, Producer, Split},
    HeapRb,
};
use tracing::{debug, error, info, warn};

use super::audio_quality::{
    soft_limit_to_i16_with_activity, TelephoneBandLimit, UnderrunSmoother, UplinkLevelWindow,
    VoiceInputConditioner,
};
use super::codec::{self, CodecType};
use super::device_open;
use super::device_selection::{DeviceSelection, DeviceWatch};
use super::jitter::{JitterBuffer, JitterConfig, JitterStats};
use super::srtp::{MediaSecurity, TAG_LEN};
use super::startup::RtpStartup;
use crate::models::AnswerAudioPreferences;
use crate::recording::CallRecording;

const MAX_AUDIO_VOLUME_SCALE: f32 = 2.0;
const MIC_AMPLIFICATION_MULTIPLIER: f32 = 3.0;
const MAX_INPUT_GAIN_MULTIPLIER: f32 = 4.0;
const RTP_FRAME_DURATION: Duration = Duration::from_millis(20);
const RTP_AUDIO_CLOCK_RATE_HZ: u64 = 8_000;
const G711_FRAME_SAMPLES: usize = 160;
const REMOTE_SOURCE_PROBATION_MAX_TICKS: u64 = RTP_AUDIO_CLOCK_RATE_HZ / 5;
const MIC_RING_CAPACITY_SAMPLES: usize = 8000;
const MIC_MAX_BUFFERED_FRAMES: usize = 4;
const MIC_TARGET_BUFFERED_FRAMES: usize = 2;
const MIC_QUEUE_DEADBAND_SAMPLES: usize = G711_FRAME_SAMPLES / 2;
const MIC_STARVATION_SOURCE_THRESHOLD: usize = G711_FRAME_SAMPLES - 2;
const MIC_DRIFT_PRESSURE_THRESHOLD: i8 = 4;
const MIC_STARVATION_DECAY: f32 = 0.95;
const MIC_STARVATION_WARMUP_TICKS: u32 = 25;
const RAW_INPUT_RING_MILLIS: u32 = 200;
const RAW_INPUT_RING_MAX_SAMPLES: usize = 38_400;
const CAPTURE_WORKER_BATCH_SAMPLES: usize = 512;
const CAPTURE_WORKER_IDLE_SLEEP: Duration = Duration::from_millis(1);
const PLAYOUT_RING_MILLIS: u32 = 200;
const PLAYOUT_CUSHION_MILLIS: u32 = 40;
const PLAYOUT_DRIFT_DEADBAND_MILLIS: u32 = 5;
const OUTPUT_WATCHDOG_POLL_INTERVAL: Duration = Duration::from_millis(20);
const OUTPUT_RECOVERY_RETRY_DELAY: Duration = Duration::from_millis(500);
const DISABLED_PLAYOUT_WORKER_SLEEP: Duration = Duration::from_millis(5);

// cpal::Stream contains PhantomData<*mut ()> so it is !Send + !Sync.
// Calltrix keeps the stream as an opaque lifetime guard only: callbacks are
// registered during construction, and this wrapper never exposes methods that
// touch backend state from another thread.
struct SendStream(#[allow(dead_code)] cpal::Stream);
// SAFETY: the handle is moved/stored/dropped only. All audio callback execution
// and backend interaction remains owned by cpal.
unsafe impl Send for SendStream {}
// SAFETY: shared references to SendStream do not permit mutation or cpal method
// calls. The wrapper exists only so RtpSession can be held in shared app state.
unsafe impl Sync for SendStream {}

/// One recoverable playback pipeline. The worker owns the producer half of a
/// bounded SPSC ring and performs every operation that is not realtime-safe;
/// the cpal callback owns only the consumer half.
struct OutputRuntime {
    _stream: SendStream,
    worker_stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for OutputRuntime {
    fn drop(&mut self) {
        self.worker_stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Keeps the post-jitter media clock and remote recording alive while no
/// output device runtime is available. It never feeds a device ring.
struct RecoveryPlayoutRuntime {
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for RecoveryPlayoutRuntime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Configuration for creating an RTP session
#[derive(Clone)]
pub struct RtpSessionConfig {
    pub local_ip: String,
    pub remote_addr: Option<SocketAddr>,
    /// Fixed for this session. When true, both workers require negotiated keys.
    pub require_srtp: bool,
    /// Some for incoming calls, including auto-answer. Both directions
    /// remain disabled until SIP applies negotiated media permissions.
    pub answer_audio: Option<AnswerAudioPreferences>,
    pub codec: CodecType,
    pub call_id: u32,
    pub volume_output: f32,
    pub volume_input: f32,
    pub mic_amplification: bool,
    pub input_device_id: Option<String>,
    pub output_device_id: Option<String>,
    pub port_min: u16,
    pub port_max: u16,
    pub on_remote_media_started: Option<Arc<dyn Fn() + Send + Sync>>,
}

struct InitialAudioState {
    muted: Arc<AtomicBool>,
    output_muted: Arc<AtomicBool>,
    tx_media_enabled: Arc<AtomicBool>,
    rx_media_enabled: Arc<AtomicBool>,
}

impl InitialAudioState {
    fn new(answer_audio: Option<AnswerAudioPreferences>) -> Self {
        let preferences = answer_audio.unwrap_or_default();
        Self {
            muted: Arc::new(AtomicBool::new(preferences.microphone_muted)),
            output_muted: Arc::new(AtomicBool::new(preferences.speaker_muted)),
            // A known RTP destination alone cannot authorize media.
            tx_media_enabled: Arc::new(AtomicBool::new(false)),
            rx_media_enabled: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RtpQualitySnapshot {
    pub speaker_muted: bool,
    pub input_enabled: bool,
    pub output_enabled: bool,
    pub capture_epoch: u64,
    pub playout_epoch: u64,
    pub input_callbacks: u64,
    pub output_callbacks: u64,
    pub input_device_errors: u64,
    pub output_device_errors: u64,
    pub output_recoveries: u64,
    pub input_device_available: bool,
    pub output_device_available: bool,
    pub local_port: u16,
    pub has_remote_addr: bool,
    pub is_muted: bool,
    pub is_held: bool,
    pub tx_media_expected: bool,
    pub rx_media_expected: bool,
    pub recv_packets: u32,
    pub rx_wrong_payloads: u64,
    pub rx_invalid_payload_sizes: u64,
    pub jitter_stats: JitterStats,
    pub input_overruns: u64,
    pub input_latency_drops: u64,
    pub input_starvation_frames: u64,
    pub input_starvation_samples: u64,
    pub input_drift_expanded_frames: u64,
    pub input_drift_compressed_frames: u64,
    pub input_queue_depth_samples: u64,
    pub input_limiter_hits: u64,
    pub input_processed_samples: u64,
    pub uplink_rms_dbfs: Option<f32>,
    pub uplink_peak_dbfs: Option<f32>,
    pub send_late_frames: u64,
    pub tx_packets: u64,
    pub tx_would_block: u64,
    pub tx_errors: u64,
    pub output_underruns: u64,
    pub remote_source_changes: u32,
}

/// Active RTP session managing audio capture, playback, and network I/O
pub struct RtpSession {
    pub(crate) startup: Arc<RtpStartup>,
    input_selection: Arc<DeviceSelection>,
    output_selection: Arc<DeviceSelection>,
    quality_observer: parking_lot::Mutex<super::diagnostics::QualityObserver>,
    remote_media_started: Arc<AtomicBool>,
    telemetry: Arc<super::diagnostics::AudioTelemetry>,
    input_callback_count: Arc<AtomicU64>,
    #[allow(dead_code)]
    pub config: RtpSessionConfig,
    pub local_port: u16,
    remote_addr: Arc<RwLock<Option<SocketAddr>>>,
    codec: Arc<RwLock<CodecType>>,
    control: device_open::Control,
    security: Arc<MediaSecurity>,
    #[cfg(windows)]
    timer_active: AtomicBool,
    muted: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
    tx_media_enabled: Arc<AtomicBool>,
    rx_media_enabled: Arc<AtomicBool>,
    input_gain_bits: Arc<AtomicU32>,
    output_scale_bits: Arc<AtomicU32>,
    output_muted: Arc<AtomicBool>,
    #[allow(dead_code)]
    recv_packets: Arc<AtomicU32>,
    /// Negotiated G.711 audio packets received with the other static payload type.
    rx_wrong_payloads: Arc<AtomicU64>,
    /// Negotiated audio packets whose payload was not one fixed 20 ms frame.
    rx_invalid_payload_sizes: Arc<AtomicU64>,
    recording: Arc<RwLock<Option<Arc<CallRecording>>>>,
    jitter_buffer: Arc<parking_lot::Mutex<JitterBuffer>>,
    /// Peak mic input level (0.0..1.0) updated by the input callback.
    /// Read-and-reset: consumers load and swap to 0.
    input_max_level: Arc<AtomicU32>,
    /// Peak speaker output level (0.0..1.0) updated by the output callback.
    output_max_level: Arc<AtomicU32>,
    /// Samples dropped from bounded capture queues. This combines raw
    /// device-rate callback-ring drops and processed 8 kHz send-ring drops.
    input_overruns: Arc<AtomicU64>,
    /// Stale mic samples dropped by the sender to keep mouth-to-ear latency bounded.
    input_latency_drops: Arc<AtomicU64>,
    /// Active uplink frames that needed missing microphone samples concealed.
    input_starvation_frames: Arc<AtomicU64>,
    /// Missing microphone samples concealed across active uplink frames.
    input_starvation_samples: Arc<AtomicU64>,
    /// Uplink frames expanded from 159 to 160 samples to correct slow capture drift.
    input_drift_expanded_frames: Arc<AtomicU64>,
    /// Uplink frames compressed from 161 to 160 samples to correct fast capture drift.
    input_drift_compressed_frames: Arc<AtomicU64>,
    /// Current microphone send-ring depth after the latest assembled frame.
    input_queue_depth_samples: Arc<AtomicU64>,
    /// Captured samples whose post-gain level entered the soft limiter.
    input_limiter_hits: Arc<AtomicU64>,
    /// Captured 8 kHz samples processed before entering the send ring.
    input_processed_samples: Arc<AtomicU64>,
    /// Generation bumped whenever queued microphone audio must be discarded.
    capture_reset_epoch: Arc<AtomicU64>,
    /// Recent one-second uplink PCM RMS in dBFS, stored as f32 bits.
    uplink_rms_dbfs_bits: Arc<AtomicU32>,
    /// Recent one-second uplink PCM peak in dBFS, stored as f32 bits.
    uplink_peak_dbfs_bits: Arc<AtomicU32>,
    /// Send ticks that were late enough to resynchronize instead of bursting RTP.
    send_late_frames: Arc<AtomicU64>,
    /// RTP packets successfully sent to the negotiated remote address.
    tx_packets: Arc<AtomicU64>,
    /// RTP packets skipped because the UDP socket could not accept them in time.
    tx_would_block: Arc<AtomicU64>,
    /// Non-transient UDP send failures and unexpected short datagram writes.
    tx_errors: Arc<AtomicU64>,
    /// Playback callbacks that exhausted the worker-to-device SPSC ring.
    output_underruns: Arc<AtomicU64>,
    /// Generation bumped whenever queued playout audio must be discarded.
    playout_reset_epoch: Arc<AtomicU64>,
    /// Times the remote RTP destination was refreshed from incoming media.
    remote_source_changes: Arc<AtomicU32>,
}

impl RtpSession {
    /// Start a new RTP session.  Must be called from an async (tokio) context.
    pub async fn start(config: RtpSessionConfig) -> Result<Arc<Self>, String> {
        let session = device_open::open(move |attempt| Self::open(config, attempt)).await?;
        // Accepting the devices enables the timer only. SIP authorizes
        // early or connected media separately after validating SDP.
        #[cfg(windows)]
        if unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) } == 0 {
            session.timer_active.store(true, Ordering::Release);
        }
        info!("[RTP] Session started on port {}", session.local_port);
        Ok(session)
    }

    fn open(
        config: RtpSessionConfig,
        attempt: &device_open::Attempt,
    ) -> Result<(Arc<Self>, impl FnOnce()), String> {
        info!(
            "[RTP] Starting session for call {} codec={}",
            config.call_id,
            config.codec.name()
        );

        let running = Arc::clone(&attempt.running);
        let security = Arc::new(MediaSecurity::new(config.require_srtp));
        let held = Arc::new(AtomicBool::new(false));
        let startup = Arc::new(RtpStartup::default());
        let InitialAudioState {
            muted,
            output_muted,
            tx_media_enabled,
            rx_media_enabled,
        } = InitialAudioState::new(config.answer_audio);
        let recv_packets = Arc::new(AtomicU32::new(0));
        let remote_media_started = Arc::new(AtomicBool::new(false));
        let rx_wrong_payloads = Arc::new(AtomicU64::new(0));
        let rx_invalid_payload_sizes = Arc::new(AtomicU64::new(0));
        let remote_addr = Arc::new(RwLock::new(config.remote_addr));
        let codec = Arc::new(RwLock::new(config.codec));
        let initial_input_gain =
            input_gain_from_settings(config.volume_input, config.mic_amplification);
        let input_gain_bits = Arc::new(AtomicU32::new(initial_input_gain.to_bits()));
        // volume_output is already normalized 0.0..1.0 (UI stores 0-100 → 0.0-1.0).
        // Allow a small boost up to 2.0 (200%) but never divide by 32767 here.
        let initial_output_scale = output_scale_from_setting(config.volume_output);
        let output_scale_bits = Arc::new(AtomicU32::new(initial_output_scale.to_bits()));

        // ── 1. Ring buffers ─────────────────────────────────
        // mic_ring: capture callback → send thread
        // play_ring: recv thread → playback callback
        let mic_ring = HeapRb::<i16>::new(MIC_RING_CAPACITY_SAMPLES);
        let (mic_producer, mic_consumer) = mic_ring.split();

        // Jitter buffer for smooth playback (replaces raw ring buffer)
        let jitter_buffer = Arc::new(parking_lot::Mutex::new(JitterBuffer::new(JitterConfig {
            min_depth: 3,    // 60ms prefetch — good balance
            max_depth: 10,   // 200ms max
            frame_size: 160, // 20ms at 8kHz
        })));
        let recording: Arc<RwLock<Option<Arc<CallRecording>>>> = Arc::new(RwLock::new(None));

        // ── 2. Audio streams ────────────────────────────────
        let host = cpal::default_host();
        let telemetry = Arc::new(super::diagnostics::AudioTelemetry::default());
        let input_selection = DeviceSelection::new(config.input_device_id.clone());
        let output_selection = DeviceSelection::new(config.output_device_id.clone());

        // --- Input (microphone) ---
        attempt.check()?;
        let input_device = find_device(&host, config.input_device_id.as_deref(), true)?;
        attempt.check()?;
        let recovery_device_name = input_device
            .name()
            .map_err(|_| "Input device identity unavailable")?;
        let input_watch = DeviceWatch::new(
            Arc::clone(&input_selection),
            recovery_device_name,
            Instant::now(),
        );

        // Input diagnostics shared with send thread
        let input_callback_count = Arc::new(AtomicU64::new(0));
        let input_max_level = Arc::new(AtomicU32::new(0)); // stores f32 bits
        let input_nonzero_count = Arc::new(AtomicU64::new(0));
        let input_overruns = Arc::new(AtomicU64::new(0));
        let input_latency_drops = Arc::new(AtomicU64::new(0));
        let input_starvation_frames = Arc::new(AtomicU64::new(0));
        let input_starvation_samples = Arc::new(AtomicU64::new(0));
        let input_drift_expanded_frames = Arc::new(AtomicU64::new(0));
        let input_drift_compressed_frames = Arc::new(AtomicU64::new(0));
        let input_queue_depth_samples = Arc::new(AtomicU64::new(0));
        let input_limiter_hits = Arc::new(AtomicU64::new(0));
        let input_processed_samples = Arc::new(AtomicU64::new(0));
        let capture_reset_epoch = Arc::new(AtomicU64::new(0));
        let capture_callback_epoch = Arc::new(AtomicU64::new(0));
        let capture_worker_epoch = Arc::new(AtomicU64::new(0));
        let input_stream_errored = Arc::new(AtomicBool::new(false));
        let uplink_rms_dbfs_bits = Arc::new(AtomicU32::new(f32::NAN.to_bits()));
        let uplink_peak_dbfs_bits = Arc::new(AtomicU32::new(f32::NAN.to_bits()));
        let send_late_frames = Arc::new(AtomicU64::new(0));
        let tx_packets = Arc::new(AtomicU64::new(0));
        let tx_would_block = Arc::new(AtomicU64::new(0));
        let tx_errors = Arc::new(AtomicU64::new(0));
        let remote_source_changes = Arc::new(AtomicU32::new(0));

        attempt.check()?;
        let (input_stream_config, input_sample_format) = get_device_config(&input_device, true)?;
        attempt.check()?;
        let input_device_rate = input_stream_config.sample_rate.0;
        let input_device_channels = input_stream_config.channels as usize;
        if input_device_rate == 0 || input_device_channels == 0 {
            return Err("Input device reported an invalid stream configuration".to_string());
        }
        info!(
            "[RTP] Input device: rate={input_device_rate} channels={input_device_channels} format={:?}",
            input_sample_format
        );

        let gain = f32::from_bits(input_gain_bits.load(Ordering::Relaxed));
        info!(
            "[RTP] Mic settings: volume_input={:.2} mic_boost={} input_gain_x={:.2}",
            normalize_volume_setting(config.volume_input),
            config.mic_amplification,
            gain / 32767.0
        );
        if gain < 1.0 {
            warn!(
                "[RTP] Mic gain is very low ({:.2})! Check volume_input setting.",
                gain
            );
        }

        // Realtime callback -> capture worker. The callback only converts and
        // downmixes into this bounded, preallocated raw-mono ring.
        let raw_input_ring = HeapRb::<f32>::new(raw_input_ring_capacity(input_device_rate));
        let (raw_input_producer, raw_input_consumer) = raw_input_ring.split();
        let input_stream_shared = InputStreamShared {
            telemetry: Arc::clone(&telemetry),
            running: Arc::clone(&running),
            muted: Arc::clone(&muted),
            held: Arc::clone(&held),
            tx_media_enabled: Arc::clone(&tx_media_enabled),
            reset_epoch: Arc::clone(&capture_reset_epoch),
            callback_epoch: Arc::clone(&capture_callback_epoch),
            callback_count: Arc::clone(&input_callback_count),
            max_level: Arc::clone(&input_max_level),
            nonzero_count: Arc::clone(&input_nonzero_count),
            overrun_count: Arc::clone(&input_overruns),
            error_flag: Arc::clone(&input_stream_errored),
        };
        let input_stream_active = Arc::new(AtomicBool::new(true));
        attempt.check()?;
        let input_stream = match input_sample_format {
            SampleFormat::F32 => build_capture_stream(
                &input_device,
                &input_stream_config,
                input_device_channels,
                raw_input_producer,
                input_stream_shared.clone(),
                Arc::clone(&input_stream_active),
                |sample: &f32| *sample,
            ),
            SampleFormat::I16 => build_capture_stream(
                &input_device,
                &input_stream_config,
                input_device_channels,
                raw_input_producer,
                input_stream_shared.clone(),
                Arc::clone(&input_stream_active),
                |sample: &i16| *sample as f32 / 32768.0,
            ),
            SampleFormat::U16 => build_capture_stream(
                &input_device,
                &input_stream_config,
                input_device_channels,
                raw_input_producer,
                input_stream_shared.clone(),
                Arc::clone(&input_stream_active),
                |sample: &u16| (*sample as f32 - 32768.0) / 32768.0,
            ),
            other => {
                return Err(format!("Unsupported input sample format: {other:?}"));
            }
        }
        .map_err(|e| format!("build input stream: {e}"))?;

        // --- Output (playback) with jitter buffer ---
        // The watchdog replaces the complete output runtime if the device is lost.
        let output_stream_holder: Arc<parking_lot::Mutex<Option<OutputRuntime>>> =
            Arc::new(parking_lot::Mutex::new(None));

        // Flag set by the stream error callback when the device becomes unavailable.
        let output_stream_errored = Arc::new(AtomicBool::new(false));
        let output_max_level = Arc::new(AtomicU32::new(0u32));
        let output_underruns = Arc::new(AtomicU64::new(0));
        let playout_reset_epoch = Arc::new(AtomicU64::new(0));

        // Build the initial output stream and store it.
        let output_device_name;
        {
            attempt.check()?;
            let device = find_device(&host, config.output_device_id.as_deref(), false)?;
            attempt.check()?;
            output_device_name = device
                .name()
                .map_err(|_| "Output device identity unavailable")?;
            attempt.check()?;
            let runtime = build_output_runtime(
                &device,
                OutputStreamShared {
                    telemetry: Arc::clone(&telemetry),
                    jitter_buffer: Arc::clone(&jitter_buffer),
                    recording: Arc::clone(&recording),
                    running: Arc::clone(&running),
                    error_flag: Arc::clone(&output_stream_errored),
                    output_scale_bits: Arc::clone(&output_scale_bits),
                    output_muted: Arc::clone(&output_muted),
                    held: Arc::clone(&held),
                    rx_media_enabled: Arc::clone(&rx_media_enabled),
                    output_max_level: Arc::clone(&output_max_level),
                    output_underruns: Arc::clone(&output_underruns),
                    reset_epoch: Arc::clone(&playout_reset_epoch),
                    playout_enabled: Arc::new(AtomicBool::new(true)),
                    call_id: config.call_id,
                },
                Some(attempt),
            )?;
            *output_stream_holder.lock() = Some(runtime);
        }

        // Driver calls cannot be interrupted safely. If one returns late,
        // unwind these gated streams without binding a port or starting any
        // transport or device recovery workers.
        attempt.check()?;
        input_stream
            .play()
            .map_err(|e| format!("play input: {e}"))?;
        attempt.check()?;

        // ── 3. Bind UDP socket ──────────────────────────────
        let socket = bind_udp(attempt, &config.local_ip, config.port_min, config.port_max)?;
        let local_port = socket
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?
            .port();
        let socket_recv = socket
            .try_clone()
            .map_err(|e| format!("socket clone: {e}"))?;
        socket
            .set_write_timeout(Some(Duration::from_millis(5)))
            .map_err(|e| format!("set_write_timeout: {e}"))?;
        socket_recv
            .set_read_timeout(Some(Duration::from_millis(5)))
            .map_err(|e| format!("set_read_timeout: {e}"))?;
        let socket = Arc::new(socket);
        let socket_recv = Arc::new(socket_recv);
        attempt.check()?;
        info!("[RTP] Bound to port {local_port}");

        // One worker owns replacement after loss, explicit selection or a changed
        // default endpoint. The realtime callbacks never enumerate devices.
        let output_watchdog = {
            let errored = Arc::clone(&output_stream_errored);
            let telemetry_w = Arc::clone(&telemetry);
            let running_w = Arc::clone(&running);
            let holder = Arc::clone(&output_stream_holder);
            let jb_w = Arc::clone(&jitter_buffer);
            let mut device_watch = DeviceWatch::new(
                Arc::clone(&output_selection),
                output_device_name,
                Instant::now(),
            );
            let output_scale_bits_w = Arc::clone(&output_scale_bits);
            let output_muted_w = Arc::clone(&output_muted);
            let held_w = Arc::clone(&held);
            let rx_media_enabled_w = Arc::clone(&rx_media_enabled);
            let output_max_level_w = Arc::clone(&output_max_level);
            let output_underruns_w = Arc::clone(&output_underruns);
            let recording_w = Arc::clone(&recording);
            let reset_epoch_w = Arc::clone(&playout_reset_epoch);
            let call_id = config.call_id;
            let watchdog = std::thread::Builder::new()
                .name(format!("rtp-output-watchdog-{call_id}"))
                .spawn(move || {
                    let mut recovering = false;
                    let mut next_attempt = Instant::now();
                    let mut next_fallback_attempt = Instant::now();
                    let mut fallback: Option<RecoveryPlayoutRuntime> = None;
                    let mut callback_baseline = 0;
                    let mut awaiting_callbacks = true;
                    let mut replacement = false;
                    let mut last_callbacks = 0;
                    let mut last_callback_progress = Instant::now();
                    while running_w.load(Ordering::Relaxed) {
                        std::thread::sleep(OUTPUT_WATCHDOG_POLL_INTERVAL);
                        if !running_w.load(Ordering::Acquire) {
                            break;
                        }
                        let selection_changed = device_watch.poll(Instant::now(), || {
                            cpal::default_host()
                                .default_output_device()
                                .and_then(|device| device.name().ok())
                        });
                        let callbacks = telemetry_w.output_callbacks.load(Ordering::Acquire);
                        if callbacks != last_callbacks {
                            last_callbacks = callbacks;
                            last_callback_progress = Instant::now();
                        }
                        let failed = errored.swap(false, Ordering::AcqRel)
                            || (!recovering
                                && last_callback_progress.elapsed() >= Duration::from_secs(2));
                        if failed || selection_changed {
                            if failed && !recovering {
                                warn!("[RTP] Output device lost — recovering...");
                            }
                            device_watch.unavailable();
                            telemetry_w
                                .output_unavailable
                                .store(true, Ordering::Release);
                            recovering = true;
                            next_attempt = Instant::now()
                                + if selection_changed {
                                    Duration::ZERO
                                } else {
                                    OUTPUT_RECOVERY_RETRY_DELAY
                                };
                            next_fallback_attempt = Instant::now();

                            // Replace the complete stream/worker/ring pipeline;
                            // no stale samples can cross the recovery boundary.
                            let stale_runtime = holder.lock().take();
                            drop(stale_runtime);
                            callback_baseline =
                                telemetry_w.output_callbacks.load(Ordering::Acquire);
                            awaiting_callbacks = true;
                            replacement = true;
                        }

                        if !recovering {
                            if awaiting_callbacks
                                && telemetry_w.output_callbacks.load(Ordering::Acquire)
                                    != callback_baseline
                            {
                                device_watch.confirm();
                                telemetry_w
                                    .output_unavailable
                                    .store(false, Ordering::Release);
                                if replacement {
                                    telemetry_w
                                        .output_recoveries
                                        .fetch_add(1, Ordering::Relaxed);
                                    info!("[RTP] Output callbacks recovered");
                                }
                                awaiting_callbacks = false;
                            }
                            continue;
                        }

                        if fallback.is_none() && Instant::now() >= next_fallback_attempt {
                            match build_recovery_playout_runtime(
                                Arc::clone(&jb_w),
                                Arc::clone(&recording_w),
                                Arc::clone(&running_w),
                                Arc::clone(&held_w),
                                Arc::clone(&rx_media_enabled_w),
                                call_id,
                            ) {
                                Ok(runtime) => fallback = Some(runtime),
                                Err(_) => {
                                    error!("[RTP] Recovery playout worker could not start");
                                    next_fallback_attempt =
                                        Instant::now() + OUTPUT_RECOVERY_RETRY_DELAY;
                                }
                            }
                        }

                        if Instant::now() < next_attempt {
                            continue;
                        }

                        let host2 = cpal::default_host();
                        // No default endpoint is an unavailable target, never an
                        // instruction to silently choose a different explicit one.
                        let device = device_watch
                            .target
                            .as_deref()
                            .ok_or_else(|| "Output device unavailable".to_string())
                            .and_then(|name| find_named_device(&host2, name, false));
                        match device {
                            Ok(dev) => {
                                // The fallback remains the sole jitter consumer
                                // while this gated device runtime is built.
                                let playout_enabled = Arc::new(AtomicBool::new(false));
                                reset_epoch_w.fetch_add(1, Ordering::AcqRel);
                                match build_output_runtime(
                                    &dev,
                                    OutputStreamShared {
                                        telemetry: Arc::clone(&telemetry_w),
                                        jitter_buffer: Arc::clone(&jb_w),
                                        recording: Arc::clone(&recording_w),
                                        running: Arc::clone(&running_w),
                                        error_flag: Arc::clone(&errored),
                                        output_scale_bits: Arc::clone(&output_scale_bits_w),
                                        output_muted: Arc::clone(&output_muted_w),
                                        held: Arc::clone(&held_w),
                                        rx_media_enabled: Arc::clone(&rx_media_enabled_w),
                                        output_max_level: Arc::clone(&output_max_level_w),
                                        output_underruns: Arc::clone(&output_underruns_w),
                                        reset_epoch: Arc::clone(&reset_epoch_w),
                                        playout_enabled: Arc::clone(&playout_enabled),
                                        call_id,
                                    },
                                    None,
                                ) {
                                    Ok(runtime) => {
                                        if errored.load(Ordering::Acquire) {
                                            drop(runtime);
                                            next_attempt =
                                                Instant::now() + OUTPUT_RECOVERY_RETRY_DELAY;
                                            continue;
                                        }
                                        let recovery_playout = fallback.take();
                                        drop(recovery_playout);
                                        if !running_w.load(Ordering::Acquire) {
                                            drop(runtime);
                                            break;
                                        }
                                        playout_enabled.store(true, Ordering::Release);
                                        info!("[RTP] Output stream opened; awaiting callbacks");
                                        *holder.lock() = Some(runtime);
                                        recovering = false;
                                        last_callback_progress = Instant::now();
                                    }
                                    Err(_) => {
                                        error!("[RTP] Recovery output stream could not open");
                                        next_attempt = Instant::now() + OUTPUT_RECOVERY_RETRY_DELAY;
                                    }
                                }
                            }
                            Err(_) => {
                                debug!("[RTP] Selected output device remains unavailable");
                                next_attempt = Instant::now() + OUTPUT_RECOVERY_RETRY_DELAY;
                            }
                        }
                    }
                    drop(fallback);
                    info!("[RTP] Output watchdog stopped");
                });
            match watchdog {
                Ok(worker) => worker,
                Err(e) => {
                    cleanup_workers(
                        running.as_ref(),
                        None,
                        None,
                        None,
                        None,
                        output_stream_holder.as_ref(),
                    );
                    return Err(format!("spawn output watchdog: {e}"));
                }
            }
        };

        // ── 4. RTP send thread (dedicated OS thread) ────────
        let send_thread = {
            let security = Arc::clone(&security);
            let mic_cons = mic_consumer;
            let socket2 = Arc::clone(&socket);
            let remote2 = Arc::clone(&remote_addr);
            let running2 = Arc::clone(&running);
            let recording2 = Arc::clone(&recording);
            let codec_shared = Arc::clone(&codec);
            let held2 = Arc::clone(&held);
            let muted2 = Arc::clone(&muted);
            let tx_media_enabled2 = Arc::clone(&tx_media_enabled);
            let call_id = config.call_id;
            let diagnostics = SendThreadDiagnostics {
                startup: Arc::clone(&startup),
                input_callback_count: Arc::clone(&input_callback_count),
                input_max_level: Arc::clone(&input_max_level),
                input_nonzero_count: Arc::clone(&input_nonzero_count),
                input_latency_drops: Arc::clone(&input_latency_drops),
                input_starvation_frames: Arc::clone(&input_starvation_frames),
                input_starvation_samples: Arc::clone(&input_starvation_samples),
                input_drift_expanded_frames: Arc::clone(&input_drift_expanded_frames),
                input_drift_compressed_frames: Arc::clone(&input_drift_compressed_frames),
                input_queue_depth_samples: Arc::clone(&input_queue_depth_samples),
                capture_reset_epoch: Arc::clone(&capture_reset_epoch),
                capture_worker_epoch: Arc::clone(&capture_worker_epoch),
                uplink_rms_dbfs_bits: Arc::clone(&uplink_rms_dbfs_bits),
                uplink_peak_dbfs_bits: Arc::clone(&uplink_peak_dbfs_bits),
                send_late_frames: Arc::clone(&send_late_frames),
                tx_packets: Arc::clone(&tx_packets),
                tx_would_block: Arc::clone(&tx_would_block),
                tx_errors: Arc::clone(&tx_errors),
            };

            let worker = std::thread::Builder::new()
                .name(format!("rtp-send-{call_id}"))
                .spawn(move || {
                    // Wrap in catch_unwind for safety
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        rtp_send_thread(
                            mic_cons,
                            socket2,
                            remote2,
                            running2,
                            codec_shared,
                            recording2,
                            held2,
                            muted2,
                            tx_media_enabled2,
                            security,
                            diagnostics,
                        );
                    }));
                    if result.is_err() {
                        error!("[RTP] Send stopped unexpectedly");
                    }
                });
            match worker {
                Ok(worker) => worker,
                Err(e) => {
                    cleanup_workers(
                        running.as_ref(),
                        None,
                        None,
                        None,
                        Some(output_watchdog),
                        output_stream_holder.as_ref(),
                    );
                    return Err(format!("spawn send thread: {e}"));
                }
            }
        };

        // ── 5. RTP receive thread (dedicated OS thread) ─────
        let recv_thread = {
            let security = Arc::clone(&security);
            let jb = Arc::clone(&jitter_buffer);
            let socket2 = Arc::clone(&socket_recv);
            let running2 = Arc::clone(&running);
            let recv_pkts = Arc::clone(&recv_packets);
            let wrong_payloads = Arc::clone(&rx_wrong_payloads);
            let invalid_payload_sizes = Arc::clone(&rx_invalid_payload_sizes);
            let codec_shared = Arc::clone(&codec);
            let remote2 = Arc::clone(&remote_addr);
            let remote_source_changes2 = Arc::clone(&remote_source_changes);
            let held2 = Arc::clone(&held);
            let rx_media_enabled2 = Arc::clone(&rx_media_enabled);
            let receive_startup = Arc::clone(&startup);
            let notify = config.on_remote_media_started.clone();
            let media_started = Arc::clone(&remote_media_started);
            let on_remote_media_started: Option<Arc<dyn Fn() + Send + Sync>> =
                Some(Arc::new(move || {
                    media_started.store(true, Ordering::Release);
                    if let Some(notify) = &notify {
                        notify();
                    }
                }));
            let call_id = config.call_id;

            let worker = std::thread::Builder::new()
                .name(format!("rtp-recv-{call_id}"))
                .spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        rtp_recv_thread(
                            jb,
                            socket2,
                            running2,
                            codec_shared,
                            recv_pkts,
                            wrong_payloads,
                            invalid_payload_sizes,
                            remote2,
                            remote_source_changes2,
                            held2,
                            rx_media_enabled2,
                            security,
                            on_remote_media_started,
                            receive_startup,
                        );
                    }));
                    if result.is_err() {
                        error!("[RTP] Recv stopped unexpectedly");
                    }
                });
            match worker {
                Ok(worker) => worker,
                Err(e) => {
                    cleanup_workers(
                        running.as_ref(),
                        None,
                        Some(send_thread),
                        None,
                        Some(output_watchdog),
                        output_stream_holder.as_ref(),
                    );
                    return Err(format!("spawn recv thread: {e}"));
                }
            }
        };

        let input_runtime = InputRuntime {
            active: input_stream_active,
            _stream: SendStream(input_stream),
            raw_consumer: raw_input_consumer,
            device_rate: input_device_rate,
        };
        let capture_worker = {
            let capture_shared = CaptureWorkerShared {
                running: Arc::clone(&running),
                muted: Arc::clone(&muted),
                held: Arc::clone(&held),
                tx_media_enabled: Arc::clone(&tx_media_enabled),
                input_gain_bits: Arc::clone(&input_gain_bits),
                reset_epoch: Arc::clone(&capture_reset_epoch),
                callback_epoch: Arc::clone(&capture_callback_epoch),
                worker_epoch: Arc::clone(&capture_worker_epoch),
                error_flag: Arc::clone(&input_stream_errored),
                overrun_count: Arc::clone(&input_overruns),
                limiter_hits: Arc::clone(&input_limiter_hits),
                processed_samples: Arc::clone(&input_processed_samples),
            };
            let call_id = config.call_id;
            let worker = std::thread::Builder::new()
                .name(format!("rtp-capture-{call_id}"))
                .spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        capture_worker_thread(
                            input_runtime,
                            input_stream_shared,
                            input_watch,
                            mic_producer,
                            capture_shared,
                            call_id,
                        );
                    }));
                    if result.is_err() {
                        error!("[RTP] Capture worker stopped unexpectedly");
                    }
                });
            match worker {
                Ok(worker) => worker,
                Err(e) => {
                    cleanup_workers(
                        running.as_ref(),
                        None,
                        Some(send_thread),
                        Some(recv_thread),
                        Some(output_watchdog),
                        output_stream_holder.as_ref(),
                    );
                    return Err(format!("spawn capture worker: {e}"));
                }
            }
        };

        let session = Arc::new(Self {
            startup,
            input_selection,
            output_selection,
            quality_observer: parking_lot::Mutex::new(super::diagnostics::QualityObserver::new(
                Instant::now(),
            )),
            remote_media_started,
            telemetry,
            input_callback_count,
            config,
            local_port,
            remote_addr,
            codec,
            control: attempt.control(),
            security,
            #[cfg(windows)]
            timer_active: AtomicBool::new(false),
            muted,
            held,
            tx_media_enabled,
            rx_media_enabled,
            input_gain_bits,
            output_scale_bits,
            output_muted,
            recv_packets,
            rx_wrong_payloads,
            rx_invalid_payload_sizes,
            recording,
            jitter_buffer,
            input_max_level,
            output_max_level,
            input_overruns,
            input_latency_drops,
            input_starvation_frames,
            input_starvation_samples,
            input_drift_expanded_frames,
            input_drift_compressed_frames,
            input_queue_depth_samples,
            input_limiter_hits,
            input_processed_samples,
            capture_reset_epoch,
            uplink_rms_dbfs_bits,
            uplink_peak_dbfs_bits,
            send_late_frames,
            tx_packets,
            tx_would_block,
            tx_errors,
            output_underruns,
            playout_reset_epoch,
            remote_source_changes,
        });

        // These handles stay on the opening thread. A blocked driver can
        // occupy one cleanup slot, but cannot stall a SIP command or timer.
        let cleanup = move || {
            cleanup_workers(
                &running,
                Some(capture_worker),
                Some(send_thread),
                Some(recv_thread),
                Some(output_watchdog),
                &output_stream_holder,
            );
        };
        Ok((session, cleanup))
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub(crate) fn set_srtp(&self, local: &[u8; 30], remote: &[u8; 30]) -> Result<(), String> {
        if !self.control.is_running() {
            return Err("Audio session has stopped".into());
        }
        self.security.install(local, remote)
    }

    pub fn update_audio_devices(&self, input: Option<&str>, output: Option<&str>) {
        self.input_selection.request(input);
        self.output_selection.request(output);
    }

    pub fn input_device_status(&self) -> crate::models::ActiveAudioDevice {
        self.input_selection.snapshot()
    }

    pub fn output_device_status(&self) -> crate::models::ActiveAudioDevice {
        self.output_selection.snapshot()
    }

    pub fn remote_media_started(&self) -> bool {
        self.remote_media_started.load(Ordering::Acquire)
    }

    pub fn active_audio_devices(
        &self,
    ) -> (
        crate::models::ActiveAudioDevice,
        crate::models::ActiveAudioDevice,
    ) {
        (self.input_device_status(), self.output_device_status())
    }

    /// Local diagnostics only; sampled by the IPC reader, never on a device callback.
    pub fn quality_issue_codes(
        &self,
        snapshot: RtpQualitySnapshot,
    ) -> Vec<crate::models::CallMediaIssue> {
        self.quality_observer
            .lock()
            .observe(Instant::now(), snapshot)
    }

    pub fn set_remote_addr(&self, addr: SocketAddr) {
        *self.remote_addr.write() = Some(addr);
        info!("[RTP] Remote media destination updated");
    }

    pub fn set_codec(&self, new_codec: CodecType) {
        *self.codec.write() = new_codec;
        info!("[RTP] Codec updated to {}", new_codec.name());
    }

    /// Called once under the SIP answer claim after a full 200 OK send and the
    /// report boundary. Both directions were closed before workers started.
    /// Resetting after opening would discard the first newly admitted audio.
    pub(crate) fn activate_incoming_media(&self, tx_enabled: bool, rx_enabled: bool) {
        if self.config.answer_audio.is_none()
            || !self.control.is_running()
            || !self.security.ready()
        {
            return;
        }
        update_media_permission_atomics(
            &self.tx_media_enabled,
            &self.rx_media_enabled,
            tx_enabled,
            rx_enabled,
        );
    }

    /// Apply the local media permissions negotiated by SDP. Local hold remains
    /// an independent policy and is intersected with these permissions by the
    /// capture, sender, receiver, and playout paths.
    pub fn set_media_permissions(&self, tx_enabled: bool, rx_enabled: bool) {
        let ready = self.control.is_running() && self.security.ready();
        let (tx_enabled, rx_enabled) = (tx_enabled && ready, rx_enabled && ready);
        let transition = update_media_permission_atomics(
            self.tx_media_enabled.as_ref(),
            self.rx_media_enabled.as_ref(),
            tx_enabled,
            rx_enabled,
        );

        if transition.tx_changed {
            self.capture_reset_epoch.fetch_add(1, Ordering::AcqRel);
        }
        if transition.rx_changed {
            self.jitter_buffer.lock().reset();
            self.playout_reset_epoch.fetch_add(1, Ordering::AcqRel);
        }
        debug!("[RTP] Negotiated media permissions: tx={tx_enabled} rx={rx_enabled}");
    }

    pub fn set_muted(&self, muted: bool) {
        let previous = self.muted.swap(muted, Ordering::AcqRel);
        if previous != muted {
            self.capture_reset_epoch.fetch_add(1, Ordering::AcqRel);
        }
        debug!("[RTP] Muted: {muted}");
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn set_output_muted(&self, muted: bool) {
        self.output_muted.store(muted, Ordering::Relaxed);
        debug!("[RTP] Output muted: {muted}");
    }

    pub fn set_held(&self, held: bool) {
        let previous = self.held.swap(held, Ordering::AcqRel);
        if previous != held {
            self.capture_reset_epoch.fetch_add(1, Ordering::AcqRel);
        }
        // Reset jitter buffer on any hold state change to prevent desync
        {
            let mut jb = self.jitter_buffer.lock();
            jb.reset();
        }
        self.playout_reset_epoch.fetch_add(1, Ordering::AcqRel);
        debug!("[RTP] Held: {held} (jitter buffer reset)");
    }

    pub fn update_volume_levels(
        &self,
        volume_output: f32,
        volume_input: f32,
        mic_amplification: bool,
    ) {
        let output_scale = output_scale_from_setting(volume_output);
        self.output_scale_bits
            .store(output_scale.to_bits(), Ordering::Relaxed);

        let input_gain = input_gain_from_settings(volume_input, mic_amplification);
        self.input_gain_bits
            .store(input_gain.to_bits(), Ordering::Relaxed);

        debug!(
            "[RTP] Updated runtime volume levels: output={:.2} input={:.2} mic_boost={}",
            output_scale,
            normalize_volume_setting(volume_input),
            mic_amplification
        );
    }

    /// Read the current peak mic level (0.0..1.0) and reset it to 0.
    pub fn get_mic_level(&self) -> f32 {
        let bits = self.input_max_level.swap(0, Ordering::Relaxed);
        f32::from_bits(bits).clamp(0.0, 1.0)
    }

    /// Read the current peak speaker level (0.0..1.0) and reset it to 0.
    pub fn get_speaker_level(&self) -> f32 {
        let bits = self.output_max_level.swap(0, Ordering::Relaxed);
        f32::from_bits(bits).clamp(0.0, 1.0)
    }

    pub fn quality_snapshot(&self) -> RtpQualitySnapshot {
        // Drop each existing media guard before acquiring another or reading
        // the remaining atomics; diagnostics must not introduce nested locks.
        let stats = self.jitter_buffer.lock().stats();
        let remote = self.remote_addr.read().is_some();
        self.snapshot(stats, remote)
    }

    fn snapshot(&self, jitter_stats: JitterStats, has_remote_addr: bool) -> RtpQualitySnapshot {
        let is_held = self.held.load(Ordering::Relaxed);
        RtpQualitySnapshot {
            local_port: self.local_port,
            has_remote_addr,
            speaker_muted: self.output_muted.load(Ordering::Relaxed),
            input_enabled: f32::from_bits(self.input_gain_bits.load(Ordering::Relaxed)) > 0.0,
            output_enabled: f32::from_bits(self.output_scale_bits.load(Ordering::Relaxed)) > 0.0,
            capture_epoch: self.capture_reset_epoch.load(Ordering::Acquire),
            playout_epoch: self.playout_reset_epoch.load(Ordering::Acquire),
            input_callbacks: self.input_callback_count.load(Ordering::Relaxed),
            output_callbacks: self.telemetry.output_callbacks.load(Ordering::Relaxed),
            input_device_errors: self.telemetry.input_errors.load(Ordering::Relaxed),
            output_device_errors: self.telemetry.output_errors.load(Ordering::Relaxed),
            output_recoveries: self.telemetry.output_recoveries.load(Ordering::Relaxed),
            input_device_available: !self.telemetry.input_unavailable.load(Ordering::Relaxed),
            output_device_available: !self.telemetry.output_unavailable.load(Ordering::Relaxed),
            is_muted: self.muted.load(Ordering::Relaxed),
            is_held,
            tx_media_expected: self.tx_media_enabled.load(Ordering::Acquire) && !is_held,
            rx_media_expected: self.rx_media_enabled.load(Ordering::Acquire) && !is_held,
            recv_packets: self.recv_packets.load(Ordering::Relaxed),
            rx_wrong_payloads: self.rx_wrong_payloads.load(Ordering::Relaxed),
            rx_invalid_payload_sizes: self.rx_invalid_payload_sizes.load(Ordering::Relaxed),
            jitter_stats,
            input_overruns: self.input_overruns.load(Ordering::Relaxed),
            input_latency_drops: self.input_latency_drops.load(Ordering::Relaxed),
            input_starvation_frames: self.input_starvation_frames.load(Ordering::Relaxed),
            input_starvation_samples: self.input_starvation_samples.load(Ordering::Relaxed),
            input_drift_expanded_frames: self.input_drift_expanded_frames.load(Ordering::Relaxed),
            input_drift_compressed_frames: self
                .input_drift_compressed_frames
                .load(Ordering::Relaxed),
            input_queue_depth_samples: self.input_queue_depth_samples.load(Ordering::Relaxed),
            input_limiter_hits: self.input_limiter_hits.load(Ordering::Relaxed),
            input_processed_samples: self.input_processed_samples.load(Ordering::Relaxed),
            uplink_rms_dbfs: load_finite_f32(self.uplink_rms_dbfs_bits.as_ref()),
            uplink_peak_dbfs: load_finite_f32(self.uplink_peak_dbfs_bits.as_ref()),
            send_late_frames: self.send_late_frames.load(Ordering::Relaxed),
            tx_packets: self.tx_packets.load(Ordering::Acquire),
            tx_would_block: self.tx_would_block.load(Ordering::Relaxed),
            tx_errors: self.tx_errors.load(Ordering::Relaxed),
            output_underruns: self.output_underruns.load(Ordering::Relaxed),
            remote_source_changes: self.remote_source_changes.load(Ordering::Relaxed),
        }
    }

    /// Attach a recording to this RTP session. Audio data will be pushed to it.
    pub fn set_recording(&self, rec: Arc<CallRecording>) {
        *self.recording.write() = Some(rec);
        info!("[RTP] Recording attached");
    }

    /// Remove the recording from this RTP session.
    pub fn clear_recording(&self) {
        if let Some(rec) = self.recording.write().take() {
            rec.stop();
        }
        info!("[RTP] Recording detached");
    }

    pub fn stop(&self) {
        if self.control.stop() {
            info!("[RTP] Stopping session on port {}", self.local_port);
            #[cfg(windows)]
            if self.timer_active.swap(false, Ordering::AcqRel) {
                unsafe {
                    windows_sys::Win32::Media::timeEndPeriod(1);
                }
            }
        }
    }
}

impl Drop for RtpSession {
    fn drop(&mut self) {
        self.stop();
    }
}

fn cleanup_workers(
    running: &AtomicBool,
    capture_worker: Option<std::thread::JoinHandle<()>>,
    send_thread: Option<std::thread::JoinHandle<()>>,
    recv_thread: Option<std::thread::JoinHandle<()>>,
    output_watchdog: Option<std::thread::JoinHandle<()>>,
    output_runtime_holder: &parking_lot::Mutex<Option<OutputRuntime>>,
) {
    running.store(false, Ordering::Release);
    if let Some(worker) = send_thread {
        let _ = worker.join();
    }
    if let Some(worker) = recv_thread {
        let _ = worker.join();
    }
    if let Some(worker) = output_watchdog {
        let _ = worker.join();
    }
    let output_runtime = output_runtime_holder.lock().take();
    drop(output_runtime);
    if let Some(worker) = capture_worker {
        let _ = worker.join();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MediaPermissionTransition {
    tx_changed: bool,
    rx_changed: bool,
}

fn update_media_permission_atomics(
    tx_media_enabled: &AtomicBool,
    rx_media_enabled: &AtomicBool,
    tx_enabled: bool,
    rx_enabled: bool,
) -> MediaPermissionTransition {
    let previous_tx = tx_media_enabled.swap(tx_enabled, Ordering::AcqRel);
    let previous_rx = rx_media_enabled.swap(rx_enabled, Ordering::AcqRel);
    MediaPermissionTransition {
        tx_changed: previous_tx != tx_enabled,
        rx_changed: previous_rx != rx_enabled,
    }
}

#[derive(Clone)]
struct InputStreamShared {
    telemetry: Arc<super::diagnostics::AudioTelemetry>,
    running: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
    tx_media_enabled: Arc<AtomicBool>,
    reset_epoch: Arc<AtomicU64>,
    callback_epoch: Arc<AtomicU64>,
    callback_count: Arc<AtomicU64>,
    max_level: Arc<AtomicU32>,
    nonzero_count: Arc<AtomicU64>,
    overrun_count: Arc<AtomicU64>,
    error_flag: Arc<AtomicBool>,
}

struct InputCallbackShared<'a> {
    running: &'a AtomicBool,
    muted: &'a AtomicBool,
    held: &'a AtomicBool,
    tx_media_enabled: &'a AtomicBool,
    reset_epoch: &'a AtomicU64,
    callback_epoch: &'a AtomicU64,
    callback_count: &'a AtomicU64,
    max_level: &'a AtomicU32,
    nonzero_count: &'a AtomicU64,
    overrun_count: &'a AtomicU64,
}

struct CaptureWorkerShared {
    running: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
    tx_media_enabled: Arc<AtomicBool>,
    input_gain_bits: Arc<AtomicU32>,
    reset_epoch: Arc<AtomicU64>,
    callback_epoch: Arc<AtomicU64>,
    worker_epoch: Arc<AtomicU64>,
    error_flag: Arc<AtomicBool>,
    overrun_count: Arc<AtomicU64>,
    limiter_hits: Arc<AtomicU64>,
    processed_samples: Arc<AtomicU64>,
}

fn raw_input_ring_capacity(device_rate: u32) -> usize {
    samples_for_millis_ceil(device_rate, RAW_INPUT_RING_MILLIS).clamp(1, RAW_INPUT_RING_MAX_SAMPLES)
}

fn build_capture_stream<T, F>(
    device: &cpal::Device,
    config: &StreamConfig,
    device_channels: usize,
    mut producer: ringbuf::HeapProd<f32>,
    shared: InputStreamShared,
    active: Arc<AtomicBool>,
    sample_to_f32: F,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample,
    F: Copy + Fn(&T) -> f32 + Send + 'static,
{
    let error_flag = Arc::clone(&shared.error_flag);
    let telemetry_errors = Arc::clone(&shared.telemetry);
    let error_active = Arc::clone(&active);
    let error_running = Arc::clone(&shared.running);
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            if !active.load(Ordering::Acquire) {
                return;
            }
            process_input_callback(
                data,
                device_channels,
                &mut producer,
                InputCallbackShared {
                    running: shared.running.as_ref(),
                    muted: shared.muted.as_ref(),
                    held: shared.held.as_ref(),
                    tx_media_enabled: shared.tx_media_enabled.as_ref(),
                    reset_epoch: shared.reset_epoch.as_ref(),
                    callback_epoch: shared.callback_epoch.as_ref(),
                    callback_count: shared.callback_count.as_ref(),
                    max_level: shared.max_level.as_ref(),
                    nonzero_count: shared.nonzero_count.as_ref(),
                    overrun_count: shared.overrun_count.as_ref(),
                },
                sample_to_f32,
            );
        },
        move |_| {
            if !error_active.load(Ordering::Acquire) || !error_running.load(Ordering::Acquire) {
                return;
            }
            telemetry_errors
                .input_errors
                .fetch_add(1, Ordering::Relaxed);
            telemetry_errors
                .input_unavailable
                .store(true, Ordering::Relaxed);
            error_flag.store(true, Ordering::Release);
        },
        None,
    )
}

struct InputResampler {
    step: f64,
    distance_to_next: f64,
    previous: f32,
    has_previous: bool,
    voice_conditioner: VoiceInputConditioner,
    capture_filter: TelephoneBandLimit,
}

impl InputResampler {
    fn new(device_rate: u32) -> Self {
        Self {
            step: device_rate as f64 / 8000.0,
            distance_to_next: 0.0,
            previous: 0.0,
            has_previous: false,
            voice_conditioner: VoiceInputConditioner::new(device_rate),
            capture_filter: TelephoneBandLimit::for_capture(device_rate),
        }
    }

    fn reset(&mut self) {
        self.distance_to_next = 0.0;
        self.previous = 0.0;
        self.has_previous = false;
        self.voice_conditioner.reset();
        self.capture_filter.reset();
    }

    fn process_sample<F>(&mut self, sample: f32, mut emit: F)
    where
        F: FnMut(f32),
    {
        let conditioned = self.voice_conditioner.process(sample);
        let current = self.capture_filter.process(conditioned);

        if !self.has_previous {
            emit(current);
            self.previous = current;
            self.has_previous = true;
            self.distance_to_next = self.step;
            return;
        }

        while self.distance_to_next <= 1.0 {
            let fraction = self.distance_to_next as f32;
            emit(self.previous + (current - self.previous) * fraction);
            self.distance_to_next += self.step;
        }

        self.distance_to_next -= 1.0;
        self.previous = current;
    }
}

fn process_input_callback<T, F>(
    data: &[T],
    device_channels: usize,
    producer: &mut ringbuf::HeapProd<f32>,
    shared: InputCallbackShared<'_>,
    sample_to_f32: F,
) where
    F: Copy + Fn(&T) -> f32,
{
    shared.callback_count.fetch_add(1, Ordering::Relaxed);

    let callback_epoch = shared.reset_epoch.load(Ordering::Acquire);
    shared
        .callback_epoch
        .store(callback_epoch, Ordering::Release);

    if !shared.running.load(Ordering::Relaxed)
        || shared.muted.load(Ordering::Relaxed)
        || shared.held.load(Ordering::Relaxed)
        || !shared.tx_media_enabled.load(Ordering::Acquire)
        || device_channels == 0
    {
        return;
    }

    let frames = data.len() / device_channels;
    if frames == 0 {
        return;
    }

    let mut local_max = 0.0f32;
    let mut local_nonzero = 0u64;
    let mut dropped_samples = 0u64;

    for frame in 0..frames {
        if !shared.running.load(Ordering::Relaxed)
            || shared.muted.load(Ordering::Relaxed)
            || shared.held.load(Ordering::Relaxed)
            || !shared.tx_media_enabled.load(Ordering::Acquire)
            || shared.reset_epoch.load(Ordering::Acquire) != callback_epoch
        {
            break;
        }

        let mut mono = 0.0f32;
        for channel in 0..device_channels {
            let value = sample_to_f32(&data[frame * device_channels + channel]);
            mono += value;
            let abs_value = value.abs();
            if abs_value > local_max {
                local_max = abs_value;
            }
            if abs_value > 0.0001 {
                local_nonzero += 1;
            }
        }

        mono /= device_channels as f32;
        if producer.try_push(mono).is_err() {
            dropped_samples += 1;
        }
    }

    update_atomic_peak(shared.max_level, local_max);
    shared
        .nonzero_count
        .fetch_add(local_nonzero, Ordering::Relaxed);
    if dropped_samples > 0 {
        shared
            .overrun_count
            .fetch_add(dropped_samples, Ordering::Relaxed);
    }

    // A callback that observed a transition has stopped producing. Publishing
    // the new generation lets the worker perform the final out-of-callback
    // ring/filter reset without accepting any sample from the old generation.
    shared.callback_epoch.store(
        shared.reset_epoch.load(Ordering::Acquire),
        Ordering::Release,
    );
}

fn capture_worker_thread(
    runtime: InputRuntime,
    stream_shared: InputStreamShared,
    mut device_watch: DeviceWatch,
    mut mic_producer: ringbuf::HeapProd<i16>,
    shared: CaptureWorkerShared,
    call_id: u32,
) {
    let mut resampler = InputResampler::new(runtime.device_rate);
    let mut recovery = super::capture_recovery::CaptureRecovery::new(
        runtime,
        Instant::now(),
        stream_shared.callback_count.load(Ordering::Relaxed),
    );
    let mut observed_epoch = shared.reset_epoch.load(Ordering::Acquire);
    shared.worker_epoch.store(observed_epoch, Ordering::Release);
    info!("[RTP-CAPTURE] Worker started for call {call_id}");

    while shared.running.load(Ordering::Acquire) {
        let was_available = recovery.available;
        if device_watch.poll(Instant::now(), || {
            cpal::default_host()
                .default_input_device()
                .and_then(|device| device.name().ok())
        }) {
            recovery.replace(Instant::now(), || {
                stream_shared.callback_count.load(Ordering::Acquire)
            });
            shared.reset_epoch.fetch_add(1, Ordering::AcqRel);
            shared.error_flag.store(false, Ordering::Release);
        }
        recovery.poll(
            Instant::now(),
            &shared.running,
            shared.error_flag.swap(false, Ordering::AcqRel),
            stream_shared.callback_count.load(Ordering::Relaxed),
            || {
                shared.reset_epoch.fetch_add(1, Ordering::AcqRel);
                let name = device_watch.target.as_deref()?;
                match reopen_input_runtime(name, stream_shared.clone()) {
                    Ok(runtime) => {
                        resampler = InputResampler::new(runtime.device_rate);
                        Some(runtime)
                    }
                    Err(_) => None,
                }
            },
        );
        stream_shared
            .telemetry
            .input_unavailable
            .store(!recovery.available, Ordering::Release);
        if was_available && !recovery.available {
            shared.reset_epoch.fetch_add(1, Ordering::AcqRel);
            stream_shared.max_level.store(0, Ordering::Relaxed);
            device_watch.unavailable();
            info!("[RTP-CAPTURE] Microphone pending; waiting for selected device callbacks");
        } else if !was_available && recovery.available {
            info!("[RTP-CAPTURE] Microphone callbacks recovered");
        }
        if recovery.available && stream_shared.callback_count.load(Ordering::Acquire) > 0 {
            device_watch.confirm();
        }
        let Some(runtime) = recovery.runtime.as_mut() else {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        };
        let raw_consumer = &mut runtime.raw_consumer;
        let reset_epoch = shared.reset_epoch.load(Ordering::Acquire);
        if reset_epoch != observed_epoch {
            clear_raw_input_ring(raw_consumer);
            resampler.reset();

            if shared.callback_epoch.load(Ordering::Acquire) != reset_epoch {
                std::thread::sleep(CAPTURE_WORKER_IDLE_SLEEP);
                continue;
            }

            // Clear once more after the callback acknowledges the new epoch;
            // the producer can no longer append an old-generation sample.
            clear_raw_input_ring(raw_consumer);
            resampler.reset();
            observed_epoch = reset_epoch;
            shared.worker_epoch.store(observed_epoch, Ordering::Release);
        }

        if shared.muted.load(Ordering::Acquire)
            || shared.held.load(Ordering::Acquire)
            || !shared.tx_media_enabled.load(Ordering::Acquire)
        {
            clear_raw_input_ring(raw_consumer);
            std::thread::sleep(CAPTURE_WORKER_IDLE_SLEEP);
            continue;
        }

        let batch = process_capture_batch(
            &mut resampler,
            raw_consumer,
            &mut mic_producer,
            &shared,
            observed_epoch,
        );

        if batch.dropped_samples > 0 {
            shared
                .overrun_count
                .fetch_add(batch.dropped_samples, Ordering::Relaxed);
        }
        if batch.limiter_hits > 0 {
            shared
                .limiter_hits
                .fetch_add(batch.limiter_hits, Ordering::Relaxed);
        }
        if batch.processed_samples > 0 {
            shared
                .processed_samples
                .fetch_add(batch.processed_samples, Ordering::Relaxed);
        }

        if batch.consumed_samples == 0 {
            std::thread::sleep(CAPTURE_WORKER_IDLE_SLEEP);
        }
    }

    info!("[RTP-CAPTURE] Worker stopped for call {call_id}");
}

fn clear_raw_input_ring(consumer: &mut ringbuf::HeapCons<f32>) {
    while consumer.try_pop().is_some() {}
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct CaptureBatchStats {
    consumed_samples: usize,
    dropped_samples: u64,
    limiter_hits: u64,
    processed_samples: u64,
}

fn process_capture_batch(
    resampler: &mut InputResampler,
    raw_consumer: &mut ringbuf::HeapCons<f32>,
    mic_producer: &mut ringbuf::HeapProd<i16>,
    shared: &CaptureWorkerShared,
    observed_epoch: u64,
) -> CaptureBatchStats {
    let dynamic_gain = f32::from_bits(shared.input_gain_bits.load(Ordering::Relaxed)) / 32767.0;
    let mut stats = CaptureBatchStats::default();

    while stats.consumed_samples < CAPTURE_WORKER_BATCH_SAMPLES {
        if !shared.running.load(Ordering::Relaxed)
            || shared.muted.load(Ordering::Relaxed)
            || shared.held.load(Ordering::Relaxed)
            || !shared.tx_media_enabled.load(Ordering::Acquire)
            || shared.reset_epoch.load(Ordering::Acquire) != observed_epoch
        {
            break;
        }

        let Some(sample) = raw_consumer.try_pop() else {
            break;
        };
        stats.consumed_samples += 1;
        resampler.process_sample(sample, |resampled| {
            if shared.reset_epoch.load(Ordering::Acquire) != observed_epoch
                || shared.muted.load(Ordering::Relaxed)
                || shared.held.load(Ordering::Relaxed)
                || !shared.tx_media_enabled.load(Ordering::Acquire)
            {
                return;
            }

            let (pcm, limiter_active) = soft_limit_to_i16_with_activity(resampled * dynamic_gain);
            stats.processed_samples += 1;
            if limiter_active {
                stats.limiter_hits += 1;
            }
            if mic_producer.try_push(pcm).is_err() {
                stats.dropped_samples += 1;
            }
        });
    }

    stats
}

fn update_atomic_peak(peak: &AtomicU32, value: f32) {
    // Positive finite IEEE-754 values have the same bit and numeric ordering.
    // One atomic RMW avoids a callback retry loop when a UI reader resets it.
    if value.is_finite() && value > 0.0 {
        peak.fetch_max(value.to_bits(), Ordering::Relaxed);
    }
}

fn load_finite_f32(value: &AtomicU32) -> Option<f32> {
    let value = f32::from_bits(value.load(Ordering::Relaxed));
    value.is_finite().then_some(value)
}

#[cfg_attr(test, derive(Default))]
struct SendThreadDiagnostics {
    startup: Arc<RtpStartup>,
    input_callback_count: Arc<AtomicU64>,
    input_max_level: Arc<AtomicU32>,
    input_nonzero_count: Arc<AtomicU64>,
    input_latency_drops: Arc<AtomicU64>,
    input_starvation_frames: Arc<AtomicU64>,
    input_starvation_samples: Arc<AtomicU64>,
    input_drift_expanded_frames: Arc<AtomicU64>,
    input_drift_compressed_frames: Arc<AtomicU64>,
    input_queue_depth_samples: Arc<AtomicU64>,
    capture_reset_epoch: Arc<AtomicU64>,
    capture_worker_epoch: Arc<AtomicU64>,
    uplink_rms_dbfs_bits: Arc<AtomicU32>,
    uplink_peak_dbfs_bits: Arc<AtomicU32>,
    send_late_frames: Arc<AtomicU64>,
    tx_packets: Arc<AtomicU64>,
    tx_would_block: Arc<AtomicU64>,
    tx_errors: Arc<AtomicU64>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct MicFrameAssembly {
    real_audio: bool,
    prebuffering: bool,
    starvation_samples: usize,
    latency_drops: usize,
    expanded: bool,
    compressed: bool,
    queue_depth_samples: usize,
}

struct MicFrameAssembler {
    primed: bool,
    last_output: f32,
    recovering_from_starvation: bool,
    consecutive_starvation_frames: u8,
    drift_pressure: i8,
    source: [i16; G711_FRAME_SAMPLES + 1],
}

impl Default for MicFrameAssembler {
    fn default() -> Self {
        Self {
            primed: false,
            last_output: 0.0,
            recovering_from_starvation: false,
            consecutive_starvation_frames: 0,
            drift_pressure: 0,
            source: [0; G711_FRAME_SAMPLES + 1],
        }
    }
}

impl MicFrameAssembler {
    fn reset(&mut self) {
        self.primed = false;
        self.last_output = 0.0;
        self.recovering_from_starvation = false;
        self.consecutive_starvation_frames = 0;
        self.drift_pressure = 0;
    }

    fn clear_and_reset(&mut self, consumer: &mut ringbuf::HeapCons<i16>) {
        let available = consumer.occupied_len();
        consumer.skip(available);
        self.reset();
    }

    fn assemble(
        &mut self,
        consumer: &mut ringbuf::HeapCons<i16>,
        output: &mut [i16; G711_FRAME_SAMPLES],
    ) -> MicFrameAssembly {
        let max_buffered = G711_FRAME_SAMPLES * MIC_MAX_BUFFERED_FRAMES;
        let target_buffered = G711_FRAME_SAMPLES * MIC_TARGET_BUFFERED_FRAMES;
        let mut result = MicFrameAssembly::default();

        let available = consumer.occupied_len();
        if available > max_buffered {
            result.latency_drops = consumer.skip(available.saturating_sub(target_buffered));
            self.drift_pressure = 0;
        }

        let available = consumer.occupied_len();
        if !self.primed {
            if available < target_buffered {
                for sample in output.iter_mut() {
                    self.last_output *= MIC_STARVATION_DECAY;
                    *sample = self.last_output.round() as i16;
                }
                result.prebuffering = true;
                if self.recovering_from_starvation {
                    result.starvation_samples = G711_FRAME_SAMPLES;
                }
                result.queue_depth_samples = available;
                return result;
            }
            self.primed = true;
        }

        let low_watermark = target_buffered.saturating_sub(MIC_QUEUE_DEADBAND_SAMPLES);
        let high_watermark = target_buffered.saturating_add(MIC_QUEUE_DEADBAND_SAMPLES);
        if available > high_watermark {
            self.drift_pressure = self.drift_pressure.saturating_add(1);
        } else if available < low_watermark && available > MIC_STARVATION_SOURCE_THRESHOLD {
            self.drift_pressure = self.drift_pressure.saturating_sub(1);
        } else {
            self.drift_pressure -= self.drift_pressure.signum();
        }

        let requested = if self.drift_pressure >= MIC_DRIFT_PRESSURE_THRESHOLD
            && available > G711_FRAME_SAMPLES
        {
            self.drift_pressure = 0;
            G711_FRAME_SAMPLES + 1
        } else if self.drift_pressure <= -MIC_DRIFT_PRESSURE_THRESHOLD
            && available > MIC_STARVATION_SOURCE_THRESHOLD
        {
            self.drift_pressure = 0;
            G711_FRAME_SAMPLES - 1
        } else {
            G711_FRAME_SAMPLES.min(available)
        };
        let consumed = consumer.pop_slice(&mut self.source[..requested]);

        if consumed > MIC_STARVATION_SOURCE_THRESHOLD {
            resample_mic_frame(&self.source[..consumed], output);
            result.expanded = consumed == G711_FRAME_SAMPLES - 1;
            result.compressed = consumed == G711_FRAME_SAMPLES + 1;
            result.real_audio = true;
            self.consecutive_starvation_frames = 0;

            if self.recovering_from_starvation {
                crossfade_recovered_input(self.last_output, output);
                self.recovering_from_starvation = false;
            }
        } else {
            output[..consumed].copy_from_slice(&self.source[..consumed]);
            if consumed > 0 {
                if self.recovering_from_starvation {
                    crossfade_recovered_input_prefix(self.last_output, &mut output[..consumed]);
                }
                self.last_output = output[consumed - 1] as f32;
                result.real_audio = true;
            }

            for sample in &mut output[consumed..] {
                self.last_output *= MIC_STARVATION_DECAY;
                *sample = self.last_output.round() as i16;
            }
            result.starvation_samples = G711_FRAME_SAMPLES - consumed;
            self.recovering_from_starvation = true;
            self.consecutive_starvation_frames =
                self.consecutive_starvation_frames.saturating_add(1);
            if consumed == 0 || self.consecutive_starvation_frames >= 2 {
                self.primed = false;
                self.drift_pressure = 0;
            }
        }

        self.last_output = output[G711_FRAME_SAMPLES - 1] as f32;
        result.queue_depth_samples = consumer.occupied_len();
        result
    }
}

fn resample_mic_frame(input: &[i16], output: &mut [i16; G711_FRAME_SAMPLES]) {
    debug_assert!(!input.is_empty());
    if input.len() == output.len() {
        output.copy_from_slice(input);
        return;
    }
    if input.len() == 1 {
        output.fill(input[0]);
        return;
    }

    let scale = (input.len() - 1) as f32 / (output.len() - 1) as f32;
    for (index, sample) in output.iter_mut().enumerate() {
        let position = index as f32 * scale;
        let source_index = position.floor() as usize;
        let fraction = position - source_index as f32;
        let first = input[source_index] as f32;
        let second = input
            .get(source_index + 1)
            .copied()
            .unwrap_or(input[source_index]) as f32;
        *sample = (first + (second - first) * fraction).round() as i16;
    }
}

fn crossfade_recovered_input(previous: f32, output: &mut [i16; G711_FRAME_SAMPLES]) {
    crossfade_recovered_input_prefix(previous, &mut output[..8]);
}

fn crossfade_recovered_input_prefix(previous: f32, output: &mut [i16]) {
    let fade_samples = output.len().min(8);
    for (index, sample) in output.iter_mut().take(fade_samples).enumerate() {
        let mix = (index + 1) as f32 / fade_samples as f32;
        *sample = (previous * (1.0 - mix) + *sample as f32 * mix).round() as i16;
    }
}

fn advance_rtp_clock_after_tick(
    sequence: &mut u16,
    timestamp: &mut u32,
    samples_per_frame: u32,
    sequence_consumed: bool,
) {
    if sequence_consumed {
        *sequence = sequence.wrapping_add(1);
    }
    *timestamp = timestamp.wrapping_add(samples_per_frame);
}

fn media_transmission_allowed(tx_enabled: bool, held: bool) -> bool {
    tx_enabled && !held
}

fn should_send_rtp_tick(
    tx_allowed_at_assembly: bool,
    tx_enabled_now: bool,
    held_now: bool,
    assembly_epoch: u64,
    current_epoch: u64,
) -> bool {
    tx_allowed_at_assembly
        && media_transmission_allowed(tx_enabled_now, held_now)
        && current_epoch == assembly_epoch
}

// ─── RTP send thread ─────────────────────────────────────

fn rtp_send_thread(
    mut mic_consumer: ringbuf::HeapCons<i16>,
    socket: Arc<UdpSocket>,
    remote_addr: Arc<RwLock<Option<SocketAddr>>>,
    running: Arc<AtomicBool>,
    codec: Arc<RwLock<CodecType>>,
    recording: Arc<RwLock<Option<Arc<CallRecording>>>>,
    held: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    tx_media_enabled: Arc<AtomicBool>,
    security: Arc<MediaSecurity>,
    diagnostics: SendThreadDiagnostics,
) {
    let frame_duration = RTP_FRAME_DURATION;

    // Start SRTP in the lower half so loss of initial packets cannot put
    // the receiver across a rollover before its first authenticated frame.
    let mut sequence: u16 = rand::random();
    if security.required() {
        sequence >>= 1;
    }
    let mut timestamp: u32 = rand::random();
    let ssrc: u32 = rand::random();

    let mut frame_buf = [0i16; G711_FRAME_SAMPLES];
    let mut rtp_packet = [0u8; 12 + G711_FRAME_SAMPLES + TAG_LEN];
    let mut mic_assembler = MicFrameAssembler::default();
    let mut uplink_levels = UplinkLevelWindow::new();
    let mut observed_capture_epoch = diagnostics.capture_reset_epoch.load(Ordering::Acquire);

    info!("[RTP-SEND] Thread started");

    let mut next_send = Instant::now();
    let mut sent_packets: u32 = 0;
    let mut silence_frames: u32 = 0;
    let mut send_ticks: u32 = 0;
    let mut last_log_time = Instant::now();

    while running.load(Ordering::Relaxed) {
        // Wait until next frame time
        let now = Instant::now();
        if now < next_send {
            let sleep_time = next_send - now;
            if sleep_time > Duration::from_micros(500) {
                std::thread::sleep(sleep_time - Duration::from_micros(200));
                // Busy-wait the remaining ~200μs for precision
                while Instant::now() < next_send {
                    std::hint::spin_loop();
                }
            }
        } else if now.duration_since(next_send) > frame_duration {
            diagnostics.send_late_frames.fetch_add(1, Ordering::Relaxed);
            next_send = now;
        }
        next_send += frame_duration;

        let current_codec = *codec.read();
        let samples_per_frame = current_codec.samples_per_frame();
        debug_assert_eq!(samples_per_frame, G711_FRAME_SAMPLES);

        // Check muted and held states
        let is_held = held.load(Ordering::Relaxed);
        let is_muted = muted.load(Ordering::Relaxed);
        let tx_allowed_at_assembly = security.ready()
            && media_transmission_allowed(tx_media_enabled.load(Ordering::Acquire), is_held);
        let assembly_epoch = diagnostics.capture_reset_epoch.load(Ordering::Acquire);
        let worker_epoch = diagnostics.capture_worker_epoch.load(Ordering::Acquire);
        let capture_reset_pending =
            assembly_epoch != observed_capture_epoch || worker_epoch != assembly_epoch;

        if capture_reset_pending {
            mic_assembler.clear_and_reset(&mut mic_consumer);
            diagnostics
                .input_queue_depth_samples
                .store(0, Ordering::Relaxed);
            if worker_epoch == assembly_epoch {
                observed_capture_epoch = assembly_epoch;
            }
        }

        let assembly = if !tx_allowed_at_assembly || is_muted || capture_reset_pending {
            mic_assembler.clear_and_reset(&mut mic_consumer);
            frame_buf.fill(0);
            MicFrameAssembly::default()
        } else {
            mic_assembler.assemble(&mut mic_consumer, &mut frame_buf)
        };

        diagnostics
            .input_queue_depth_samples
            .store(assembly.queue_depth_samples as u64, Ordering::Relaxed);
        if assembly.latency_drops > 0 {
            diagnostics
                .input_latency_drops
                .fetch_add(assembly.latency_drops as u64, Ordering::Relaxed);
        }
        if assembly.expanded {
            diagnostics
                .input_drift_expanded_frames
                .fetch_add(1, Ordering::Relaxed);
        }
        if assembly.compressed {
            diagnostics
                .input_drift_compressed_frames
                .fetch_add(1, Ordering::Relaxed);
        }
        if send_ticks >= MIC_STARVATION_WARMUP_TICKS && assembly.starvation_samples > 0 {
            diagnostics
                .input_starvation_frames
                .fetch_add(1, Ordering::Relaxed);
            diagnostics
                .input_starvation_samples
                .fetch_add(assembly.starvation_samples as u64, Ordering::Relaxed);
        }

        let mut got_real_audio = assembly.real_audio;

        // Narrow the mute/hold race: if UI state changed while this frame was
        // assembled, discard both the frame and any queued pre-mute capture
        // before recording or encoding it.
        if (!is_held && held.load(Ordering::Relaxed))
            || (!is_muted && muted.load(Ordering::Relaxed))
            || (tx_allowed_at_assembly && !tx_media_enabled.load(Ordering::Acquire))
            || diagnostics.capture_reset_epoch.load(Ordering::Acquire) != assembly_epoch
        {
            mic_assembler.clear_and_reset(&mut mic_consumer);
            diagnostics
                .input_queue_depth_samples
                .store(0, Ordering::Relaxed);
            frame_buf.fill(0);
            got_real_audio = false;
        }

        // Track silence vs real audio for diagnostics
        let is_silence = frame_buf.iter().all(|&s| s == 0);

        // Push local audio to recording if active
        if let Some(rec) = recording.read().as_ref() {
            rec.push_local(&frame_buf);
        }

        let (rms_dbfs, peak_dbfs) = uplink_levels.push_frame(&frame_buf);
        diagnostics
            .uplink_rms_dbfs_bits
            .store(rms_dbfs.to_bits(), Ordering::Relaxed);
        diagnostics
            .uplink_peak_dbfs_bits
            .store(peak_dbfs.to_bits(), Ordering::Relaxed);

        // Build RTP packet
        // Version=2, Padding=0, Extension=0, CSRC count=0
        rtp_packet[0] = 0x80;
        // Marker=0, Payload type
        rtp_packet[1] = current_codec.payload_type();
        // Sequence number
        rtp_packet[2] = (sequence >> 8) as u8;
        rtp_packet[3] = sequence as u8;
        // Timestamp
        rtp_packet[4] = (timestamp >> 24) as u8;
        rtp_packet[5] = (timestamp >> 16) as u8;
        rtp_packet[6] = (timestamp >> 8) as u8;
        rtp_packet[7] = timestamp as u8;
        // SSRC
        rtp_packet[8] = (ssrc >> 24) as u8;
        rtp_packet[9] = (ssrc >> 16) as u8;
        rtp_packet[10] = (ssrc >> 8) as u8;
        rtp_packet[11] = ssrc as u8;
        let encoded_len = codec::encode_into(
            current_codec,
            &frame_buf,
            &mut rtp_packet[12..12 + G711_FRAME_SAMPLES],
        );
        let packet_len = 12 + encoded_len;
        let can_send = || {
            should_send_rtp_tick(
                tx_allowed_at_assembly,
                tx_media_enabled.load(Ordering::Acquire),
                held.load(Ordering::Acquire),
                assembly_epoch,
                diagnostics.capture_reset_epoch.load(Ordering::Acquire),
            )
        };
        let mut sequence_consumed = false;

        // Send - socket already has write timeout set, no need to change modes
        if can_send() {
            if let Some(addr) = *remote_addr.read() {
                let Some(packet_len) = security.protect(&mut rtp_packet, packet_len) else {
                    diagnostics.tx_errors.fetch_add(1, Ordering::Relaxed);
                    break;
                };
                // A protected packet consumes its SRTP index even on a
                // short write, timeout or other UDP send failure.
                sequence_consumed = security.required();
                // Shutdown can race the sender's sleep or frame assembly.
                if !running.load(Ordering::Acquire) {
                    break;
                }
                // Hold, mute or a new media direction can also race packet
                // protection. Drop stale audio without reusing its index.
                if !can_send() {
                    advance_rtp_clock_after_tick(
                        &mut sequence,
                        &mut timestamp,
                        samples_per_frame as u32,
                        sequence_consumed,
                    );
                    continue;
                }
                match socket.send_to(&rtp_packet[..packet_len], addr) {
                    Ok(written) if written == packet_len => {
                        sequence_consumed = true;
                        diagnostics.startup.record_tx();
                        // Publish the packet only after its startup observation.
                        diagnostics.tx_packets.fetch_add(1, Ordering::Release);
                        sent_packets += 1;
                        if sent_packets == 1 {
                            info!("[RTP-SEND] First audio packet sent");
                        }
                        if is_silence {
                            silence_frames += 1;
                        }
                        // Log every 200 packets (4 seconds)
                        if sent_packets % 200 == 0 {
                            let silence_pct = if sent_packets > 0 {
                                (silence_frames as f32 / sent_packets as f32 * 100.0) as u32
                            } else {
                                0
                            };
                            // Input callback diagnostics
                            let cb_count = diagnostics.input_callback_count.load(Ordering::Relaxed);
                            let max_bits = diagnostics.input_max_level.load(Ordering::Relaxed);
                            let max_level = f32::from_bits(max_bits);
                            let nonzero = diagnostics.input_nonzero_count.load(Ordering::Relaxed);

                            info!(
                            "[RTP-SEND] Sent {} packets. Silence={}% held={} muted={} has_mic_data={}",
                            sent_packets, silence_pct, is_held, is_muted, got_real_audio
                        );
                            info!(
                            "[RTP-SEND] Input callback stats: callbacks={} max_level={:.6} nonzero_samples={}",
                            cb_count, max_level, nonzero
                        );
                            if max_level < 0.001 && cb_count > 0 {
                                debug!("[RTP-SEND] Low microphone signal observed: max_level={:.6}; capture callbacks are progressing", max_level);
                            }
                        }
                    }
                    Ok(written) => {
                        diagnostics.tx_errors.fetch_add(1, Ordering::Relaxed);
                        warn!("[RTP-SEND] Short UDP write: wrote {written} of {packet_len} bytes");
                    }
                    Err(ref e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                                | std::io::ErrorKind::Interrupted
                        ) =>
                    {
                        diagnostics.tx_would_block.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(e) => {
                        diagnostics.tx_errors.fetch_add(1, Ordering::Relaxed);
                        warn!("[RTP-SEND] Media send error: {e}");
                    }
                }
            } else {
                // Log periodically if no remote address
                if last_log_time.elapsed() > Duration::from_secs(5) {
                    warn!("[RTP-SEND] No remote address set, packets not being sent");
                    last_log_time = Instant::now();
                }
            }
        }

        advance_rtp_clock_after_tick(
            &mut sequence,
            &mut timestamp,
            samples_per_frame as u32,
            sequence_consumed,
        );
        if tx_allowed_at_assembly {
            send_ticks = send_ticks.saturating_add(1);
        }
    }

    info!("[RTP-SEND] Thread stopped. Total sent: {sent_packets}, silence: {silence_frames}");
}

// ─── RTP receive thread (dedicated OS thread) ─────────────

fn rtp_recv_thread(
    jitter_buffer: Arc<parking_lot::Mutex<JitterBuffer>>,
    socket: Arc<UdpSocket>,
    running: Arc<AtomicBool>,
    codec: Arc<RwLock<CodecType>>,
    recv_packets: Arc<AtomicU32>,
    wrong_payloads: Arc<AtomicU64>,
    invalid_payload_sizes: Arc<AtomicU64>,
    remote_addr: Arc<RwLock<Option<SocketAddr>>>,
    remote_source_changes: Arc<AtomicU32>,
    held: Arc<AtomicBool>,
    rx_media_enabled: Arc<AtomicBool>,
    security: Arc<MediaSecurity>,
    on_remote_media_started: Option<Arc<dyn Fn() + Send + Sync>>,
    startup: Arc<RtpStartup>,
) {
    let mut buf = [0u8; 2048];
    let mut pcm = [0i16; G711_FRAME_SAMPLES];
    let mut remote_media_started = false;
    let mut source_probation = RemoteSourceProbation::default();
    let receive_clock_origin = Instant::now();
    info!("[RTP-RECV] Thread started with jitter buffer");

    while running.load(Ordering::Relaxed) {
        // Blocking recv with timeout (set in start())
        match socket.recv_from(&mut buf) {
            Ok((len, src)) => {
                if !running.load(Ordering::Acquire) {
                    break;
                }
                // Traffic arriving before acceptance or while RX is disabled
                // cannot affect payload diagnostics or source probation.
                let rx_disabled =
                    held.load(Ordering::Acquire) || !rx_media_enabled.load(Ordering::Acquire);
                if rx_disabled {
                    source_probation.clear();
                    // Keep tracking authenticated packet indices across long
                    // holds, without admitting that audio on resume.
                    if !security.required() {
                        continue;
                    }
                }
                // RFC3550 interarrival jitter compares packet timestamps with
                // a monotonic receive clock expressed in the same 8 kHz RTP
                // units. Capture arrival immediately after the datagram is
                // returned, before parsing and decoding add local work.
                let arrival_clock_ticks =
                    duration_to_rtp_audio_clock_ticks(receive_clock_origin.elapsed());
                // Never learn an IP from RTP. Even a private address may only
                // be replaced by signaling, not by a sequence of datagrams.
                let current_remote = *remote_addr.read();
                if !is_allowed_rtp_source(current_remote, src) {
                    continue;
                }
                let Some(len) = security.unprotect(&mut buf[..len]) else {
                    continue;
                };
                if rx_disabled {
                    continue;
                }
                let Some(packet) = parse_rtp_packet(&buf[..len]) else {
                    continue;
                };

                let negotiated_codec = *codec.read();
                match classify_rtp_audio_payload(
                    packet.payload_type,
                    packet.payload.len(),
                    negotiated_codec,
                ) {
                    RtpAudioPayloadDisposition::Accept => {}
                    RtpAudioPayloadDisposition::IgnoreAuxiliary => continue,
                    RtpAudioPayloadDisposition::WrongCodec => {
                        wrong_payloads.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    RtpAudioPayloadDisposition::InvalidSize => {
                        invalid_payload_sizes.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                }

                let source_is_current = current_remote == Some(src);
                if source_is_current {
                    source_probation.clear();
                } else if !source_probation.observe(
                    src,
                    packet.sequence,
                    packet.timestamp,
                    packet.ssrc,
                    arrival_clock_ticks,
                ) {
                    continue;
                }

                let rcv_count = recv_packets.fetch_add(1, Ordering::Relaxed) + 1;
                if rcv_count % 200 == 0 {
                    info!("[RTP-RECV] Received {rcv_count} audio packets");
                }

                let decoded = codec::decode_into(negotiated_codec, packet.payload, &mut pcm);
                debug_assert_eq!(decoded, G711_FRAME_SAMPLES);

                // Push to jitter only after a changed network source passes
                // bounded RTP sequence/timestamp probation. Latch outbound RTP
                // only when the jitter layer also accepts that stream packet.
                let packet_accepted = {
                    let mut jb = jitter_buffer.lock();
                    // A re-INVITE can change the endpoint during decoding.
                    // Keep it stable until the jitter admission completes.
                    let endpoint = remote_addr.read();
                    if *endpoint != current_remote
                        || !running.load(Ordering::Acquire)
                        || held.load(Ordering::Acquire)
                        || !rx_media_enabled.load(Ordering::Acquire)
                    {
                        source_probation.clear();
                        continue;
                    }
                    let accepted_before = jb.stats().packets_accepted;
                    jb.push_slice_at(
                        packet.sequence,
                        packet.timestamp,
                        packet.ssrc,
                        arrival_clock_ticks,
                        &pcm,
                    );
                    let accepted = jb.stats().packets_accepted.saturating_sub(accepted_before);
                    if accepted > 0 {
                        startup.record_rx(accepted);
                    }
                    accepted > 0
                };

                if packet_accepted {
                    if !remote_media_started {
                        info!("[RTP-RECV] First audio packet accepted");
                    }
                    notify_remote_media_started_once(
                        &mut remote_media_started,
                        &on_remote_media_started,
                    );
                }

                if !source_is_current && packet_accepted {
                    maybe_update_remote_rtp_source(
                        &remote_addr,
                        &remote_source_changes,
                        current_remote,
                        src,
                    );
                    source_probation.clear();
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                // Timeout - normal, just loop back
                continue;
            }
            Err(e) => {
                if running.load(Ordering::Relaxed) {
                    warn!("[RTP-RECV] Recv error: {e}");
                }
            }
        }
    }

    info!("[RTP-RECV] Thread stopped");
}

// ─── Helper functions ─────────────────────────────────────

fn duration_to_rtp_audio_clock_ticks(elapsed: Duration) -> u64 {
    let whole_seconds = elapsed.as_secs().saturating_mul(RTP_AUDIO_CLOCK_RATE_HZ);
    let fractional =
        u64::from(elapsed.subsec_nanos()).saturating_mul(RTP_AUDIO_CLOCK_RATE_HZ) / 1_000_000_000;
    whole_seconds.saturating_add(fractional)
}

struct ParsedRtpPacket<'a> {
    payload_type: u8,
    sequence: u16,
    timestamp: u32,
    ssrc: u32,
    payload: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RtpAudioPayloadDisposition {
    Accept,
    IgnoreAuxiliary,
    WrongCodec,
    InvalidSize,
}

fn notify_remote_media_started_once(
    already_notified: &mut bool,
    callback: &Option<Arc<dyn Fn() + Send + Sync>>,
) {
    if *already_notified {
        return;
    }
    *already_notified = true;
    if let Some(callback) = callback {
        callback();
    }
}

fn classify_rtp_audio_payload(
    payload_type: u8,
    payload_size: usize,
    negotiated_codec: CodecType,
) -> RtpAudioPayloadDisposition {
    let Some(packet_codec) = CodecType::from_payload_type(payload_type) else {
        // Telephone events, comfort noise, and other auxiliary payloads are
        // not decoded into the negotiated G.711 audio stream.
        return RtpAudioPayloadDisposition::IgnoreAuxiliary;
    };
    if packet_codec != negotiated_codec {
        return RtpAudioPayloadDisposition::WrongCodec;
    }
    if payload_size != G711_FRAME_SAMPLES {
        return RtpAudioPayloadDisposition::InvalidSize;
    }
    RtpAudioPayloadDisposition::Accept
}

fn parse_rtp_packet(packet: &[u8]) -> Option<ParsedRtpPacket<'_>> {
    if packet.len() < 12 {
        return None;
    }

    let version = (packet[0] >> 6) & 0x03;
    if version != 2 {
        return None;
    }

    let has_padding = (packet[0] & 0x20) != 0;
    let has_extension = (packet[0] & 0x10) != 0;
    let csrc_count = (packet[0] & 0x0F) as usize;
    let second_byte = packet[1];

    if (200..=205).contains(&second_byte) {
        return None;
    }

    let payload_type = second_byte & 0x7F;

    let mut header_len = 12usize.checked_add(csrc_count.checked_mul(4)?)?;
    if packet.len() < header_len {
        return None;
    }

    if has_extension {
        if packet.len() < header_len + 4 {
            return None;
        }
        let ext_words = u16::from_be_bytes([packet[header_len + 2], packet[header_len + 3]]);
        header_len = header_len
            .checked_add(4)?
            .checked_add((ext_words as usize).checked_mul(4)?)?;
        if packet.len() < header_len {
            return None;
        }
    }

    let mut payload_end = packet.len();
    if has_padding {
        let padding_len = *packet.last()? as usize;
        if padding_len == 0 || padding_len > payload_end.saturating_sub(header_len) {
            return None;
        }
        payload_end -= padding_len;
    }

    if payload_end <= header_len {
        return None;
    }

    Some(ParsedRtpPacket {
        payload_type,
        sequence: u16::from_be_bytes([packet[2], packet[3]]),
        timestamp: u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]),
        ssrc: u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]]),
        payload: &packet[header_len..payload_end],
    })
}

#[derive(Debug, Clone, Copy)]
struct RemoteSourceCandidate {
    source: SocketAddr,
    sequence: u16,
    timestamp: u32,
    ssrc: u32,
    arrival_clock_ticks: u64,
    consecutive_packets: u8,
}

#[derive(Debug, Default)]
struct RemoteSourceProbation {
    candidate: Option<RemoteSourceCandidate>,
}

impl RemoteSourceProbation {
    fn clear(&mut self) {
        self.candidate = None;
    }

    fn observe(
        &mut self,
        source: SocketAddr,
        sequence: u16,
        timestamp: u32,
        ssrc: u32,
        arrival_clock_ticks: u64,
    ) -> bool {
        let continues_candidate = self.candidate.is_some_and(|candidate| {
            candidate.source == source
                && candidate.ssrc == ssrc
                && sequence == candidate.sequence.wrapping_add(1)
                && timestamp == candidate.timestamp.wrapping_add(G711_FRAME_SAMPLES as u32)
                && arrival_clock_ticks >= candidate.arrival_clock_ticks
                && arrival_clock_ticks - candidate.arrival_clock_ticks
                    <= REMOTE_SOURCE_PROBATION_MAX_TICKS
        });

        let consecutive_packets = if continues_candidate {
            self.candidate.map_or(1, |candidate| {
                candidate.consecutive_packets.saturating_add(1)
            })
        } else {
            1
        };
        self.candidate = Some(RemoteSourceCandidate {
            source,
            sequence,
            timestamp,
            ssrc,
            arrival_clock_ticks,
            consecutive_packets,
        });
        consecutive_packets >= 2
    }
}

fn maybe_update_remote_rtp_source(
    remote_addr: &RwLock<Option<SocketAddr>>,
    remote_source_changes: &AtomicU32,
    expected: Option<SocketAddr>,
    src: SocketAddr,
) {
    let mut current = remote_addr.write();
    if *current != expected || *current == Some(src) || !is_allowed_rtp_source(*current, src) {
        return;
    }

    *current = Some(src);
    remote_source_changes.fetch_add(1, Ordering::Relaxed);
    debug!("[RTP] Remote RTP source refreshed from incoming media");
}

fn is_allowed_rtp_source(current: Option<SocketAddr>, src: SocketAddr) -> bool {
    current.is_some_and(|addr| addr.port() != 0 && src.port() != 0 && addr.ip() == src.ip())
}

fn normalize_volume_setting(value: f32) -> f32 {
    if !value.is_finite() {
        return 1.0;
    }

    // Older/imported configs may contain 0..100 percentages. Runtime audio
    // expects a normalized scalar, so fold those values back into 0.0..2.0.
    let normalized = if value > MAX_AUDIO_VOLUME_SCALE {
        value / 100.0
    } else {
        value
    };

    normalized.clamp(0.0, MAX_AUDIO_VOLUME_SCALE)
}

fn output_scale_from_setting(volume_output: f32) -> f32 {
    normalize_volume_setting(volume_output)
}

fn input_gain_multiplier(volume_input: f32, mic_amplification: bool) -> f32 {
    let boost = if mic_amplification {
        MIC_AMPLIFICATION_MULTIPLIER
    } else {
        1.0
    };

    (normalize_volume_setting(volume_input) * boost).clamp(0.0, MAX_INPUT_GAIN_MULTIPLIER)
}

fn input_gain_from_settings(volume_input: f32, mic_amplification: bool) -> f32 {
    input_gain_multiplier(volume_input, mic_amplification) * 32767.0
}

fn bind_udp(
    attempt: &device_open::Attempt,
    _local_ip: &str,
    port_min: u16,
    port_max: u16,
) -> Result<UdpSocket, String> {
    // When both ports are 0, use an OS-assigned ephemeral port.
    if port_min == 0 && port_max == 0 {
        match UdpSocket::bind("0.0.0.0:0") {
            Ok(socket) => {
                debug!("[RTP] Bound UDP socket to an OS-assigned port");
                return Ok(socket);
            }
            Err(e) => return Err(format!("Could not bind UDP ephemeral port: {e}")),
        }
    }

    // When port_min is 0 but port_max is not (or vice versa), use the non-zero as single port
    let effective_min = if port_min == 0 { port_max } else { port_min };
    let effective_max = if port_max == 0 { port_min } else { port_max };

    // Always bind to 0.0.0.0 for proper NAT traversal
    for port in effective_min..=effective_max {
        attempt.check()?;
        let addr = format!("0.0.0.0:{port}");
        match UdpSocket::bind(&addr) {
            Ok(socket) => {
                debug!("[RTP] Bound UDP socket in the configured port range");
                return Ok(socket);
            }
            Err(e) => {
                debug!("[RTP] Port {} busy: {}", port, e);
                continue;
            }
        }
    }
    Err(format!(
        "Could not bind UDP port in range {effective_min}-{effective_max}"
    ))
}

fn find_device(
    host: &cpal::Host,
    device_id: Option<&str>,
    is_input: bool,
) -> Result<cpal::Device, String> {
    if let Some(name) = device_id.filter(|name| !name.is_empty()) {
        // Strip "input:" or "output:" prefix if present
        let clean_name = name
            .strip_prefix("input:")
            .or_else(|| name.strip_prefix("output:"))
            .unwrap_or(name);

        return find_named_device(host, clean_name, is_input);
    }

    if is_input {
        host.default_input_device()
            .ok_or_else(|| "No default input device".to_string())
    } else {
        host.default_output_device()
            .ok_or_else(|| "No default output device".to_string())
    }
}

/// Resolve an already-normalized endpoint name exactly. A driver may itself
/// use a name beginning with "input:"; do not strip a second prefix on reopen.
fn find_named_device(
    host: &cpal::Host,
    name: &str,
    is_input: bool,
) -> Result<cpal::Device, String> {
    let devices = if is_input {
        host.input_devices()
    } else {
        host.output_devices()
    };
    if let Ok(mut devices) = devices {
        if let Some(device) = devices.find(|device| device.name().is_ok_and(|found| found == name))
        {
            return Ok(device);
        }
    }
    Err("Selected audio device is unavailable; reconnect it or select another device".into())
}

#[allow(dead_code)]
fn build_stream_config(sample_rate: u32, channels: u16) -> StreamConfig {
    StreamConfig {
        channels,
        sample_rate: SampleRate(sample_rate),
        buffer_size: BufferSize::Default,
    }
}

/// Get a working StreamConfig from the device, preferring its default config.
/// Falls back to 48kHz stereo if default config query fails.
fn get_device_config(
    device: &cpal::Device,
    is_input: bool,
) -> Result<(StreamConfig, SampleFormat), String> {
    let default_config = if is_input {
        device.default_input_config()
    } else {
        device.default_output_config()
    };

    match default_config {
        Ok(supported) => {
            let config = StreamConfig {
                channels: supported.channels(),
                sample_rate: supported.sample_rate(),
                buffer_size: BufferSize::Default,
            };
            Ok((config, supported.sample_format()))
        }
        Err(_) => {
            warn!("[RTP] Default audio configuration unavailable; trying 48kHz stereo");
            // Fallback: try common configs
            Ok((
                StreamConfig {
                    channels: 2,
                    sample_rate: SampleRate(48000),
                    buffer_size: BufferSize::Default,
                },
                SampleFormat::F32,
            ))
        }
    }
}

#[derive(Clone)]
struct OutputStreamShared {
    telemetry: Arc<super::diagnostics::AudioTelemetry>,
    jitter_buffer: Arc<parking_lot::Mutex<JitterBuffer>>,
    recording: Arc<RwLock<Option<Arc<CallRecording>>>>,
    running: Arc<AtomicBool>,
    error_flag: Arc<AtomicBool>,
    output_scale_bits: Arc<AtomicU32>,
    output_muted: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
    rx_media_enabled: Arc<AtomicBool>,
    output_max_level: Arc<AtomicU32>,
    output_underruns: Arc<AtomicU64>,
    reset_epoch: Arc<AtomicU64>,
    playout_enabled: Arc<AtomicBool>,
    call_id: u32,
}

#[derive(Clone)]
struct OutputCallbackShared {
    retired: Arc<AtomicBool>,
    telemetry: Arc<super::diagnostics::AudioTelemetry>,
    running: Arc<AtomicBool>,
    error_flag: Arc<AtomicBool>,
    output_scale_bits: Arc<AtomicU32>,
    output_muted: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
    rx_media_enabled: Arc<AtomicBool>,
    output_max_level: Arc<AtomicU32>,
    output_underruns: Arc<AtomicU64>,
    reset_epoch: Arc<AtomicU64>,
    worker_reset_epoch: Arc<AtomicU64>,
}

/// Exact device-frame clock for a 20 ms G.711 playout cadence. The remainder
/// keeps non-integer rates deterministic without long-term sample drift.
#[derive(Debug)]
struct PlayoutSampleClock {
    sample_rate: u32,
    remainder: u32,
}

impl PlayoutSampleClock {
    fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            remainder: 0,
        }
    }

    fn next_frame_samples(&mut self) -> usize {
        let numerator = u64::from(self.remainder)
            + u64::from(self.sample_rate) * RTP_FRAME_DURATION.as_millis() as u64;
        self.remainder = (numerator % 1_000) as u32;
        (numerator / 1_000) as usize
    }

    fn reset(&mut self) {
        self.remainder = 0;
    }
}

/// Frame-local linear resampler. Keeping the previous source sample makes the
/// interpolation continuous across 20 ms frame boundaries while allowing one
/// extra or one fewer device sample for gentle clock correction.
#[derive(Debug, Default)]
struct PlayoutFrameResampler {
    previous_sample: f32,
    has_previous_sample: bool,
}

impl PlayoutFrameResampler {
    fn reset(&mut self) {
        self.previous_sample = 0.0;
        self.has_previous_sample = false;
    }

    fn process_frame(&mut self, input: &[i16], output: &mut [f32]) {
        if output.is_empty() {
            return;
        }
        let Some(&last_input) = input.last() else {
            output.fill(0.0);
            self.reset();
            return;
        };

        let previous = if self.has_previous_sample {
            self.previous_sample
        } else {
            input[0] as f32
        };
        let input_span = input.len() as f32;
        let output_len = output.len() as f32;

        for (index, sample) in output.iter_mut().enumerate() {
            // Source index zero is the final sample of the previous frame;
            // indices 1..=input.len() are the current frame.
            let position = (index + 1) as f32 * input_span / output_len;
            let left_index = position.floor() as usize;
            let right_index = (left_index + 1).min(input.len());
            let fraction = position - left_index as f32;
            let left = playout_source_sample(previous, input, left_index);
            let right = playout_source_sample(previous, input, right_index);
            *sample = (left + (right - left) * fraction) / 32768.0;
        }

        self.previous_sample = last_input as f32;
        self.has_previous_sample = true;
    }
}

fn playout_source_sample(previous: f32, input: &[i16], source_index: usize) -> f32 {
    if source_index == 0 {
        previous
    } else {
        input[source_index.saturating_sub(1).min(input.len() - 1)] as f32
    }
}

fn samples_for_millis_ceil(sample_rate: u32, millis: u32) -> usize {
    let numerator = u64::from(sample_rate) * u64::from(millis);
    numerator.div_ceil(1_000) as usize
}

fn playout_drift_adjustment(
    projected_occupancy: usize,
    target_occupancy: usize,
    deadband: usize,
) -> i8 {
    if projected_occupancy.saturating_add(deadband) < target_occupancy {
        1
    } else if projected_occupancy > target_occupancy.saturating_add(deadband) {
        -1
    } else {
        0
    }
}

fn adjusted_playout_sample_count(nominal: usize, adjustment: i8) -> usize {
    match adjustment {
        adjustment if adjustment > 0 => nominal.saturating_add(1),
        adjustment if adjustment < 0 => nominal.saturating_sub(1).max(1),
        _ => nominal.max(1),
    }
}

/// Build one complete recoverable output runtime. Resampling and filtering live
/// on its worker; the cpal callback only consumes ready-to-play mono samples.
fn build_output_runtime(
    device: &cpal::Device,
    shared: OutputStreamShared,
    initial_open: Option<&device_open::Attempt>,
) -> Result<OutputRuntime, String> {
    let running = Arc::clone(&shared.running);
    let check_active = || {
        if let Some(attempt) = initial_open {
            return attempt.check();
        }
        if !running.load(Ordering::Acquire) {
            return Err("Audio setup cancelled".into());
        }
        Ok(())
    };
    check_active()?;
    let (stream_config, sample_format) = get_device_config(device, false)?;
    check_active()?;
    let device_rate = stream_config.sample_rate.0;
    let device_channels = stream_config.channels as usize;
    if device_rate == 0 || device_channels == 0 {
        return Err("Output device reported an invalid stream configuration".to_string());
    }
    info!(
        "[RTP] Output device: rate={device_rate} channels={device_channels} format={sample_format:?}"
    );

    let ring_capacity = samples_for_millis_ceil(device_rate, PLAYOUT_RING_MILLIS)
        .max(samples_for_millis_ceil(device_rate, PLAYOUT_CUSHION_MILLIS) * 2);
    let cushion_samples = samples_for_millis_ceil(device_rate, PLAYOUT_CUSHION_MILLIS);
    let playout_ring = HeapRb::<f32>::new(ring_capacity);
    let (producer, consumer) = playout_ring.split();

    let worker_reset_epoch = Arc::new(AtomicU64::new(shared.reset_epoch.load(Ordering::Acquire)));
    let worker_stop = Arc::new(AtomicBool::new(false));
    let callback_shared = OutputCallbackShared {
        retired: Arc::clone(&worker_stop),
        telemetry: Arc::clone(&shared.telemetry),
        running: Arc::clone(&shared.running),
        error_flag: Arc::clone(&shared.error_flag),
        output_scale_bits: Arc::clone(&shared.output_scale_bits),
        output_muted: Arc::clone(&shared.output_muted),
        held: Arc::clone(&shared.held),
        rx_media_enabled: Arc::clone(&shared.rx_media_enabled),
        output_max_level: Arc::clone(&shared.output_max_level),
        output_underruns: Arc::clone(&shared.output_underruns),
        reset_epoch: Arc::clone(&shared.reset_epoch),
        worker_reset_epoch: Arc::clone(&worker_reset_epoch),
    };

    let stream = match sample_format {
        SampleFormat::F32 => build_typed_output_stream::<f32>(
            device,
            &stream_config,
            consumer,
            ring_capacity,
            cushion_samples,
            callback_shared,
        ),
        SampleFormat::I16 => build_typed_output_stream::<i16>(
            device,
            &stream_config,
            consumer,
            ring_capacity,
            cushion_samples,
            callback_shared,
        ),
        SampleFormat::U16 => build_typed_output_stream::<u16>(
            device,
            &stream_config,
            consumer,
            ring_capacity,
            cushion_samples,
            callback_shared,
        ),
        other => return Err(format!("Unsupported output sample format: {other:?}")),
    }?;

    check_active()?;
    let worker_stop_thread = Arc::clone(&worker_stop);
    let worker = std::thread::Builder::new()
        .name(format!("rtp-playout-{}", shared.call_id))
        .spawn(move || {
            playout_worker(
                producer,
                device_rate,
                worker_stop_thread,
                worker_reset_epoch,
                shared,
            );
        })
        .map_err(|e| format!("spawn playout worker: {e}"))?;

    if let Err(error) =
        check_active().and_then(|()| stream.play().map_err(|e| format!("play output: {e}")))
    {
        worker_stop.store(true, Ordering::Release);
        let _ = worker.join();
        return Err(error);
    }

    Ok(OutputRuntime {
        _stream: SendStream(stream),
        worker_stop,
        worker: Some(worker),
    })
}

fn build_typed_output_stream<T>(
    device: &cpal::Device,
    stream_config: &StreamConfig,
    mut consumer: ringbuf::HeapCons<f32>,
    ring_capacity: usize,
    cushion_samples: usize,
    shared: OutputCallbackShared,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = stream_config.channels as usize;
    let telemetry_errors = Arc::clone(&shared.telemetry);
    let error_flag = Arc::clone(&shared.error_flag);
    let error_retired = Arc::clone(&shared.retired);
    let error_running = Arc::clone(&shared.running);
    let mut primed = false;
    let mut observed_reset_epoch = shared.reset_epoch.load(Ordering::Acquire);
    let mut underrun_smoother = UnderrunSmoother::new();

    device
        .build_output_stream(
            stream_config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                if shared.retired.load(Ordering::Acquire) || !shared.running.load(Ordering::Acquire)
                {
                    fill_output_silence(data);
                    return;
                }
                shared.telemetry.observe_output();
                let reset_epoch = shared.reset_epoch.load(Ordering::Acquire);
                let worker_reset_epoch = shared.worker_reset_epoch.load(Ordering::Acquire);
                let held = shared.held.load(Ordering::Acquire);
                let must_reset = reset_epoch != observed_reset_epoch
                    || worker_reset_epoch != reset_epoch
                    || held
                    || !shared.rx_media_enabled.load(Ordering::Acquire)
                    || !shared.running.load(Ordering::Relaxed);

                if must_reset {
                    drain_playout_ring(&mut consumer, ring_capacity);
                    observed_reset_epoch = reset_epoch;
                    primed = false;
                    underrun_smoother.reset();
                    fill_output_silence(data);
                    return;
                }

                let callback_frames = data.len().div_ceil(channels);
                let required_cushion = cushion_samples.max(callback_frames);
                if !primed {
                    if consumer.occupied_len() < required_cushion {
                        fill_output_silence(data);
                        return;
                    }
                    primed = true;
                }

                let scale = if shared.output_muted.load(Ordering::Relaxed) {
                    0.0
                } else {
                    f32::from_bits(shared.output_scale_bits.load(Ordering::Relaxed))
                };
                let mut callback_underrun = false;

                for frame in data.chunks_mut(channels) {
                    let output = if callback_underrun {
                        underrun_smoother.decay()
                    } else if let Some(sample) = consumer.try_pop() {
                        let output = (sample * scale).clamp(-1.0, 1.0);
                        underrun_smoother.remember(output);
                        output
                    } else {
                        callback_underrun = true;
                        primed = false;
                        underrun_smoother.decay()
                    };

                    update_atomic_peak(shared.output_max_level.as_ref(), output.abs());
                    let converted = T::from_sample(output);
                    frame.fill(converted);
                }

                if callback_underrun {
                    shared.output_underruns.fetch_add(1, Ordering::Relaxed);
                }
            },
            move |_err| {
                if error_retired.load(Ordering::Acquire) || !error_running.load(Ordering::Acquire) {
                    return;
                }
                telemetry_errors
                    .output_errors
                    .fetch_add(1, Ordering::Relaxed);
                telemetry_errors
                    .output_unavailable
                    .store(true, Ordering::Relaxed);
                error_flag.store(true, Ordering::Release);
            },
            None,
        )
        .map_err(|e| format!("build output stream: {e}"))
}

fn fill_output_silence<T>(data: &mut [T])
where
    T: SizedSample + FromSample<f32>,
{
    data.fill(T::from_sample(0.0));
}

fn drain_playout_ring(consumer: &mut ringbuf::HeapCons<f32>, ring_capacity: usize) {
    for _ in 0..ring_capacity {
        if consumer.try_pop().is_none() {
            break;
        }
    }
}

fn build_recovery_playout_runtime(
    jitter_buffer: Arc<parking_lot::Mutex<JitterBuffer>>,
    recording: Arc<RwLock<Option<Arc<CallRecording>>>>,
    running: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
    rx_media_enabled: Arc<AtomicBool>,
    call_id: u32,
) -> Result<RecoveryPlayoutRuntime, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let worker = std::thread::Builder::new()
        .name(format!("rtp-recovery-playout-{call_id}"))
        .spawn(move || {
            recovery_playout_worker(
                jitter_buffer,
                recording,
                running,
                held,
                rx_media_enabled,
                worker_stop,
                call_id,
            );
        })
        .map_err(|e| format!("spawn recovery playout worker: {e}"))?;

    Ok(RecoveryPlayoutRuntime {
        stop,
        worker: Some(worker),
    })
}

fn recovery_playout_worker(
    jitter_buffer: Arc<parking_lot::Mutex<JitterBuffer>>,
    recording: Arc<RwLock<Option<Arc<CallRecording>>>>,
    running: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
    rx_media_enabled: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    call_id: u32,
) {
    let mut scratch = Vec::<i16>::with_capacity(G711_FRAME_SAMPLES);
    let mut next_tick = Instant::now();
    info!("[RTP-RECOVERY] Fallback playout started for call {call_id}");

    while running.load(Ordering::Acquire) && !stop.load(Ordering::Acquire) {
        wait_for_media_tick(&mut next_tick);
        if !running.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
            break;
        }

        if pop_recovery_recording_frame(
            &jitter_buffer,
            held.as_ref(),
            rx_media_enabled.as_ref(),
            &mut scratch,
        ) {
            if let Some(active_recording) = recording.read().as_ref() {
                active_recording.push_remote(&scratch);
            }
        }
    }

    info!("[RTP-RECOVERY] Fallback playout stopped for call {call_id}");
}

fn wait_for_media_tick(next_tick: &mut Instant) {
    let now = Instant::now();
    if now < *next_tick {
        std::thread::sleep(*next_tick - now);
    } else if now.duration_since(*next_tick) > RTP_FRAME_DURATION {
        *next_tick = now;
    }
    *next_tick += RTP_FRAME_DURATION;
}

fn pop_recovery_recording_frame(
    jitter_buffer: &parking_lot::Mutex<JitterBuffer>,
    held: &AtomicBool,
    rx_media_enabled: &AtomicBool,
    scratch: &mut Vec<i16>,
) -> bool {
    if held.load(Ordering::Acquire) || !rx_media_enabled.load(Ordering::Acquire) {
        scratch.clear();
        return false;
    }

    jitter_buffer.lock().pop_into(scratch);
    if held.load(Ordering::Acquire) || !rx_media_enabled.load(Ordering::Acquire) {
        scratch.clear();
        return false;
    }
    true
}

fn playout_worker(
    mut producer: ringbuf::HeapProd<f32>,
    device_rate: u32,
    worker_stop: Arc<AtomicBool>,
    worker_reset_epoch: Arc<AtomicU64>,
    shared: OutputStreamShared,
) {
    let max_frame_samples = samples_for_millis_ceil(device_rate, 20).saturating_add(1);
    let target_occupancy = samples_for_millis_ceil(device_rate, PLAYOUT_CUSHION_MILLIS);
    let deadband = samples_for_millis_ceil(device_rate, PLAYOUT_DRIFT_DEADBAND_MILLIS);
    let mut jitter_scratch = Vec::<i16>::with_capacity(G711_FRAME_SAMPLES);
    let mut output_scratch = vec![0.0f32; max_frame_samples];
    let mut sample_clock = PlayoutSampleClock::new(device_rate);
    let mut resampler = PlayoutFrameResampler::default();
    let mut playback_filter = TelephoneBandLimit::for_playback(device_rate);
    let mut observed_reset_epoch = shared.reset_epoch.load(Ordering::Acquire);
    let mut next_tick = Instant::now();

    while shared.running.load(Ordering::Relaxed) && !worker_stop.load(Ordering::Acquire) {
        if !shared.playout_enabled.load(Ordering::Acquire) {
            next_tick = Instant::now();
            std::thread::sleep(DISABLED_PLAYOUT_WORKER_SLEEP);
            continue;
        }

        let now = Instant::now();
        if now < next_tick {
            std::thread::sleep(next_tick - now);
        } else if now.duration_since(next_tick) > RTP_FRAME_DURATION {
            next_tick = now;
        }
        next_tick += RTP_FRAME_DURATION;

        let reset_epoch = shared.reset_epoch.load(Ordering::Acquire);
        if reset_epoch != observed_reset_epoch {
            observed_reset_epoch = reset_epoch;
            sample_clock.reset();
            resampler.reset();
            playback_filter.reset();
            jitter_scratch.clear();
            worker_reset_epoch.store(reset_epoch, Ordering::Release);
        }

        if shared.held.load(Ordering::Acquire)
            || !shared.rx_media_enabled.load(Ordering::Acquire)
            || shared.error_flag.load(Ordering::Acquire)
            || worker_stop.load(Ordering::Acquire)
        {
            sample_clock.reset();
            resampler.reset();
            playback_filter.reset();
            jitter_scratch.clear();
            worker_reset_epoch.store(reset_epoch, Ordering::Release);
            continue;
        }

        let nominal_samples = sample_clock.next_frame_samples();
        let projected_occupancy = producer.occupied_len().saturating_add(nominal_samples);
        let adjustment = playout_drift_adjustment(projected_occupancy, target_occupancy, deadband);
        let output_samples = adjusted_playout_sample_count(nominal_samples, adjustment);

        if producer.vacant_len() < output_samples {
            continue;
        }

        shared.jitter_buffer.lock().pop_into(&mut jitter_scratch);
        let reset_after_pop = shared.reset_epoch.load(Ordering::Acquire);
        if reset_after_pop != observed_reset_epoch
            || shared.held.load(Ordering::Acquire)
            || !shared.rx_media_enabled.load(Ordering::Acquire)
        {
            observed_reset_epoch = reset_after_pop;
            sample_clock.reset();
            resampler.reset();
            playback_filter.reset();
            jitter_scratch.clear();
            worker_reset_epoch.store(reset_after_pop, Ordering::Release);
            continue;
        }

        if let Some(recording) = shared.recording.read().as_ref() {
            recording.push_remote(&jitter_scratch);
        }

        resampler.process_frame(&jitter_scratch, &mut output_scratch[..output_samples]);
        for sample in &mut output_scratch[..output_samples] {
            *sample = playback_filter.process(*sample);
        }
        for &sample in &output_scratch[..output_samples] {
            let _ = producer.try_push(sample);
        }
    }
}

/// Parse SDP media line to extract remote RTP address and codec.
/// Returns (remote_addr, codec_type) if successful.
#[allow(dead_code)]
pub fn parse_sdp_media(sdp: &str, remote_ip: &str) -> Option<(SocketAddr, CodecType)> {
    let mut media_port: Option<u16> = None;
    let mut codec_type: Option<CodecType> = None;

    for line in sdp.lines() {
        let line = line.trim();

        // m=audio <port> RTP/AVP <payload_types...>
        if line.starts_with("m=audio ") {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 4 {
                if let Ok(port) = parts[1].parse::<u16>() {
                    media_port = Some(port);
                }
                // First payload type
                if let Ok(pt) = parts[3].parse::<u8>() {
                    codec_type = CodecType::from_payload_type(pt);
                }
            }
        }

        // a=rtpmap:<pt> <codec>/<rate>
        if line.starts_with("a=rtpmap:") {
            let rest = &line[9..];
            if rest.contains("PCMU") {
                codec_type = Some(CodecType::PCMU);
            } else if rest.contains("PCMA") {
                codec_type = Some(CodecType::PCMA);
            }
        }
    }

    if let (Some(port), Some(codec)) = (media_port, codec_type) {
        let addr: SocketAddr = format!("{remote_ip}:{port}").parse().ok()?;
        Some((addr, codec))
    } else {
        None
    }
}

struct InputRuntime {
    active: Arc<AtomicBool>,
    _stream: SendStream,
    raw_consumer: ringbuf::HeapCons<f32>,
    device_rate: u32,
}

impl Drop for InputRuntime {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

fn reopen_input_runtime(name: &str, shared: InputStreamShared) -> Result<InputRuntime, String> {
    let running = Arc::clone(&shared.running);
    let device = find_named_device(&cpal::default_host(), name, true)?;
    if !running.load(Ordering::Acquire) {
        return Err("Audio setup cancelled".into());
    }
    let (config, format) = get_device_config(&device, true)?;
    if !running.load(Ordering::Acquire) {
        return Err("Audio setup cancelled".into());
    }
    let device_rate = config.sample_rate.0;
    let channels = config.channels as usize;
    if device_rate == 0 || channels == 0 {
        return Err("Invalid microphone configuration".into());
    }
    let (producer, raw_consumer) = HeapRb::<f32>::new(raw_input_ring_capacity(device_rate)).split();
    let active = Arc::new(AtomicBool::new(true));
    let stream = match format {
        SampleFormat::F32 => build_capture_stream(
            &device,
            &config,
            channels,
            producer,
            shared,
            Arc::clone(&active),
            |v: &f32| *v,
        ),
        SampleFormat::I16 => build_capture_stream(
            &device,
            &config,
            channels,
            producer,
            shared,
            Arc::clone(&active),
            |v: &i16| *v as f32 / 32768.0,
        ),
        SampleFormat::U16 => build_capture_stream(
            &device,
            &config,
            channels,
            producer,
            shared,
            Arc::clone(&active),
            |v: &u16| (*v as f32 - 32768.0) / 32768.0,
        ),
        _ => return Err("Unsupported microphone sample format".into()),
    }
    .map_err(|_| "Could not rebuild microphone stream")?;
    if !running.load(Ordering::Acquire) {
        return Err("Audio setup cancelled".into());
    }
    stream
        .play()
        .map_err(|_| "Could not start microphone stream")?;
    Ok(InputRuntime {
        active,
        _stream: SendStream(stream),
        raw_consumer,
        device_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct InputCallbackTestResult {
        samples: Vec<f32>,
        callback_count: u64,
        max_level: f32,
        nonzero_count: u64,
        overruns: u64,
        callback_epoch: u64,
    }

    fn run_input_callback<T, F>(
        data: &[T],
        channels: usize,
        ring_capacity: usize,
        sample_to_f32: F,
    ) -> InputCallbackTestResult
    where
        F: Copy + Fn(&T) -> f32,
    {
        run_input_callback_with_gates(
            data,
            channels,
            ring_capacity,
            sample_to_f32,
            &AtomicBool::new(false),
            &AtomicBool::new(true),
        )
    }

    fn run_input_callback_with_gates<T, F>(
        data: &[T],
        channels: usize,
        ring_capacity: usize,
        sample_to_f32: F,
        muted: &AtomicBool,
        tx_media_enabled: &AtomicBool,
    ) -> InputCallbackTestResult
    where
        F: Copy + Fn(&T) -> f32,
    {
        let ring = HeapRb::<f32>::new(ring_capacity);
        let (mut producer, mut consumer) = ring.split();
        let running = AtomicBool::new(true);
        let held = AtomicBool::new(false);
        let reset_epoch = AtomicU64::new(0);
        let callback_epoch = AtomicU64::new(u64::MAX);
        let callback_count = AtomicU64::new(0);
        let max_level = AtomicU32::new(0.0f32.to_bits());
        let nonzero_count = AtomicU64::new(0);
        let overruns = AtomicU64::new(0);

        process_input_callback(
            data,
            channels,
            &mut producer,
            InputCallbackShared {
                running: &running,
                muted,
                held: &held,
                tx_media_enabled,
                reset_epoch: &reset_epoch,
                callback_epoch: &callback_epoch,
                callback_count: &callback_count,
                max_level: &max_level,
                nonzero_count: &nonzero_count,
                overrun_count: &overruns,
            },
            sample_to_f32,
        );

        let mut samples = Vec::new();
        while let Some(sample) = consumer.try_pop() {
            samples.push(sample);
        }
        InputCallbackTestResult {
            samples,
            callback_count: callback_count.load(Ordering::Relaxed),
            max_level: f32::from_bits(max_level.load(Ordering::Relaxed)),
            nonzero_count: nonzero_count.load(Ordering::Relaxed),
            overruns: overruns.load(Ordering::Relaxed),
            callback_epoch: callback_epoch.load(Ordering::Acquire),
        }
    }

    fn test_capture_worker_shared() -> CaptureWorkerShared {
        CaptureWorkerShared {
            running: Arc::new(AtomicBool::new(true)),
            muted: Arc::new(AtomicBool::new(false)),
            held: Arc::new(AtomicBool::new(false)),
            tx_media_enabled: Arc::new(AtomicBool::new(true)),
            input_gain_bits: Arc::new(AtomicU32::new(32767.0f32.to_bits())),
            reset_epoch: Arc::new(AtomicU64::new(0)),
            callback_epoch: Arc::new(AtomicU64::new(0)),
            worker_epoch: Arc::new(AtomicU64::new(0)),
            error_flag: Arc::new(AtomicBool::new(false)),
            overrun_count: Arc::new(AtomicU64::new(0)),
            limiter_hits: Arc::new(AtomicU64::new(0)),
            processed_samples: Arc::new(AtomicU64::new(0)),
        }
    }

    #[test]
    fn playout_sample_clock_matches_device_rate_exactly() {
        for sample_rate in [8_000, 11_025, 44_100, 48_000] {
            let mut clock = PlayoutSampleClock::new(sample_rate);
            let samples: usize = (0..50).map(|_| clock.next_frame_samples()).sum();
            assert_eq!(samples, sample_rate as usize, "sample_rate={sample_rate}");
        }
    }

    #[test]
    fn playout_frame_resampler_honors_count_and_frame_continuity() {
        let first_frame: [i16; G711_FRAME_SAMPLES] = std::array::from_fn(|index| index as i16);
        let second_frame: [i16; G711_FRAME_SAMPLES] =
            std::array::from_fn(|index| (G711_FRAME_SAMPLES + index) as i16);
        let mut resampler = PlayoutFrameResampler::default();

        let mut native = [f32::NAN; G711_FRAME_SAMPLES];
        resampler.process_frame(&first_frame, &mut native);
        for (actual, expected) in native.iter().zip(first_frame) {
            assert!((*actual - expected as f32 / 32768.0).abs() < f32::EPSILON);
        }

        let mut corrected = [f32::NAN; 321];
        resampler.process_frame(&second_frame, &mut corrected);
        assert!(corrected.iter().all(|sample| sample.is_finite()));
        assert!((corrected[0] - native[G711_FRAME_SAMPLES - 1]).abs() < 1.0 / 32768.0);
        assert!(
            (corrected[corrected.len() - 1]
                - second_frame[G711_FRAME_SAMPLES - 1] as f32 / 32768.0)
                .abs()
                < f32::EPSILON
        );
    }

    #[test]
    fn playout_drift_adjustment_is_bounded_by_one_sample() {
        assert_eq!(playout_drift_adjustment(1_000, 2_000, 100), 1);
        assert_eq!(playout_drift_adjustment(1_950, 2_000, 100), 0);
        assert_eq!(playout_drift_adjustment(2_101, 2_000, 100), -1);

        assert_eq!(adjusted_playout_sample_count(960, 1), 961);
        assert_eq!(adjusted_playout_sample_count(960, 0), 960);
        assert_eq!(adjusted_playout_sample_count(960, -1), 959);
    }

    #[test]
    fn recovery_playout_pops_one_preallocated_post_jitter_frame() {
        let jitter = parking_lot::Mutex::new(JitterBuffer::new(JitterConfig {
            min_depth: 1,
            max_depth: 4,
            frame_size: G711_FRAME_SAMPLES,
        }));
        let frame = [1_234i16; G711_FRAME_SAMPLES];
        jitter.lock().push_slice(1, 0, 7, &frame);
        let held = AtomicBool::new(false);
        let rx_media_enabled = AtomicBool::new(true);
        let mut scratch = Vec::with_capacity(G711_FRAME_SAMPLES);
        let initial_capacity = scratch.capacity();

        assert!(pop_recovery_recording_frame(
            &jitter,
            &held,
            &rx_media_enabled,
            &mut scratch
        ));
        assert_eq!(scratch.as_slice(), &frame);
        assert_eq!(scratch.capacity(), initial_capacity);
    }

    #[test]
    fn recovery_playout_respects_hold_without_consuming_jitter() {
        let jitter = parking_lot::Mutex::new(JitterBuffer::new(JitterConfig {
            min_depth: 1,
            max_depth: 4,
            frame_size: G711_FRAME_SAMPLES,
        }));
        jitter
            .lock()
            .push_slice(1, 0, 7, &[321; G711_FRAME_SAMPLES]);
        let held = AtomicBool::new(true);
        let rx_media_enabled = AtomicBool::new(true);
        let mut scratch = Vec::with_capacity(G711_FRAME_SAMPLES);

        assert!(!pop_recovery_recording_frame(
            &jitter,
            &held,
            &rx_media_enabled,
            &mut scratch
        ));
        assert!(scratch.is_empty());
        assert_eq!(jitter.lock().depth(), 1);
    }

    #[test]
    fn recovery_playout_respects_rx_permission_without_consuming_jitter() {
        let jitter = parking_lot::Mutex::new(JitterBuffer::new(JitterConfig {
            min_depth: 1,
            max_depth: 4,
            frame_size: G711_FRAME_SAMPLES,
        }));
        jitter
            .lock()
            .push_slice(1, 0, 7, &[654; G711_FRAME_SAMPLES]);
        let held = AtomicBool::new(false);
        let rx_media_enabled = AtomicBool::new(false);
        let mut scratch = vec![9; G711_FRAME_SAMPLES];

        assert!(!pop_recovery_recording_frame(
            &jitter,
            &held,
            &rx_media_enabled,
            &mut scratch
        ));
        assert!(scratch.is_empty());
        assert_eq!(jitter.lock().depth(), 1);
    }

    #[test]
    fn startup_closes_both_directions_until_sdp_and_respects_answer_audio() {
        let capture = |state: &InitialAudioState| {
            run_input_callback_with_gates(
                &[0.5f32; 8],
                1,
                8,
                |sample| *sample,
                &state.muted,
                &state.tx_media_enabled,
            )
        };
        let outgoing = InitialAudioState::new(None);
        assert!(!outgoing.rx_media_enabled.load(Ordering::Acquire));
        assert!(!outgoing.tx_media_enabled.load(Ordering::Acquire));
        assert!(capture(&outgoing).samples.is_empty());
        // A validated provisional answer can enable receive-only early media.
        update_media_permission_atomics(
            &outgoing.tx_media_enabled,
            &outgoing.rx_media_enabled,
            false,
            true,
        );
        assert!(outgoing.rx_media_enabled.load(Ordering::Acquire));
        assert!(!outgoing.tx_media_enabled.load(Ordering::Acquire));
        assert!(capture(&outgoing).samples.is_empty());
        update_media_permission_atomics(
            &outgoing.tx_media_enabled,
            &outgoing.rx_media_enabled,
            true,
            true,
        );
        assert!(!capture(&outgoing).samples.is_empty());

        for (tx, rx) in [(true, true), (false, true), (true, false), (false, false)] {
            for microphone_muted in [false, true] {
                let preferences = Some(AnswerAudioPreferences {
                    microphone_muted,
                    speaker_muted: !microphone_muted,
                });
                let state = InitialAudioState::new(preferences);
                assert!(!state.tx_media_enabled.load(Ordering::Acquire));
                assert!(!state.rx_media_enabled.load(Ordering::Acquire));
                assert_eq!(
                    state.output_muted.load(Ordering::Acquire),
                    !microphone_muted
                );
                let before = capture(&state);
                assert_eq!(before.callback_count, 1);
                assert!(before.samples.is_empty());
                assert_eq!(before.nonzero_count, 0);
                update_media_permission_atomics(
                    &state.tx_media_enabled,
                    &state.rx_media_enabled,
                    tx,
                    rx,
                );
                assert_eq!(state.rx_media_enabled.load(Ordering::Acquire), rx);
                assert_eq!(capture(&state).samples.is_empty(), !tx || microphone_muted);
            }
        }
    }

    #[test]
    fn startup_udp_sender_waits_for_answer_and_counts_only_sent_packets() {
        assert_udp_sender(false);
    }

    #[test]
    fn secure_udp_sender_waits_for_keys_then_sends_only_srtp() {
        assert_udp_sender(true);
    }

    fn assert_udp_sender(secure: bool) {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        peer.set_nonblocking(true).unwrap();
        let remote = peer.local_addr().unwrap();
        let state = InitialAudioState::new(Some(AnswerAudioPreferences {
            microphone_muted: true,
            speaker_muted: false,
        }));
        let (mut producer, consumer) = HeapRb::<i16>::new(800).split();
        producer.push_slice(&[12_000; 640]);
        let diagnostics = SendThreadDiagnostics::default();
        let startup = Arc::clone(&diagnostics.startup);
        let depth = Arc::clone(&diagnostics.input_queue_depth_samples);
        let sent = Arc::clone(&diagnostics.tx_packets);
        let running = Arc::new(AtomicBool::new(true));
        let worker_running = Arc::clone(&running);
        let tx = Arc::clone(&state.tx_media_enabled);
        let security = Arc::new(MediaSecurity::new(secure));
        let worker_security = Arc::clone(&security);
        // Even a premature TX permission cannot authorize clear RTP.
        if secure {
            tx.store(true, Ordering::Release);
        }
        let worker = std::thread::spawn(move || {
            rtp_send_thread(
                consumer,
                socket,
                Arc::new(RwLock::new(Some(remote))),
                worker_running,
                Arc::new(RwLock::new(CodecType::PCMA)),
                Arc::new(RwLock::new(None)),
                Arc::new(AtomicBool::new(false)),
                state.muted,
                tx,
                worker_security,
                diagnostics,
            )
        });

        // Depth is published during assembly. The second tick proves the first
        // passed the UDP send decision with media still closed.
        let deadline = Instant::now() + Duration::from_secs(2);
        for _ in 0..2 {
            depth.store(u64::MAX, Ordering::Release);
            while depth.load(Ordering::Acquire) == u64::MAX && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let before = (depth.load(Ordering::Acquire), sent.load(Ordering::Acquire));
        let mut packet = [0u8; 512];
        let before_udp = peer.peek_from(&mut packet);
        let before_report = startup.snapshot(Instant::now());
        startup.mark_connected(Instant::now(), true, true);
        if secure {
            security.install(&[1; 30], &[2; 30]).unwrap();
        }
        update_media_permission_atomics(
            &state.tx_media_enabled,
            &state.rx_media_enabled,
            true,
            true,
        );
        let received = peer
            .set_nonblocking(false)
            .and_then(|()| peer.recv_from(&mut packet));
        running.store(false, Ordering::Release);
        worker.join().unwrap();
        assert_eq!(before, (0, 0));
        assert_eq!(
            before_udp.unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(before_report.is_none());
        let (mut len, _) = received.unwrap();
        if secure {
            assert_eq!(len, 12 + G711_FRAME_SAMPLES + TAG_LEN);
            let receiver = MediaSecurity::new(true);
            receiver.install(&[2; 30], &[1; 30]).unwrap();
            len = receiver.unprotect(&mut packet[..len]).unwrap();
        }
        let frame = parse_rtp_packet(&packet[..len]).unwrap();
        assert_eq!(
            frame.payload,
            &[codec::linear_to_alaw(0); G711_FRAME_SAMPLES]
        );
        let report = startup.snapshot(Instant::now()).unwrap();
        assert!(report.first_tx_ms.is_some());
        assert!(report.first_rx_ms.is_none());
        assert_eq!(report.tx_packets_first3s, sent.load(Ordering::Acquire));
    }

    #[test]
    fn startup_udp_receiver_counts_only_jitter_accepted_audio() {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        socket
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        let remote = peer.local_addr().unwrap();
        let local = socket.local_addr().unwrap();
        let startup = Arc::new(RtpStartup::default());
        let worker_startup = Arc::clone(&startup);
        let running = Arc::new(AtomicBool::new(true));
        let worker_running = Arc::clone(&running);
        let jb = Arc::new(parking_lot::Mutex::new(JitterBuffer::new(JitterConfig {
            min_depth: 3,
            max_depth: 10,
            frame_size: G711_FRAME_SAMPLES,
        })));
        let worker_jb = Arc::clone(&jb);
        startup.mark_connected(Instant::now(), true, false);
        // Wrong codec and a duplicate reach the socket. Only two distinct
        // negotiated frames should be reported as accepted.
        for (pt, sequence) in [(0, 1u16), (8, 2), (8, 2), (8, 3)] {
            let mut packet = [0u8; 12 + G711_FRAME_SAMPLES];
            packet[0] = 0x80;
            packet[1] = pt;
            packet[2..4].copy_from_slice(&sequence.to_be_bytes());
            packet[4..8].copy_from_slice(&(u32::from(sequence) * 160).to_be_bytes());
            packet[8..12].copy_from_slice(&42u32.to_be_bytes());
            peer.send_to(&packet, local).unwrap();
        }
        let worker = std::thread::spawn(move || {
            rtp_recv_thread(
                worker_jb,
                socket,
                worker_running,
                Arc::new(RwLock::new(CodecType::PCMA)),
                Arc::default(),
                Arc::default(),
                Arc::default(),
                Arc::new(RwLock::new(Some(remote))),
                Arc::default(),
                Arc::default(),
                Arc::new(AtomicBool::new(true)),
                Arc::new(MediaSecurity::new(false)),
                None,
                worker_startup,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while jb.lock().stats().packets_accepted < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        running.store(false, Ordering::Release);
        worker.join().unwrap();
        let report = startup.snapshot(Instant::now()).unwrap();
        assert!(report.first_rx_ms.is_some());
        assert!(report.first_tx_ms.is_none());
        assert_eq!(report.rx_packets_first3s, 2);
        assert_eq!(jb.lock().stats().packets_duplicate, 1);
    }

    #[test]
    fn secure_udp_receiver_authenticates_before_learning_counting_or_playout() {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        socket
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let local = socket.local_addr().unwrap();
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        let other = UdpSocket::bind("127.0.0.1:0").unwrap();
        let signaled = peer.local_addr().unwrap();
        let sender = MediaSecurity::new(true);
        sender.install(&[1; 30], &[2; 30]).unwrap();
        let receiver = Arc::new(MediaSecurity::new(true));
        receiver.install(&[2; 30], &[1; 30]).unwrap();

        let mut packet = [0u8; 12 + G711_FRAME_SAMPLES + TAG_LEN];
        packet[0] = 0x80;
        packet[8..12].copy_from_slice(&42u32.to_be_bytes());
        for sequence in 1u16..=5 {
            packet[1] = if sequence == 1 { 0 } else { 8 };
            packet[2..4].copy_from_slice(&sequence.to_be_bytes());
            packet[4..8].copy_from_slice(&(u32::from(sequence) * 160).to_be_bytes());
            packet[12..].fill(0);
            if sequence <= 3 {
                // Clear wrong codec and two consecutive clear packets from
                // a different port would otherwise affect diagnostics and NAT.
                other
                    .send_to(&packet[..12 + G711_FRAME_SAMPLES], local)
                    .unwrap();
                continue;
            }
            let len = sender
                .protect(&mut packet, 12 + G711_FRAME_SAMPLES)
                .unwrap();
            if sequence == 4 {
                packet[len - 1] ^= 1;
                peer.send_to(&packet[..len], local).unwrap();
                packet[len - 1] ^= 1;
                peer.send_to(&packet[..len], local).unwrap();
            }
            peer.send_to(&packet[..len], local).unwrap();
        }

        let running = Arc::new(AtomicBool::new(true));
        let worker_running = Arc::clone(&running);
        let jb = Arc::new(parking_lot::Mutex::new(JitterBuffer::new(JitterConfig {
            min_depth: 3,
            max_depth: 10,
            frame_size: G711_FRAME_SAMPLES,
        })));
        let worker_jb = Arc::clone(&jb);
        let remote = Arc::new(RwLock::new(Some(signaled)));
        let worker_remote = Arc::clone(&remote);
        let changes = Arc::new(AtomicU32::new(0));
        let worker_changes = Arc::clone(&changes);
        let received = Arc::new(AtomicU32::new(0));
        let worker_received = Arc::clone(&received);
        let wrong = Arc::new(AtomicU64::new(0));
        let worker_wrong = Arc::clone(&wrong);
        let invalid = Arc::new(AtomicU64::new(0));
        let worker_invalid = Arc::clone(&invalid);
        let notices = Arc::new(AtomicU32::new(0));
        let worker_notices = Arc::clone(&notices);
        let worker = std::thread::spawn(move || {
            rtp_recv_thread(
                worker_jb,
                socket,
                worker_running,
                Arc::new(RwLock::new(CodecType::PCMA)),
                worker_received,
                worker_wrong,
                worker_invalid,
                worker_remote,
                worker_changes,
                Arc::default(),
                Arc::new(AtomicBool::new(true)),
                receiver,
                Some(Arc::new(move || {
                    worker_notices.fetch_add(1, Ordering::Relaxed);
                })),
                Arc::default(),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while jb.lock().stats().packets_accepted < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        running.store(false, Ordering::Release);
        worker.join().unwrap();
        assert_eq!(received.load(Ordering::Relaxed), 2);
        assert_eq!(notices.load(Ordering::Relaxed), 1);
        assert_eq!(wrong.load(Ordering::Relaxed), 0);
        assert_eq!(invalid.load(Ordering::Relaxed), 0);
        assert_eq!(changes.load(Ordering::Relaxed), 0);
        assert_eq!(*remote.read(), Some(signaled));
        assert_eq!(jb.lock().stats().packets_accepted, 2);
        assert_eq!(jb.lock().stats().packets_duplicate, 0);
    }

    #[test]
    fn negotiated_media_permission_transitions_report_only_changes() {
        let tx_media_enabled = AtomicBool::new(true);
        let rx_media_enabled = AtomicBool::new(true);

        assert_eq!(
            update_media_permission_atomics(&tx_media_enabled, &rx_media_enabled, true, true),
            MediaPermissionTransition {
                tx_changed: false,
                rx_changed: false,
            }
        );
        assert_eq!(
            update_media_permission_atomics(&tx_media_enabled, &rx_media_enabled, false, true),
            MediaPermissionTransition {
                tx_changed: true,
                rx_changed: false,
            }
        );
        assert_eq!(
            update_media_permission_atomics(&tx_media_enabled, &rx_media_enabled, false, false),
            MediaPermissionTransition {
                tx_changed: false,
                rx_changed: true,
            }
        );
        assert!(!tx_media_enabled.load(Ordering::Acquire));
        assert!(!rx_media_enabled.load(Ordering::Acquire));
    }

    #[test]
    fn tx_send_decision_intersects_permission_hold_and_capture_epoch() {
        assert!(should_send_rtp_tick(true, true, false, 7, 7));
        assert!(!should_send_rtp_tick(false, true, false, 7, 7));
        assert!(!should_send_rtp_tick(true, false, false, 7, 7));
        assert!(!should_send_rtp_tick(true, true, true, 7, 7));
        assert!(!should_send_rtp_tick(true, true, false, 7, 8));
    }

    #[test]
    fn rtp_clock_advances_timestamp_but_sequence_only_when_consumed() {
        let mut sequence = u16::MAX;
        let mut timestamp = u32::MAX - 100;

        advance_rtp_clock_after_tick(&mut sequence, &mut timestamp, 160, false);
        assert_eq!(sequence, u16::MAX);
        assert_eq!(timestamp, 59);

        advance_rtp_clock_after_tick(&mut sequence, &mut timestamp, 160, true);
        assert_eq!(sequence, 0);
        assert_eq!(timestamp, 219);
    }

    #[test]
    fn normalizes_percentage_volume_settings() {
        assert!((normalize_volume_setting(75.0) - 0.75).abs() < f32::EPSILON);
        assert!((output_scale_from_setting(150.0) - 1.5).abs() < f32::EPSILON);
    }

    #[test]
    fn converts_monotonic_duration_to_g711_rtp_clock_ticks() {
        assert_eq!(duration_to_rtp_audio_clock_ticks(Duration::ZERO), 0);
        assert_eq!(
            duration_to_rtp_audio_clock_ticks(Duration::from_millis(20)),
            160
        );
        assert_eq!(
            duration_to_rtp_audio_clock_ticks(Duration::from_millis(1_500)),
            12_000
        );
    }

    #[test]
    fn mic_boost_uses_bounded_input_gain() {
        assert!((input_gain_multiplier(1.0, false) - 1.0).abs() < f32::EPSILON);
        assert!((input_gain_multiplier(1.0, true) - 3.0).abs() < f32::EPSILON);
        assert!((input_gain_multiplier(2.0, true) - 4.0).abs() < f32::EPSILON);
    }

    #[test]
    fn invalid_volume_falls_back_to_unity() {
        assert!((normalize_volume_setting(f32::NAN) - 1.0).abs() < f32::EPSILON);
        assert!((normalize_volume_setting(f32::INFINITY) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn raw_input_ring_capacity_is_time_based_and_bounded() {
        assert_eq!(raw_input_ring_capacity(8_000), 1_600);
        assert_eq!(raw_input_ring_capacity(48_000), 9_600);
        assert_eq!(raw_input_ring_capacity(192_000), RAW_INPUT_RING_MAX_SAMPLES);
        assert_eq!(raw_input_ring_capacity(384_000), RAW_INPUT_RING_MAX_SAMPLES);
        assert_eq!(raw_input_ring_capacity(0), 1);
    }

    #[test]
    fn input_callback_downmixes_supported_sample_formats() {
        let f32_result = run_input_callback(&[1.0f32, 0.0], 2, 4, |sample| *sample);
        let i16_result =
            run_input_callback(&[i16::MAX, 0], 2, 4, |sample| *sample as f32 / 32768.0);
        let u16_result = run_input_callback(&[u16::MAX, 32768], 2, 4, |sample| {
            (*sample as f32 - 32768.0) / 32768.0
        });

        assert!((f32_result.samples[0] - 0.5).abs() < f32::EPSILON);
        assert!((i16_result.samples[0] - 0.5).abs() < 0.0001);
        assert!((u16_result.samples[0] - 0.5).abs() < 0.0001);
        assert_eq!(f32_result.callback_count, 1);
        assert_eq!(f32_result.callback_epoch, 0);
    }

    #[test]
    fn input_callback_reports_raw_ring_overflow_and_preserves_raw_metrics() {
        let result = run_input_callback(&[0.5f32, -0.5, 1.0, 0.0, 0.25, 0.75], 2, 2, |sample| {
            *sample
        });

        assert_eq!(result.samples, vec![0.0, 0.5]);
        assert_eq!(result.overruns, 1);
        assert_eq!(result.nonzero_count, 5);
        assert!((result.max_level - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn capture_batch_resamples_limits_and_counts_send_ring_overflow() {
        let raw_ring = HeapRb::<f32>::new(8);
        let (mut raw_producer, mut raw_consumer) = raw_ring.split();
        for sample in [0.25, 1.2, -1.2] {
            raw_producer.try_push(sample).unwrap();
        }
        let mic_ring = HeapRb::<i16>::new(2);
        let (mut mic_producer, mut mic_consumer) = mic_ring.split();
        let shared = test_capture_worker_shared();
        let mut resampler = InputResampler::new(8_000);

        let stats = process_capture_batch(
            &mut resampler,
            &mut raw_consumer,
            &mut mic_producer,
            &shared,
            0,
        );

        assert_eq!(stats.consumed_samples, 3);
        assert_eq!(stats.processed_samples, 3);
        assert_eq!(stats.dropped_samples, 1);
        assert!(stats.limiter_hits >= 1);
        assert_eq!(mic_consumer.occupied_len(), 2);
        assert!(mic_consumer.try_pop().is_some_and(|sample| sample != 0));
    }

    #[test]
    fn capture_batch_does_not_consume_across_reset_epoch() {
        let raw_ring = HeapRb::<f32>::new(4);
        let (mut raw_producer, mut raw_consumer) = raw_ring.split();
        raw_producer.try_push(0.5).unwrap();
        let mic_ring = HeapRb::<i16>::new(4);
        let (mut mic_producer, _) = mic_ring.split();
        let shared = test_capture_worker_shared();
        shared.reset_epoch.store(1, Ordering::Release);
        let mut resampler = InputResampler::new(48_000);

        let stats = process_capture_batch(
            &mut resampler,
            &mut raw_consumer,
            &mut mic_producer,
            &shared,
            0,
        );

        assert_eq!(stats, CaptureBatchStats::default());
        assert_eq!(raw_consumer.occupied_len(), 1);
        clear_raw_input_ring(&mut raw_consumer);
        assert_eq!(raw_consumer.occupied_len(), 0);
    }

    #[test]
    fn streaming_input_resampler_produces_stable_sample_counts() {
        for (device_rate, input_samples, expected_output) in [
            (8_000, 80_000usize, 80_000usize),
            (44_100, 441_000usize, 80_000usize),
            (48_000, 480_000usize, 80_000usize),
        ] {
            let mut resampler = InputResampler::new(device_rate);
            let mut output_count = 0usize;
            for index in 0..input_samples {
                let sample = ((index % 97) as f32 / 48.0) - 1.0;
                resampler.process_sample(sample, |_| output_count += 1);
            }
            assert_eq!(output_count, expected_output, "device_rate={device_rate}");
        }
    }

    #[test]
    fn streaming_input_resampler_is_callback_chunk_invariant() {
        fn process(chunks: &[usize]) -> Vec<f32> {
            let mut resampler = InputResampler::new(44_100);
            let mut output = Vec::new();
            let mut sample_index = 0usize;
            for &chunk in chunks {
                for _ in 0..chunk {
                    let sample = ((sample_index % 127) as f32 / 63.0) - 1.0;
                    resampler.process_sample(sample, |value| output.push(value));
                    sample_index += 1;
                }
            }
            output
        }

        let contiguous = process(&[4_410]);
        let chunked = process(&[127, 480, 37, 1_024, 2_742]);
        assert_eq!(contiguous, chunked);
    }

    #[test]
    fn mic_frame_assembler_prebuffers_without_consuming_audio() {
        let ring = HeapRb::<i16>::new(1_000);
        let (mut producer, mut consumer) = ring.split();
        for sample in 0..319i16 {
            producer.try_push(sample).unwrap();
        }

        let mut assembler = MicFrameAssembler::default();
        let mut output = [1i16; G711_FRAME_SAMPLES];
        let prebuffer = assembler.assemble(&mut consumer, &mut output);
        assert!(prebuffer.prebuffering);
        assert_eq!(consumer.occupied_len(), 319);
        assert!(output.iter().all(|&sample| sample == 0));

        producer.try_push(319).unwrap();
        let assembled = assembler.assemble(&mut consumer, &mut output);
        assert!(assembled.real_audio);
        assert!(!assembled.prebuffering);
        assert_eq!(consumer.occupied_len(), 160);
        assert_eq!(output[0], 0);
        assert_eq!(output[G711_FRAME_SAMPLES - 1], 159);
    }

    #[test]
    fn mic_frame_drift_correction_avoids_silent_frames() {
        let low_ring = HeapRb::<i16>::new(1_000);
        let (mut low_producer, mut low_consumer) = low_ring.split();
        for sample in 0..200i16 {
            low_producer.try_push(sample).unwrap();
        }
        let mut low_assembler = MicFrameAssembler {
            primed: true,
            drift_pressure: -(MIC_DRIFT_PRESSURE_THRESHOLD - 1),
            ..MicFrameAssembler::default()
        };
        let mut expanded = [0i16; G711_FRAME_SAMPLES];
        let low = low_assembler.assemble(&mut low_consumer, &mut expanded);
        assert!(low.expanded);
        assert_eq!(low.starvation_samples, 0);
        assert_eq!(expanded[0], 0);
        assert_eq!(expanded[G711_FRAME_SAMPLES - 1], 158);

        let high_ring = HeapRb::<i16>::new(1_000);
        let (mut high_producer, mut high_consumer) = high_ring.split();
        for sample in 0..401i16 {
            high_producer.try_push(sample).unwrap();
        }
        let mut high_assembler = MicFrameAssembler {
            primed: true,
            drift_pressure: MIC_DRIFT_PRESSURE_THRESHOLD - 1,
            ..MicFrameAssembler::default()
        };
        let mut compressed = [0i16; G711_FRAME_SAMPLES];
        let high = high_assembler.assemble(&mut high_consumer, &mut compressed);
        assert!(high.compressed);
        assert_eq!(high.starvation_samples, 0);
        assert_eq!(compressed[0], 0);
        assert_eq!(compressed[G711_FRAME_SAMPLES - 1], 160);
    }

    #[test]
    fn mic_frame_assembler_ignores_regular_callback_bursts() {
        fn verify_pattern(pattern: &[usize]) {
            let ring = HeapRb::<i16>::new(2_000);
            let (mut producer, mut consumer) = ring.split();
            let mut assembler = MicFrameAssembler::default();
            let mut output = [0i16; G711_FRAME_SAMPLES];
            let mut expanded = 0usize;
            let mut compressed = 0usize;
            let mut starvation = 0usize;

            for _ in 0..100 {
                for &captured in pattern {
                    for _ in 0..captured {
                        producer.try_push(1_000).unwrap();
                    }
                    let result = assembler.assemble(&mut consumer, &mut output);
                    expanded += result.expanded as usize;
                    compressed += result.compressed as usize;
                    starvation += result.starvation_samples;
                }
            }

            assert_eq!(expanded, 0, "pattern={pattern:?}");
            assert_eq!(compressed, 0, "pattern={pattern:?}");
            assert_eq!(starvation, 0, "pattern={pattern:?}");
        }

        verify_pattern(&[320, 0]);
        verify_pattern(&[480, 0, 0]);
        verify_pattern(&[640, 0, 0, 0]);
    }

    #[test]
    fn mic_frame_assembler_converges_for_offset_callback_bursts() {
        let ring = HeapRb::<i16>::new(2_000);
        let (mut producer, mut consumer) = ring.split();
        let mut assembler = MicFrameAssembler::default();
        let mut output = [0i16; G711_FRAME_SAMPLES];
        let mut expanded = 0usize;
        let mut compressed = 0usize;
        let mut starvation = 0usize;

        let mut run_cycles = |cycles: usize| {
            for _ in 0..cycles {
                for captured in [240, 0, 240] {
                    for _ in 0..captured {
                        producer.try_push(1_000).unwrap();
                    }
                    let result = assembler.assemble(&mut consumer, &mut output);
                    expanded += result.expanded as usize;
                    compressed += result.compressed as usize;
                    starvation += result.starvation_samples;
                }
            }
            (expanded, compressed, starvation)
        };

        let settled = run_cycles(500);
        let after_observation = run_cycles(200);
        assert_eq!(after_observation, settled);
        assert_eq!(after_observation.2, 0);
    }

    #[test]
    fn mic_frame_assembler_handles_realistic_clock_drift() {
        fn verify(parts_per_million: i32) {
            let ring = HeapRb::<i16>::new(2_000);
            let (mut producer, mut consumer) = ring.split();
            let mut assembler = MicFrameAssembler::default();
            let mut output = [0i16; G711_FRAME_SAMPLES];
            let samples_per_tick =
                G711_FRAME_SAMPLES as f64 * (1.0 + parts_per_million as f64 / 1_000_000.0);
            let mut capture_accumulator = 0.0f64;

            for _ in 0..20_000 {
                capture_accumulator += samples_per_tick;
                let captured = capture_accumulator.floor() as usize;
                capture_accumulator -= captured as f64;
                for _ in 0..captured {
                    producer.try_push(1_000).unwrap();
                }

                let result = assembler.assemble(&mut consumer, &mut output);
                assert_eq!(result.starvation_samples, 0, "ppm={parts_per_million}");
                assert_eq!(result.latency_drops, 0, "ppm={parts_per_million}");
                assert!(result.queue_depth_samples <= G711_FRAME_SAMPLES * 3);
            }
        }

        verify(-1_000);
        verify(1_000);
    }

    #[test]
    fn mic_frame_starvation_conceals_only_the_missing_tail() {
        let ring = HeapRb::<i16>::new(1_000);
        let (mut producer, mut consumer) = ring.split();
        for _ in 0..100 {
            producer.try_push(2_000).unwrap();
        }
        let mut assembler = MicFrameAssembler {
            primed: true,
            last_output: 1_000.0,
            ..MicFrameAssembler::default()
        };
        let mut output = [0i16; G711_FRAME_SAMPLES];

        let assembled = assembler.assemble(&mut consumer, &mut output);

        assert!(assembled.real_audio);
        assert_eq!(assembled.starvation_samples, 60);
        assert!(output[..100].iter().all(|&sample| sample == 2_000));
        assert!(output[100].abs() < 2_000);
        assert!(output[G711_FRAME_SAMPLES - 1].abs() < output[100].abs());
    }

    #[test]
    fn mic_frame_emergency_drop_reports_actual_samples() {
        let ring = HeapRb::<i16>::new(1_000);
        let (mut producer, mut consumer) = ring.split();
        for sample in 0..641i16 {
            producer.try_push(sample).unwrap();
        }
        let mut assembler = MicFrameAssembler::default();
        let mut output = [0i16; G711_FRAME_SAMPLES];

        let assembled = assembler.assemble(&mut consumer, &mut output);

        assert_eq!(assembled.latency_drops, 321);
        assert_eq!(consumer.occupied_len(), 160);
        assert_eq!(output[0], 321);
        assert_eq!(output[G711_FRAME_SAMPLES - 1], 480);
    }

    #[test]
    fn mic_frame_reset_discards_pre_mute_audio() {
        let ring = HeapRb::<i16>::new(1_000);
        let (mut producer, mut consumer) = ring.split();
        for _ in 0..320 {
            producer.try_push(111).unwrap();
        }

        let mut assembler = MicFrameAssembler::default();
        assembler.clear_and_reset(&mut consumer);
        assert_eq!(consumer.occupied_len(), 0);

        for _ in 0..320 {
            producer.try_push(222).unwrap();
        }
        let mut output = [0i16; G711_FRAME_SAMPLES];
        let assembled = assembler.assemble(&mut consumer, &mut output);
        assert!(assembled.real_audio);
        assert!(output.iter().all(|&sample| sample == 222));
    }

    #[test]
    fn mic_frame_recovery_crossfades_into_new_audio() {
        let ring = HeapRb::<i16>::new(1_000);
        let (mut producer, mut consumer) = ring.split();
        let mut assembler = MicFrameAssembler {
            primed: true,
            last_output: 1_000.0,
            ..MicFrameAssembler::default()
        };
        let mut output = [0i16; G711_FRAME_SAMPLES];

        let starved = assembler.assemble(&mut consumer, &mut output);
        assert_eq!(starved.starvation_samples, G711_FRAME_SAMPLES);
        let previous = output[G711_FRAME_SAMPLES - 1];

        for _ in 0..160 {
            producer.try_push(10_000).unwrap();
        }
        let reprime = assembler.assemble(&mut consumer, &mut output);
        assert!(reprime.prebuffering);
        assert_eq!(reprime.starvation_samples, G711_FRAME_SAMPLES);
        assert_eq!(consumer.occupied_len(), 160);

        for _ in 0..160 {
            producer.try_push(10_000).unwrap();
        }
        let recovered = assembler.assemble(&mut consumer, &mut output);
        assert!(recovered.real_audio);
        assert!(output[0] > previous);
        assert!(output[0] < 10_000);
        assert_eq!(output[7], 10_000);
    }

    #[test]
    fn mic_frame_resampling_is_bit_exact_at_native_size() {
        let input: [i16; G711_FRAME_SAMPLES] = std::array::from_fn(|index| index as i16 - 80);
        let mut output = [0i16; G711_FRAME_SAMPLES];
        resample_mic_frame(&input, &mut output);
        assert_eq!(output, input);
    }

    #[test]
    fn parses_rtp_payload_with_extension_and_padding() {
        let mut packet = vec![
            0xb0, 0x08, 0x12, 0x34, 0x00, 0x00, 0x00, 0xa0, 0x01, 0x02, 0x03, 0x04,
        ];
        packet.extend_from_slice(&[0xbe, 0xde, 0x00, 0x01]);
        packet.extend_from_slice(&[0xaa, 0xbb, 0xcc, 0xdd]);
        packet.extend_from_slice(&[1, 2, 3, 0, 2]);

        let parsed = parse_rtp_packet(&packet).expect("valid RTP packet");

        assert_eq!(parsed.payload_type, 8);
        assert_eq!(parsed.sequence, 0x1234);
        assert_eq!(parsed.timestamp, 0xa0);
        assert_eq!(parsed.ssrc, 0x01020304);
        assert_eq!(parsed.payload, &[1, 2, 3]);
    }

    #[test]
    fn rejects_rtcp_and_invalid_rtp_padding() {
        let rtcp_like = [0x80, 200, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        assert!(parse_rtp_packet(&rtcp_like).is_none());

        let invalid_padding = [0xa0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 9];
        assert!(parse_rtp_packet(&invalid_padding).is_none());
    }

    #[test]
    fn receive_payload_must_match_negotiated_codec_and_twenty_ms_size() {
        assert_eq!(
            classify_rtp_audio_payload(8, G711_FRAME_SAMPLES, CodecType::PCMA),
            RtpAudioPayloadDisposition::Accept
        );
        assert_eq!(
            classify_rtp_audio_payload(0, G711_FRAME_SAMPLES, CodecType::PCMA),
            RtpAudioPayloadDisposition::WrongCodec
        );
        assert_eq!(
            classify_rtp_audio_payload(8, G711_FRAME_SAMPLES / 2, CodecType::PCMA),
            RtpAudioPayloadDisposition::InvalidSize
        );
        assert_eq!(
            classify_rtp_audio_payload(101, 4, CodecType::PCMA),
            RtpAudioPayloadDisposition::IgnoreAuxiliary
        );
    }

    #[test]
    fn remote_media_started_callback_is_emitted_once() {
        let notifications = Arc::new(AtomicU32::new(0));
        let notifications_for_callback = Arc::clone(&notifications);
        let callback: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            notifications_for_callback.fetch_add(1, Ordering::Relaxed);
        });
        let mut already_notified = false;

        notify_remote_media_started_once(&mut already_notified, &Some(callback.clone()));
        notify_remote_media_started_once(&mut already_notified, &Some(callback));

        assert!(already_notified);
        assert_eq!(notifications.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn rtp_source_requires_a_negotiated_ip_even_for_private_endpoints() {
        let advertised_private: SocketAddr = "10.0.0.25:4000".parse().unwrap();
        let actual_public: SocketAddr = "198.51.100.10:62000".parse().unwrap();
        let unrelated_public: SocketAddr = "203.0.113.10:62000".parse().unwrap();
        let same_host_new_port: SocketAddr = "198.51.100.10:62002".parse().unwrap();

        assert!(!is_allowed_rtp_source(None, actual_public));
        assert!(!is_allowed_rtp_source(
            Some(advertised_private),
            actual_public
        ));
        assert!(!is_allowed_rtp_source(
            Some(actual_public),
            unrelated_public
        ));
        assert!(is_allowed_rtp_source(Some(actual_public), actual_public));
        assert!(is_allowed_rtp_source(
            Some(actual_public),
            same_host_new_port
        ));
        assert!(!is_allowed_rtp_source(
            Some("[fd00::1]:4000".parse().unwrap()),
            "[2001:db8::2]:4000".parse().unwrap()
        ));
        assert!(!is_allowed_rtp_source(
            Some(actual_public),
            "198.51.100.10:0".parse().unwrap()
        ));
    }

    #[test]
    fn rtp_port_learning_cannot_override_a_new_sdp_destination() {
        let original: SocketAddr = "10.0.0.25:4000".parse().unwrap();
        let learned: SocketAddr = "10.0.0.25:4100".parse().unwrap();
        let renegotiated: SocketAddr = "10.0.0.25:4200".parse().unwrap();
        let other: SocketAddr = "198.51.100.10:62000".parse().unwrap();
        let remote = RwLock::new(None);
        let changes = AtomicU32::new(0);
        maybe_update_remote_rtp_source(&remote, &changes, None, other);
        assert_eq!(*remote.read(), None);
        *remote.write() = Some(original);
        maybe_update_remote_rtp_source(&remote, &changes, Some(original), other);
        maybe_update_remote_rtp_source(&remote, &changes, Some(original), original);
        assert_eq!(*remote.read(), Some(original));
        *remote.write() = Some(renegotiated);
        maybe_update_remote_rtp_source(&remote, &changes, Some(original), learned);
        assert_eq!(*remote.read(), Some(renegotiated));
        assert_eq!(changes.load(Ordering::Relaxed), 0);
        maybe_update_remote_rtp_source(&remote, &changes, Some(renegotiated), learned);
        assert_eq!(*remote.read(), Some(learned));
        assert_eq!(changes.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn remote_source_probation_requires_bounded_consecutive_rtp_frames() {
        let source: SocketAddr = "198.51.100.10:62000".parse().unwrap();
        let mut probation = RemoteSourceProbation::default();

        assert!(!probation.observe(source, 100, 10_000, 7, 1_000));
        assert!(probation.observe(source, 101, 10_160, 7, 1_160));

        probation.clear();
        assert!(!probation.observe(source, 200, 20_000, 8, 2_000));
        assert!(!probation.observe(source, 201, 20_160, 8, 2_000 + 1_601));
        assert!(probation.observe(source, 202, 20_320, 8, 2_000 + 1_761));
    }

    #[test]
    fn remote_source_probation_restarts_on_source_or_rtp_discontinuity() {
        let first: SocketAddr = "198.51.100.10:62000".parse().unwrap();
        let second: SocketAddr = "198.51.100.10:62002".parse().unwrap();
        let mut probation = RemoteSourceProbation::default();

        assert!(!probation.observe(first, 100, 10_000, 7, 1_000));
        assert!(!probation.observe(second, 101, 10_160, 7, 1_160));
        assert!(!probation.observe(second, 102, 99_999, 7, 1_320));
        assert!(probation.observe(second, 103, 100_159, 7, 1_480));
    }
}
