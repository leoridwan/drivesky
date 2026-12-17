//! Arbitrary sample-rate & multi-channel -> mono PCM16LE resampler and WAV encoder.
//!
//! Fixes Freefall #1207: cleanly handles 44.1kHz, 48kHz, 96kHz, stereo, and discrete
//! multi-channel audio interfaces without producing zeroed or diluted buffers.

use std::io::Cursor;

use anyhow::{Context, Result, bail};

/// Resamples interleaved `f32` audio (`[-1.0, 1.0]`) from arbitrary `src_rate` and `channels`
/// into mono `i16` PCM at `dst_rate` (typically 16000 Hz or 24000 Hz).
pub fn resample_to_mono_i16(
    samples: &[f32],
    src_rate: u32,
    channels: u16,
    dst_rate: u32,
) -> Vec<i16> {
    if samples.is_empty() || src_rate == 0 || dst_rate == 0 || channels == 0 {
        return Vec::new();
    }

    let ch = channels as usize;
    let frame_count = samples.len() / ch;
    if frame_count == 0 {
        return Vec::new();
    }

    // Step 1: Extract or downmix active channels into a clean mono f32 buffer.
    let mono = downmix_active_mono(&samples[..frame_count * ch], ch);
    if mono.is_empty() {
        return Vec::new();
    }

    // Step 2: Resample from src_rate -> dst_rate.
    if src_rate == dst_rate {
        return mono.into_iter().map(f32_to_i16).collect();
    }

    let ratio = (src_rate as f64) / (dst_rate as f64);
    let out_len = (((mono.len() as f64) / ratio).round() as usize).max(1);
    let mut out = Vec::with_capacity(out_len);

    if ratio > 1.5 {
        // Downsampling: box-average over the source window centered on each output sample
        // for basic anti-aliasing, blended with linear interpolation.
        let half_win = (ratio * 0.5).max(1.0);
        for i in 0..out_len {
            let center = (i as f64 + 0.5) * ratio - 0.5;
            let start = ((center - half_win).floor() as isize).max(0) as usize;
            let end = ((center + half_win).ceil() as usize).min(mono.len());
            if start < end {
                let mut sum = 0.0f64;
                for &v in &mono[start..end] {
                    sum += v as f64;
                }
                let avg = (sum / ((end - start) as f64)) as f32;
                out.push(f32_to_i16(avg));
            } else {
                let idx = (center.round() as isize).clamp(0, (mono.len() - 1) as isize) as usize;
                out.push(f32_to_i16(mono[idx]));
            }
        }
    } else {
        // Upsampling or mild rate change: linear interpolation.
        let last_idx = mono.len() - 1;
        for i in 0..out_len {
            let pos = (i as f64) * ratio;
            let idx0 = (pos.floor() as usize).min(last_idx);
            let idx1 = (idx0 + 1).min(last_idx);
            let frac = (pos - (idx0 as f64)) as f32;
            let val = mono[idx0] * (1.0 - frac) + mono[idx1] * frac;
            out.push(f32_to_i16(val));
        }
    }

    out
}

/// Downmixes interleaved multi-channel audio to mono while avoiding amplitude collapse on
/// discrete multi-channel devices where only 1 or 2 channels carry microphone signal.
fn downmix_active_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    let frames = interleaved.len() / channels;
    if channels == 1 {
        return interleaved.to_vec();
    }

    // Compute per-channel energy to detect silent channels (e.g. mono XLR on ch1 of an 8-ch interface).
    let mut energies = vec![0.0f64; channels];
    for frame in interleaved.chunks_exact(channels) {
        for (c, &s) in frame.iter().enumerate() {
            let v = s as f64;
            energies[c] += v * v;
        }
    }

    let max_energy = energies
        .iter()
        .copied()
        .fold(0.0f64, f64::max);

    if max_energy <= 1e-12 {
        return vec![0.0; frames];
    }

    // Active channels are those within 26 dB (~0.0025 energy ratio) of the loudest channel.
    let threshold = max_energy * 0.0025;
    let active_channels: Vec<usize> = energies
        .iter()
        .enumerate()
        .filter_map(|(idx, &e)| (e >= threshold).then_some(idx))
        .collect();

    let mut mono = Vec::with_capacity(frames);
    if active_channels.len() == 1 {
        let ch_idx = active_channels[0];
        for frame in interleaved.chunks_exact(channels) {
            mono.push(frame[ch_idx]);
        }
    } else if !active_channels.is_empty() {
        let inv = 1.0 / (active_channels.len() as f32);
        for frame in interleaved.chunks_exact(channels) {
            let mut sum = 0.0f32;
            for &c in &active_channels {
                sum += frame[c];
            }
            mono.push(sum * inv);
        }
    } else {
        let inv = 1.0 / (channels as f32);
        for frame in interleaved.chunks_exact(channels) {
            let sum: f32 = frame.iter().copied().sum();
            mono.push(sum * inv);
        }
    }
    mono
}

#[inline]
fn f32_to_i16(sample: f32) -> i16 {
    let clamped = if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (clamped * (i16::MAX as f32)).round() as i16
}

/// Encodes mono PCM16LE samples into an in-memory RIFF WAV byte buffer using `hound`.
pub fn encode_wav_pcm16(samples: &[i16], sample_rate: u32) -> Result<Vec<u8>> {
    if sample_rate == 0 {
        bail!("WAV sample_rate cannot be zero");
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::with_capacity(44 + samples.len() * 2));
    {
        let mut writer =
            hound::WavWriter::new(&mut cursor, spec).context("failed to initialize WAV writer")?;
        for &s in samples {
            writer
                .write_sample(s)
                .context("failed to write PCM16 sample to WAV")?;
        }
        writer.finalize().context("failed to finalize WAV buffer")?;
    }
    Ok(cursor.into_inner())
}

/// Computes root-mean-square loudness in dBFS (`-120.0..=0.0`) for mono `i16` samples.
pub fn rms_dbfs_i16(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return -120.0;
    }
    let mut sum_sq = 0.0f64;
    for &s in samples {
        let norm = (s as f64) / 32768.0;
        sum_sq += norm * norm;
    }
    let rms = (sum_sq / (samples.len() as f64)).sqrt();
    if rms <= 1e-6 {
        -120.0
    } else {
        (20.0 * rms.log10()).clamp(-120.0, 0.0) as f32
    }
}

/// Resamples mono `i16` PCM from `src_rate` to `dst_rate` (e.g. 24000 Hz -> 16000 Hz for Whisper).
pub fn resample_i16_mono(samples: &[i16], src_rate: u32, dst_rate: u32) -> Vec<i16> {
    if samples.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return samples.to_vec();
    }
    let floats: Vec<f32> = samples.iter().map(|&s| (s as f32) / 32768.0).collect();
    resample_to_mono_i16(&floats, src_rate, 1, dst_rate)
}

/// Computes root-mean-square loudness in dBFS (`-120.0..=0.0`) for `f32` samples.
pub fn rms_dbfs_f32(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return -120.0;
    }
    let mut sum_sq = 0.0f64;
    for &s in samples {
        let v = if s.is_finite() { s as f64 } else { 0.0 };
        sum_sq += v * v;
    }
    let rms = (sum_sq / (samples.len() as f64)).sqrt();
    if rms <= 1e-6 {
        -120.0
    } else {
        (20.0 * rms.log10()).clamp(-120.0, 0.0) as f32
    }
}
