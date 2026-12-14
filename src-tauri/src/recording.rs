// Call Recording — WAV file writer for capturing call audio.
//
// Records both sides of the call (local mic + remote audio) into a stereo
// WAV file: left channel = local, right channel = remote.
//
// Uses lock-free ring buffers fed by the RTP session.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::models::RecordingFormat;
use parking_lot::Mutex;
use ringbuf::{
    traits::{Consumer, Producer, Split},
    HeapRb,
};
use tracing::{error, info, warn};

const TRANSCODE_SOURCE_MISSING: &str = "recording.transcode.source_missing";
const TRANSCODE_FFMPEG_UNAVAILABLE: &str = "recording.transcode.ffmpeg_unavailable";
const TRANSCODE_FFMPEG_FAILED: &str = "recording.transcode.ffmpeg_failed";

/// Handle to an active recording session.
pub struct CallRecording {
    running: Arc<AtomicBool>,
    output_format: RecordingFormat,
    source_wav_path: PathBuf,
    target_path: PathBuf,
    local_producer: Arc<Mutex<ringbuf::HeapProd<i16>>>,
    remote_producer: Arc<Mutex<ringbuf::HeapProd<i16>>>,
    writer_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl CallRecording {
    /// Start recording a call.
    ///
    /// `base_dir` — directory to save recordings in  
    /// `call_id` — numeric call ID for filename  
    /// `remote_number` — remote party number for filename  
    pub fn start(
        base_dir: &Path,
        call_id: u32,
        remote_number: &str,
        output_format: RecordingFormat,
    ) -> Result<Arc<Self>, String> {
        crate::capabilities::ensure_local_recording_available()?;
        std::fs::create_dir_all(base_dir)
            .map_err(|e| format!("Failed to create recording dir: {e}"))?;

        // Build filename base: YYYY-MM-DD_HH-MM-SS_remote
        let now = jiff::Zoned::now();
        let safe_number: String = remote_number
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '+' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let filename_base = format!("{}_{}", now.strftime("%Y-%m-%d_%H-%M-%S"), safe_number);
        let source_wav_path = base_dir.join(format!("{filename_base}.wav"));
        let target_path = match output_format {
            RecordingFormat::Wav => source_wav_path.clone(),
            RecordingFormat::Mp3 => base_dir.join(format!("{filename_base}.mp3")),
        };

        info!("[REC] Starting recording (format: {:?})", output_format);

        let running = Arc::new(AtomicBool::new(true));

        // Ring buffers: RTP session pushes samples, writer thread consumes
        // 2 seconds of buffer at 8kHz mono
        let local_ring = HeapRb::<i16>::new(16000);
        let (local_prod, local_cons) = local_ring.split();
        let local_producer = Arc::new(Mutex::new(local_prod));
        let local_consumer = Arc::new(Mutex::new(local_cons));

        let remote_ring = HeapRb::<i16>::new(16000);
        let (remote_prod, remote_cons) = remote_ring.split();
        let remote_producer = Arc::new(Mutex::new(remote_prod));
        let remote_consumer = Arc::new(Mutex::new(remote_cons));

        // Writer thread — drains both ring buffers and writes interleaved stereo WAV
        let writer_running = Arc::clone(&running);
        let writer_path = source_wav_path.clone();
        let writer_thread = std::thread::Builder::new()
            .name(format!("rec-writer-{call_id}"))
            .spawn(move || {
                if let Err(e) = recording_writer_thread(
                    writer_path,
                    local_consumer,
                    remote_consumer,
                    writer_running,
                ) {
                    let _ = e;
                    error!(
                        code = "recording.writer.failed",
                        "[REC] Writer thread failed"
                    );
                }
            })
            .map_err(|e| format!("Failed to spawn recording thread: {e}"))?;

        Ok(Arc::new(Self {
            running,
            output_format,
            source_wav_path,
            target_path,
            local_producer,
            remote_producer,
            writer_thread: Mutex::new(Some(writer_thread)),
        }))
    }

    /// Push local (microphone) audio samples to the recording.
    pub fn push_local(&self, samples: &[i16]) {
        if !self.running.load(Ordering::Relaxed) {
            return;
        }
        let mut prod = self.local_producer.lock();
        for &s in samples {
            let _ = prod.try_push(s);
        }
    }

    /// Push remote (received) audio samples to the recording.
    pub fn push_remote(&self, samples: &[i16]) {
        if !self.running.load(Ordering::Relaxed) {
            return;
        }
        let mut prod = self.remote_producer.lock();
        for &s in samples {
            let _ = prod.try_push(s);
        }
    }

    /// Stop recording and finalize the output file.
    pub fn stop(&self) {
        if self.running.swap(false, Ordering::SeqCst) {
            info!("[REC] Stopping recording");

            if let Some(handle) = self.writer_thread.lock().take() {
                if let Err(e) = handle.join() {
                    let _ = e;
                    warn!(
                        code = "recording.writer.join_failed",
                        "[REC] Writer thread join failed"
                    );
                }
            }

            if self.output_format == RecordingFormat::Mp3 {
                match transcode_wav_to_mp3(&self.source_wav_path, &self.target_path) {
                    Ok(_) => {
                        if let Err(e) = std::fs::remove_file(&self.source_wav_path) {
                            let _ = e;
                            warn!(
                                code = "recording.temp_cleanup.failed",
                                "[REC] MP3 conversion succeeded but WAV cleanup failed"
                            );
                        }
                    }
                    Err(code) => {
                        warn!(code, "[REC] MP3 conversion failed; WAV source was retained");
                    }
                }
            }
        }
    }

    /// Get the path of the recording file.
    pub fn file_path(&self) -> &Path {
        &self.target_path
    }
}

impl Drop for CallRecording {
    fn drop(&mut self) {
        self.stop();
    }
}

fn transcode_wav_to_mp3(wav_path: &Path, mp3_path: &Path) -> Result<(), &'static str> {
    if !wav_path.exists() {
        return Err(TRANSCODE_SOURCE_MISSING);
    }

    let status = Command::new("ffmpeg")
        .arg("-y")
        .arg("-loglevel")
        .arg("error")
        .arg("-i")
        .arg(wav_path)
        .arg("-codec:a")
        .arg("libmp3lame")
        .arg("-q:a")
        .arg("4")
        .arg(mp3_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| TRANSCODE_FFMPEG_UNAVAILABLE)?;

    if !status.success() {
        return Err(TRANSCODE_FFMPEG_FAILED);
    }

    info!("[REC] MP3 conversion completed");
    Ok(())
}

// ─── WAV writer thread ───────────────────────────────────

fn recording_writer_thread(
    path: PathBuf,
    local_consumer: Arc<Mutex<ringbuf::HeapCons<i16>>>,
    remote_consumer: Arc<Mutex<ringbuf::HeapCons<i16>>>,
    running: Arc<AtomicBool>,
) -> Result<(), String> {
    let file = File::create(&path).map_err(|e| format!("Failed to create WAV file: {e}"))?;
    let mut writer = BufWriter::new(file);

    // Write WAV header placeholder (will be updated at end)
    let header_pos = write_wav_header(&mut writer, 0, 2, 8000, 16)
        .map_err(|e| format!("Failed to write WAV header: {e}"))?;

    let mut total_frames: u32 = 0;
    let drain_interval = std::time::Duration::from_millis(50); // drain every 50ms

    while running.load(Ordering::Relaxed) {
        std::thread::sleep(drain_interval);

        // Drain both buffers
        let mut local_buf = Vec::new();
        let mut remote_buf = Vec::new();

        {
            let mut cons = local_consumer.lock();
            while let Some(s) = cons.try_pop() {
                local_buf.push(s);
            }
        }
        {
            let mut cons = remote_consumer.lock();
            while let Some(s) = cons.try_pop() {
                remote_buf.push(s);
            }
        }

        // Interleave: L=local, R=remote (stereo)
        let frames = local_buf.len().max(remote_buf.len());
        if frames == 0 {
            continue;
        }

        for i in 0..frames {
            let local_sample = local_buf.get(i).copied().unwrap_or(0);
            let remote_sample = remote_buf.get(i).copied().unwrap_or(0);
            // Write little-endian i16 for each channel
            let _ = writer.write_all(&local_sample.to_le_bytes());
            let _ = writer.write_all(&remote_sample.to_le_bytes());
        }

        total_frames += frames as u32;
    }

    // Final drain
    {
        let mut local_buf = Vec::new();
        let mut remote_buf = Vec::new();
        {
            let mut cons = local_consumer.lock();
            while let Some(s) = cons.try_pop() {
                local_buf.push(s);
            }
        }
        {
            let mut cons = remote_consumer.lock();
            while let Some(s) = cons.try_pop() {
                remote_buf.push(s);
            }
        }
        let frames = local_buf.len().max(remote_buf.len());
        for i in 0..frames {
            let local_sample = local_buf.get(i).copied().unwrap_or(0);
            let remote_sample = remote_buf.get(i).copied().unwrap_or(0);
            let _ = writer.write_all(&local_sample.to_le_bytes());
            let _ = writer.write_all(&remote_sample.to_le_bytes());
        }
        total_frames += frames as u32;
    }

    writer.flush().map_err(|e| format!("Flush error: {e}"))?;

    // Update WAV header with final size
    let inner = writer
        .into_inner()
        .map_err(|e| format!("into_inner: {e}"))?;
    update_wav_header(inner, header_pos, total_frames, 2, 16)
        .map_err(|e| format!("Failed to update WAV header: {e}"))?;

    info!("[REC] Recording saved ({total_frames} frames)");
    Ok(())
}

// ─── WAV header helpers ──────────────────────────────────

/// Write a WAV header. Returns the position where data size should be updated.
fn write_wav_header(
    writer: &mut BufWriter<File>,
    data_size: u32,
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u16,
) -> Result<u64, std::io::Error> {
    let byte_rate = sample_rate * channels as u32 * bits_per_sample as u32 / 8;
    let block_align = channels * bits_per_sample / 8;
    let chunk_size = 36 + data_size;

    writer.write_all(b"RIFF")?;
    writer.write_all(&chunk_size.to_le_bytes())?; // will update
    writer.write_all(b"WAVE")?;

    // fmt subchunk
    writer.write_all(b"fmt ")?;
    writer.write_all(&16u32.to_le_bytes())?; // subchunk1 size
    writer.write_all(&1u16.to_le_bytes())?; // PCM format
    writer.write_all(&channels.to_le_bytes())?;
    writer.write_all(&sample_rate.to_le_bytes())?;
    writer.write_all(&byte_rate.to_le_bytes())?;
    writer.write_all(&block_align.to_le_bytes())?;
    writer.write_all(&bits_per_sample.to_le_bytes())?;

    // data subchunk
    writer.write_all(b"data")?;
    let data_size_pos = 40; // position of the data size field
    writer.write_all(&data_size.to_le_bytes())?; // will update

    Ok(data_size_pos)
}

/// Update WAV header with final data size.
fn update_wav_header(
    mut file: File,
    _data_size_pos: u64,
    total_frames: u32,
    channels: u16,
    bits_per_sample: u16,
) -> Result<(), std::io::Error> {
    use std::io::{Seek, SeekFrom};

    let data_size = total_frames * channels as u32 * bits_per_sample as u32 / 8;
    let chunk_size = 36 + data_size;

    // Update RIFF chunk size
    file.seek(SeekFrom::Start(4))?;
    file.write_all(&chunk_size.to_le_bytes())?;

    // Update data subchunk size
    file.seek(SeekFrom::Start(40))?;
    file.write_all(&data_size.to_le_bytes())?;

    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{transcode_wav_to_mp3, CallRecording, TRANSCODE_SOURCE_MISSING};
    use crate::capabilities::LOCAL_RECORDING_UNAVAILABLE_ERROR;
    use crate::models::RecordingFormat;
    use std::path::{Path, PathBuf};

    fn unique_test_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!("calltrix-{label}-{}", uuid::Uuid::new_v4()))
    }

    fn expect_recording_unavailable(result: Result<std::sync::Arc<CallRecording>, String>) {
        match result {
            Err(error) => assert_eq!(error, LOCAL_RECORDING_UNAVAILABLE_ERROR),
            Ok(recording) => {
                recording.stop();
                panic!("disabled local recording unexpectedly started")
            }
        }
    }

    #[test]
    fn missing_transcode_source_returns_stable_error_code() {
        let source = Path::new("synthetic-missing-recording.wav");
        let target = Path::new("synthetic-missing-recording.mp3");

        assert_eq!(
            transcode_wav_to_mp3(source, target),
            Err(TRANSCODE_SOURCE_MISSING)
        );
    }

    #[test]
    fn disabled_recording_does_not_create_capture_directory() {
        let base_dir = unique_test_path("recording-disabled-missing");
        assert!(!base_dir.exists());

        let result = CallRecording::start(&base_dir, 42, "+15551234567", RecordingFormat::Wav);

        expect_recording_unavailable(result);
        assert!(!base_dir.exists());
    }

    #[test]
    fn disabled_recording_preserves_existing_sentinel_file() {
        let base_dir = unique_test_path("recording-disabled-sentinel");
        std::fs::create_dir(&base_dir).expect("create synthetic recording directory");
        let sentinel_path = base_dir.join("existing-recording.wav");
        let sentinel = b"synthetic existing recording";
        std::fs::write(&sentinel_path, sentinel).expect("create synthetic sentinel file");

        let result = CallRecording::start(&base_dir, 43, "+15557654321", RecordingFormat::Mp3);

        expect_recording_unavailable(result);
        assert_eq!(
            std::fs::read(&sentinel_path).expect("read synthetic sentinel file"),
            sentinel
        );
        assert_eq!(
            std::fs::read_dir(&base_dir)
                .expect("list synthetic recording directory")
                .count(),
            1
        );

        std::fs::remove_file(&sentinel_path).expect("remove synthetic sentinel file");
        std::fs::remove_dir(&base_dir).expect("remove synthetic recording directory");
    }
}
