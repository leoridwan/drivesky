//! Hardware-truthful live `cpal` microphone capture manager with stall heartbeat detection.
//!
//! Fixes Freefall #1156 / #1182 & Opensky #161:
//! - Never fakes "Listening" when no mic is open or when the OS audio stream silently stops delivering frames.
//! - Runs `!Send` `cpal::Stream` on a dedicated OS thread so `AudioCaptureHandle` is `Send + Sync`.
//! - Resamples ANY hardware sample rate & channel count (including multi-channel interfaces) to mono PCM16.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};
use drivesky_core::MicState;
use parking_lot::RwLock;
use tokio::sync::mpsc::{self, UnboundedReceiver};

use crate::resampler::{resample_to_mono_i16, rms_dbfs_i16};

/// Maximum duration (ms) without audio frames before marking `MicState::Capturing { stalled: true }`.
pub const MIC_STALL_TIMEOUT_MS: u64 = 1500;

/// Default capture output sample rate (24 kHz mono PCM16; resampled to 16 kHz for Whisper STT).
pub const DEFAULT_CAPTURE_SAMPLE_RATE: u32 = 24_000;

/// Lists all available audio input devices reported by the OS audio host.
pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for dev in devices {
        if let Ok(name) = dev.name() {
            if !name.trim().is_empty() {
                names.push(name);
            }
        }
    }
    names
}

/// Hardware-truthful audio input handle owning a background `cpal` stream thread.
pub struct AudioCaptureHandle {
    state: Arc<RwLock<MicState>>,
    last_frame_ms: Arc<AtomicU64>,
    rms_bits: Arc<AtomicU32>,
    running: Arc<AtomicBool>,
    target_rate: u32,
}

impl AudioCaptureHandle {
    /// Starts capturing audio from `preferred_device` (or OS default input device if `None`),
    /// emitting resampled mono PCM16 frames at `target_sample_rate` (typically 24_000 Hz).
    pub fn start(
        preferred_device: Option<&str>,
        target_sample_rate: u32,
    ) -> (Self, UnboundedReceiver<Vec<i16>>) {
        let target_rate = target_sample_rate.max(8_000);
        let (tx, rx) = mpsc::unbounded_channel::<Vec<i16>>();

        let state = Arc::new(RwLock::new(MicState::Closed));
        let last_frame_ms = Arc::new(AtomicU64::new(0));
        let rms_bits = Arc::new(AtomicU32::new((-120.0f32).to_bits()));
        let running = Arc::new(AtomicBool::new(true));

        let preferred = preferred_device.map(|s| s.trim().to_string());
        let state_bg = Arc::clone(&state);
        let last_frame_bg = Arc::clone(&last_frame_ms);
        let rms_bg = Arc::clone(&rms_bits);
        let running_bg = Arc::clone(&running);

        let _ = std::thread::Builder::new()
            .name("drivesky-audio-capture".into())
            .spawn(move || {
                run_capture_thread(
                    preferred.as_deref(),
                    target_rate,
                    tx,
                    state_bg,
                    last_frame_bg,
                    rms_bg,
                    running_bg,
                );
            });

        let handle = Self {
            state,
            last_frame_ms,
            rms_bits,
            running,
            target_rate,
        };
        (handle, rx)
    }

    pub fn target_sample_rate(&self) -> u32 {
        self.target_rate
    }

    /// Returns the live hardware-truthful `MicState`, automatically marking `stalled: true`
    /// if no audio frames have arrived in the past 1500 ms.
    pub fn mic_state(&self) -> MicState {
        let current = self.state.read().clone();
        match current {
            MicState::Capturing {
                device_name,
                sample_rate,
                ..
            } => {
                let last = self.last_frame_ms.load(Ordering::Relaxed);
                let rms = f32::from_bits(self.rms_bits.load(Ordering::Relaxed));
                let now = now_ms();
                let stalled = last == 0 || now.saturating_sub(last) > MIC_STALL_TIMEOUT_MS;
                MicState::Capturing {
                    device_name,
                    sample_rate,
                    rms_dbfs: rms,
                    last_frame_ms: last,
                    stalled,
                }
            }
            other => other,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    /// Stops capture cleanly and resets state to `MicState::Closed`.
    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        *self.state.write() = MicState::Closed;
    }
}

impl Drop for AudioCaptureHandle {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

fn run_capture_thread(
    preferred_device: Option<&str>,
    target_rate: u32,
    tx: mpsc::UnboundedSender<Vec<i16>>,
    state: Arc<RwLock<MicState>>,
    last_frame_ms: Arc<AtomicU64>,
    rms_bits: Arc<AtomicU32>,
    running: Arc<AtomicBool>,
) {
    let host = cpal::default_host();
    let device = select_input_device(&host, preferred_device);
    let Some(device) = device else {
        *state.write() = MicState::Unavailable {
            reason: "No audio input microphone device detected by OS.".into(),
        };
        running.store(false, Ordering::SeqCst);
        return;
    };

    let device_name = device
        .name()
        .unwrap_or_else(|_| "Default Microphone".to_string());

    let supported = match device.default_input_config() {
        Ok(cfg) => cfg,
        Err(err) => {
            *state.write() = MicState::Error {
                message: format!("Failed to query input config for '{device_name}': {err}"),
            };
            running.store(false, Ordering::SeqCst);
            return;
        }
    };

    let sample_format = supported.sample_format();
    let stream_cfg: StreamConfig = supported.into();
    let src_rate = stream_cfg.sample_rate.0;
    let channels = stream_cfg.channels;

    let started_ms = now_ms();
    last_frame_ms.store(started_ms, Ordering::Relaxed);
    *state.write() = MicState::Capturing {
        device_name: device_name.clone(),
        sample_rate: src_rate,
        rms_dbfs: -120.0,
        last_frame_ms: started_ms,
        stalled: false,
    };

    let err_state = Arc::clone(&state);
    let err_running = Arc::clone(&running);
    let err_fn = move |err: cpal::StreamError| {
        tracing::warn!(error = %err, "Audio capture stream error");
        *err_state.write() = MicState::Error {
            message: format!("Microphone stream error: {err}"),
        };
        err_running.store(false, Ordering::SeqCst);
    };

    let last_frame_cb = Arc::clone(&last_frame_ms);
    let rms_cb = Arc::clone(&rms_bits);
    let tx_cb = tx.clone();

    let stream_res = match sample_format {
        SampleFormat::F32 => device.build_input_stream(
            &stream_cfg,
            move |data: &[f32], _| {
                dispatch_f32_chunk(data, src_rate, channels, target_rate, &last_frame_cb, &rms_cb, &tx_cb);
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            &stream_cfg,
            move |data: &[i16], _| {
                let floats: Vec<f32> = data.iter().map(|&s| (s as f32) / 32768.0).collect();
                dispatch_f32_chunk(&floats, src_rate, channels, target_rate, &last_frame_cb, &rms_cb, &tx_cb);
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            &stream_cfg,
            move |data: &[u16], _| {
                let floats: Vec<f32> = data
                    .iter()
                    .map(|&s| ((s as f32) / 32768.0) - 1.0)
                    .collect();
                dispatch_f32_chunk(&floats, src_rate, channels, target_rate, &last_frame_cb, &rms_cb, &tx_cb);
            },
            err_fn,
            None,
        ),
        other => {
            *state.write() = MicState::Error {
                message: format!("Unsupported microphone sample format: {other:?}"),
            };
            running.store(false, Ordering::SeqCst);
            return;
        }
    };

    let stream = match stream_res {
        Ok(s) => s,
        Err(err) => {
            *state.write() = MicState::Error {
                message: format!("Failed to open microphone stream '{device_name}': {err}"),
            };
            running.store(false, Ordering::SeqCst);
            return;
        }
    };

    if let Err(err) = stream.play() {
        *state.write() = MicState::Error {
            message: format!("Failed to start microphone stream '{device_name}': {err}"),
        };
        running.store(false, Ordering::SeqCst);
        return;
    }

    while running.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }

    drop(stream);
    *state.write() = MicState::Closed;
}

fn dispatch_f32_chunk(
    interleaved: &[f32],
    src_rate: u32,
    channels: u16,
    target_rate: u32,
    last_frame_ms: &AtomicU64,
    rms_bits: &AtomicU32,
    tx: &mpsc::UnboundedSender<Vec<i16>>,
) {
    let mono = resample_to_mono_i16(interleaved, src_rate, channels, target_rate);
    if mono.is_empty() {
        return;
    }
    let rms = rms_dbfs_i16(&mono);
    rms_bits.store(rms.to_bits(), Ordering::Relaxed);
    last_frame_ms.store(now_ms(), Ordering::Relaxed);
    let _ = tx.send(mono);
}

fn select_input_device(host: &cpal::Host, preferred: Option<&str>) -> Option<cpal::Device> {
    if let Some(pref) = preferred.filter(|p| !p.trim().is_empty()) {
        let lower = pref.to_ascii_lowercase();
        if let Ok(devices) = host.input_devices() {
            for dev in devices {
                if let Ok(name) = dev.name() {
                    if name.eq_ignore_ascii_case(pref) || name.to_ascii_lowercase().contains(&lower)
                    {
                        return Some(dev);
                    }
                }
            }
        }
    }
    host.default_input_device()
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
