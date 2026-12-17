//! Pure-Rust DSP adaptive Energy Voice Activity Detection (`EnergyVAD`) with
//! steady-hum Noise Escape (fixing Opensky #161), speech presence probe (`heard_speech`),
//! and `EarlyTranscriber` state machine for speculative PTT transcription.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::resampler::rms_dbfs_i16;

/// Configuration for [`EnergyVAD`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VadConfig {
    pub sample_rate: u32,
    pub margin_db: f32,
    pub min_db: f32,
    pub start_ms: u64,
    pub hangover_ms: u64,
    pub max_utterance_s: f32,
    pub pre_roll_ms: u64,
    /// Duration of steady-envelope hum (fan/AC) that triggers Noise Escape (fixes Opensky #161).
    pub noise_escape_ms: u64,
    /// Maximum dB deviation from the running steady-hum anchor considered "steady noise".
    pub noise_escape_tolerance_db: f32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16_000,
            margin_db: 12.0,
            min_db: -45.0,
            start_ms: 90,
            hangover_ms: 500,
            max_utterance_s: 20.0,
            pre_roll_ms: 240,
            noise_escape_ms: 750,
            noise_escape_tolerance_db: 2.0,
        }
    }
}

/// Output event emitted by [`EnergyVAD::process_frame`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VadEvent {
    Silence,
    SpeechStart,
    SpeechOngoing,
    UtteranceReady(Vec<i16>),
    /// Steady ambient hum (fan/AC) triggered automatic Noise Escape so voice never gets stuck.
    NoiseEscaped,
}

/// Adaptive pure-Rust DSP energy VAD with EMA noise floor (`0.95 / 0.05`),
/// pre-roll ring buffer, and 750ms steady-noise escape.
#[derive(Debug, Clone)]
pub struct EnergyVAD {
    config: VadConfig,
    noise_floor_db: f32,
    in_speech: bool,
    speech_onset_ms: u64,
    silence_hangover_ms: u64,
    pre_roll: VecDeque<i16>,
    pre_roll_cap: usize,
    utterance: Vec<i16>,
    max_utterance_samples: usize,
    // Steady-hum noise escape tracker
    steady_anchor_db: Option<f32>,
    steady_duration_ms: u64,
}

impl Default for EnergyVAD {
    fn default() -> Self {
        Self::new(VadConfig::default())
    }
}

impl EnergyVAD {
    pub fn new(config: VadConfig) -> Self {
        let rate = config.sample_rate.max(8000);
        let pre_roll_cap = ((rate as u64 * config.pre_roll_ms) / 1000).max(160) as usize;
        let max_utterance_samples = ((rate as f32) * config.max_utterance_s.max(1.0)) as usize;
        Self {
            config,
            noise_floor_db: -65.0,
            in_speech: false,
            speech_onset_ms: 0,
            silence_hangover_ms: 0,
            pre_roll: VecDeque::with_capacity(pre_roll_cap),
            pre_roll_cap,
            utterance: Vec::new(),
            max_utterance_samples,
            steady_anchor_db: None,
            steady_duration_ms: 0,
        }
    }

    pub fn config(&self) -> VadConfig {
        self.config
    }

    pub fn noise_floor_db(&self) -> f32 {
        self.noise_floor_db
    }

    pub fn threshold_db(&self) -> f32 {
        (self.noise_floor_db + self.config.margin_db).max(self.config.min_db)
    }

    pub fn is_speaking(&self) -> bool {
        self.in_speech
    }

    pub fn reset(&mut self) {
        self.in_speech = false;
        self.speech_onset_ms = 0;
        self.silence_hangover_ms = 0;
        self.pre_roll.clear();
        self.utterance.clear();
        self.steady_anchor_db = None;
        self.steady_duration_ms = 0;
    }

    /// Processes a chunk of mono PCM16 samples (typically 20ms–30ms).
    pub fn process_frame(&mut self, frame: &[i16]) -> VadEvent {
        if frame.is_empty() {
            return VadEvent::Silence;
        }
        let rate = self.config.sample_rate.max(8000) as u64;
        let frame_ms = ((frame.len() as u64) * 1000 / rate).max(1);
        let db = rms_dbfs_i16(frame);
        let threshold = self.threshold_db();
        let is_above = db >= threshold;

        if !self.in_speech {
            self.push_pre_roll(frame);
            if is_above {
                self.speech_onset_ms = self.speech_onset_ms.saturating_add(frame_ms);
                if self.speech_onset_ms >= self.config.start_ms {
                    self.in_speech = true;
                    self.silence_hangover_ms = 0;
                    self.utterance.clear();
                    self.utterance.extend(self.pre_roll.iter().copied());
                    self.pre_roll.clear();
                    self.steady_anchor_db = Some(db);
                    self.steady_duration_ms = frame_ms;
                    return VadEvent::SpeechStart;
                }
            } else {
                self.speech_onset_ms = 0;
                // Update adaptive EMA noise floor (0.95 / 0.05) only on non-speech frames.
                self.noise_floor_db = (0.95 * self.noise_floor_db + 0.05 * db).clamp(-90.0, -25.0);
            }
            return VadEvent::Silence;
        }

        // Currently in speech state.
        self.utterance.extend_from_slice(frame);

        // Steady-hum Noise Escape (fixes Opensky #161):
        // Real human speech modulates rapidly in energy (>2 dB across 750ms);
        // steady fan/AC hum stays flat within `noise_escape_tolerance_db`.
        if is_above {
            self.silence_hangover_ms = 0;
            if let Some(anchor) = self.steady_anchor_db {
                if (db - anchor).abs() <= self.config.noise_escape_tolerance_db {
                    self.steady_duration_ms = self.steady_duration_ms.saturating_add(frame_ms);
                    // Smooth anchor slightly to follow slow thermal drift.
                    self.steady_anchor_db = Some(0.9 * anchor + 0.1 * db);
                    if self.steady_duration_ms >= self.config.noise_escape_ms {
                        // Re-anchor noise floor to the ambient hum and escape stuck listening state!
                        self.noise_floor_db = db.clamp(-85.0, -20.0);
                        self.reset();
                        return VadEvent::NoiseEscaped;
                    }
                } else {
                    self.steady_anchor_db = Some(db);
                    self.steady_duration_ms = frame_ms;
                }
            } else {
                self.steady_anchor_db = Some(db);
                self.steady_duration_ms = frame_ms;
            }
        } else {
            self.steady_anchor_db = None;
            self.steady_duration_ms = 0;
            self.silence_hangover_ms = self.silence_hangover_ms.saturating_add(frame_ms);
            if self.silence_hangover_ms >= self.config.hangover_ms {
                let completed = std::mem::take(&mut self.utterance);
                self.reset();
                return VadEvent::UtteranceReady(completed);
            }
        }

        if self.utterance.len() >= self.max_utterance_samples {
            let completed = std::mem::take(&mut self.utterance);
            self.reset();
            return VadEvent::UtteranceReady(completed);
        }

        VadEvent::SpeechOngoing
    }

    /// Flushes any in-progress utterance (e.g. when Push-to-Talk key is released).
    pub fn flush(&mut self) -> Option<Vec<i16>> {
        if self.utterance.is_empty() {
            self.reset();
            return None;
        }
        let data = std::mem::take(&mut self.utterance);
        self.reset();
        Some(data)
    }

    fn push_pre_roll(&mut self, frame: &[i16]) {
        for &s in frame {
            if self.pre_roll.len() >= self.pre_roll_cap {
                self.pre_roll.pop_front();
            }
            self.pre_roll.push_back(s);
        }
    }
}

/// Checks whether `samples` contain audible speech in any 30ms window above `-55.0 dBFS`.
pub fn heard_speech(samples: &[i16], rate: u32) -> bool {
    if samples.is_empty() || rate == 0 {
        return false;
    }
    let window_len = ((rate as usize) * 30 / 1000).max(1);
    for chunk in samples.chunks(window_len) {
        if rms_dbfs_i16(chunk) > -55.0 {
            return true;
        }
    }
    false
}

/// State of speculative early transcription during Push-to-Talk trailing pauses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EarlyTranscriptState {
    Idle,
    Collecting,
    SpeculativeReady { sample_count: usize, generation: u64 },
    Committed { sample_count: usize, generation: u64 },
}

/// Speculative Push-to-Talk transcription state machine.
///
/// While PTT is held, detects trailing silence pauses (`pause_trigger_ms`, default 380ms)
/// after speech and signals that a speculative STT pass can start before key release,
/// invalidating the speculative result via monotonic `generation` if the user speaks again.
#[derive(Debug, Clone)]
pub struct EarlyTranscriber {
    sample_rate: u32,
    pause_trigger_ms: u64,
    min_speech_ms: u64,
    speech_ms: u64,
    trailing_silence_ms: u64,
    speculative_triggered: bool,
    generation: u64,
    buffer: Vec<i16>,
    speculative_text: Option<(u64, String)>,
}

impl Default for EarlyTranscriber {
    fn default() -> Self {
        Self::new(16_000, 380, 250)
    }
}

impl EarlyTranscriber {
    pub fn new(sample_rate: u32, pause_trigger_ms: u64, min_speech_ms: u64) -> Self {
        Self {
            sample_rate: sample_rate.max(8000),
            pause_trigger_ms,
            min_speech_ms,
            speech_ms: 0,
            trailing_silence_ms: 0,
            speculative_triggered: false,
            generation: 0,
            buffer: Vec::new(),
            speculative_text: None,
        }
    }

    pub fn reset(&mut self) {
        self.speech_ms = 0;
        self.trailing_silence_ms = 0;
        self.speculative_triggered = false;
        self.generation = self.generation.wrapping_add(1);
        self.buffer.clear();
        self.speculative_text = None;
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Feeds a PTT audio chunk and returns whether a speculative STT pass should launch.
    pub fn push_chunk(&mut self, frame: &[i16]) -> EarlyTranscriptState {
        if frame.is_empty() {
            return EarlyTranscriptState::Idle;
        }
        let frame_ms = ((frame.len() as u64) * 1000 / (self.sample_rate as u64)).max(1);
        self.buffer.extend_from_slice(frame);

        if rms_dbfs_i16(frame) > -50.0 {
            self.speech_ms = self.speech_ms.saturating_add(frame_ms);
            self.trailing_silence_ms = 0;
            if self.speculative_triggered {
                // User resumed speaking — invalidate previous speculative result!
                self.speculative_triggered = false;
                self.generation = self.generation.wrapping_add(1);
                self.speculative_text = None;
            }
            EarlyTranscriptState::Collecting
        } else {
            self.trailing_silence_ms = self.trailing_silence_ms.saturating_add(frame_ms);
            if !self.speculative_triggered
                && self.speech_ms >= self.min_speech_ms
                && self.trailing_silence_ms >= self.pause_trigger_ms
            {
                self.speculative_triggered = true;
                self.generation = self.generation.wrapping_add(1);
                return EarlyTranscriptState::SpeculativeReady {
                    sample_count: self.buffer.len(),
                    generation: self.generation,
                };
            }
            if self.buffer.is_empty() {
                EarlyTranscriptState::Idle
            } else {
                EarlyTranscriptState::Collecting
            }
        }
    }

    /// Returns a snapshot of accumulated audio for speculative STT.
    pub fn snapshot_audio(&self) -> Vec<i16> {
        self.buffer.clone()
    }

    /// Records the speculative transcript if its `generation` is still current.
    pub fn store_speculative_result(&mut self, generation: u64, text: String) -> bool {
        if generation == self.generation && self.speculative_triggered {
            self.speculative_text = Some((generation, text));
            true
        } else {
            false
        }
    }

    /// Called on PTT release: returns either the already-valid speculative transcript (zero extra wait!)
    /// or the full audio buffer for final transcription.
    pub fn finish(&mut self) -> Result<String, Vec<i16>> {
        if let Some((gen_id, text)) = self.speculative_text.take() {
            if gen_id == self.generation && self.speculative_triggered && !text.trim().is_empty() {
                self.reset();
                return Ok(text);
            }
        }
        let audio = std::mem::take(&mut self.buffer);
        self.reset();
        Err(audio)
    }
}

/// Monotonic voice session generation guard (fixes Opensky #202).
///
/// Prevents a delayed transcription error or stale timeout from an earlier utterance
/// from overwriting a newer retry or active listening session.
#[derive(Debug, Default)]
pub struct VoiceSessionGuard {
    current: std::sync::atomic::AtomicU64,
}

impl VoiceSessionGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a new voice session/retry and returns its monotonic generation ID.
    pub fn begin_session(&self) -> u64 {
        self.current
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1
    }

    pub fn current(&self) -> u64 {
        self.current.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Returns `true` ONLY if `session_gen` matches the latest active session.
    pub fn is_current(&self, session_gen: u64) -> bool {
        session_gen != 0 && self.current() == session_gen
    }
}
