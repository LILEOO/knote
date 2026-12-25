use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{CoreError, CoreResult};

/// Maximum duration of a single ASR chunk: 15 minutes.
pub const MAX_CHUNK_SEC: u32 = 15 * 60;
/// Hard upper bound for a single ASR chunk payload: strictly under 20 MB.
pub const MAX_CHUNK_BYTES: usize = 20 * 1024 * 1024;
/// Default per-provider chunk byte cap leaving room for framing/headers.
pub const DEFAULT_MAX_CHUNK_BYTES: usize = 19 * 1024 * 1024;
const WAV_HEADER_LEN: usize = 44;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeakerTrack {
    Me,
    Other,
}

impl SpeakerTrack {
    pub fn label(self) -> &'static str {
        match self {
            SpeakerTrack::Me => "我",
            SpeakerTrack::Other => "对方",
        }
    }

    fn sort_rank(self) -> u8 {
        match self {
            SpeakerTrack::Me => 0,
            SpeakerTrack::Other => 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioChunk {
    pub index: usize,
    pub track: SpeakerTrack,
    pub speaker_label: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub sample_rate: u32,
    #[serde(skip)]
    pub wav_bytes: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranscriptSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub track: SpeakerTrack,
    pub speaker_label: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy)]
pub struct SlicerConfig {
    pub max_chunk_sec: u32,
    pub max_bytes: usize,
    pub frame_ms: u32,
    pub silence_rms_threshold: f64,
    pub min_silence_ms: u32,
    pub min_speech_ms: u32,
}

impl Default for SlicerConfig {
    fn default() -> Self {
        Self {
            max_chunk_sec: MAX_CHUNK_SEC,
            max_bytes: MAX_CHUNK_BYTES,
            frame_ms: 20,
            silence_rms_threshold: 0.01,
            min_silence_ms: 350,
            min_speech_ms: 120,
        }
    }
}

struct TempWavGuard(PathBuf);

impl Drop for TempWavGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[derive(Debug)]
struct PcmAudio {
    sample_rate: u32,
    channels: Vec<Vec<i16>>,
}

pub struct AudioSlicer;

impl AudioSlicer {
    /// Slices a mono or dual-track stereo audio file by silence on each channel independently.
    /// Left channel (`ch 0`) maps to `SpeakerTrack::Me` (`"我"`), right channel (`ch 1`) maps to
    /// `SpeakerTrack::Other` (`"对方"`). Every returned chunk is `<= 15 min` and strictly `< max_bytes`
    /// (and strictly `< 20 MB`).
    pub fn slice_stereo_by_silence(
        audio_path: &Path,
        max_chunk_sec: u32,
        max_bytes: usize,
    ) -> CoreResult<Vec<AudioChunk>> {
        let config = SlicerConfig {
            max_chunk_sec,
            max_bytes,
            ..SlicerConfig::default()
        };
        Self::slice_stereo_by_silence_with_config(audio_path, &config)
    }

    pub fn slice_stereo_by_silence_with_config(
        audio_path: &Path,
        config: &SlicerConfig,
    ) -> CoreResult<Vec<AudioChunk>> {
        if config.max_chunk_sec == 0 {
            return Err(CoreError::InvalidInput(
                "max_chunk_sec must be greater than 0".into(),
            ));
        }
        if config.max_bytes <= WAV_HEADER_LEN + 2 {
            return Err(CoreError::InvalidInput(format!(
                "max_bytes must exceed WAV header size ({} bytes)",
                WAV_HEADER_LEN + 2
            )));
        }

        if !audio_path.exists() {
            return Err(CoreError::NotFound(format!(
                "audio file not found: {}",
                audio_path.display()
            )));
        }
        let metadata = fs::metadata(audio_path)?;
        if metadata.len() == 0 {
            return Err(CoreError::InvalidInput(format!(
                "audio file is empty (0 bytes): {}",
                audio_path.display()
            )));
        }

        let effective_max_sec = config.max_chunk_sec.min(MAX_CHUNK_SEC);
        let effective_max_bytes = config.max_bytes.min(MAX_CHUNK_BYTES);
        let max_frames_by_bytes = (effective_max_bytes.saturating_sub(WAV_HEADER_LEN + 1)) / 2;
        if max_frames_by_bytes == 0 {
            return Err(CoreError::InvalidInput(
                "max_bytes is too small to hold a single PCM frame".into(),
            ));
        }

        let pcm = load_pcm_audio(audio_path)?;
        let max_frames_by_duration = (u64::from(effective_max_sec))
            .checked_mul(u64::from(pcm.sample_rate))
            .ok_or_else(|| CoreError::InvalidInput("sample rate overflow".into()))?
            as usize;
        let max_frames_per_chunk = max_frames_by_duration.min(max_frames_by_bytes).max(1);

        let mut chunks = Vec::new();
        let tracks: &[(usize, SpeakerTrack)] = if pcm.channels.len() >= 2 {
            &[(0, SpeakerTrack::Me), (1, SpeakerTrack::Other)]
        } else {
            &[(0, SpeakerTrack::Me)]
        };

        for &(ch_idx, track) in tracks {
            let samples = &pcm.channels[ch_idx];
            let segments = detect_speech_segments(samples, pcm.sample_rate, config);
            for (seg_start, seg_end) in segments {
                let splits = split_oversized_segment(
                    samples,
                    seg_start,
                    seg_end,
                    pcm.sample_rate,
                    max_frames_per_chunk,
                    config,
                );
                for (s, e) in splits {
                    let start_ms = frame_to_ms(s, pcm.sample_rate);
                    let end_ms = frame_to_ms(e, pcm.sample_rate);
                    let wav_bytes = encode_mono_wav(&samples[s..e], pcm.sample_rate)?;
                    if wav_bytes.len() >= effective_max_bytes {
                        return Err(CoreError::Internal(format!(
                            "encoded chunk exceeded byte limit ({} >= {})",
                            wav_bytes.len(),
                            effective_max_bytes
                        )));
                    }
                    chunks.push(AudioChunk {
                        index: 0,
                        track,
                        speaker_label: track.label().to_string(),
                        start_ms,
                        end_ms,
                        sample_rate: pcm.sample_rate,
                        wav_bytes,
                        source_path: Some(audio_path.to_path_buf()),
                    });
                }
            }
        }

        chunks.sort_by_key(|c| (c.start_ms, c.track.sort_rank(), c.end_ms));
        for (idx, chunk) in chunks.iter_mut().enumerate() {
            chunk.index = idx;
        }
        Ok(chunks)
    }
}

fn frame_to_ms(frame: usize, sample_rate: u32) -> u64 {
    (frame as u64).saturating_mul(1000) / u64::from(sample_rate.max(1))
}

fn is_riff_wave(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

fn load_pcm_audio(audio_path: &Path) -> CoreResult<PcmAudio> {
    let raw = fs::read(audio_path)?;
    if raw.is_empty() {
        return Err(CoreError::InvalidInput("audio file is empty (0 bytes)".into()));
    }
    if is_riff_wave(&raw) {
        return parse_wav_pcm(&raw);
    }

    #[cfg(target_os = "macos")]
    {
        let tmp_path = std::env::temp_dir().join(format!("knote-pcm-{}.wav", Uuid::new_v4()));
        let guard = TempWavGuard(tmp_path.clone());
        let output = std::process::Command::new("/usr/bin/afconvert")
            .args(["-f", "WAVE", "-d", "LEI16@16000"])
            .arg(audio_path)
            .arg(&guard.0)
            .output()
            .map_err(|e| CoreError::Internal(format!("failed to invoke afconvert: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(CoreError::InvalidInput(format!(
                "afconvert failed to decode '{}': {}",
                audio_path.display(),
                stderr.trim()
            )));
        }
        let wav_bytes = fs::read(&guard.0)?;
        parse_wav_pcm(&wav_bytes)
    }

    #[cfg(not(target_os = "macos"))]
    {
        Err(CoreError::InvalidInput(
            "non-WAV audio decoding requires macOS afconvert".into(),
        ))
    }
}

fn parse_wav_pcm(bytes: &[u8]) -> CoreResult<PcmAudio> {
    if !is_riff_wave(bytes) {
        return Err(CoreError::InvalidInput("invalid RIFF/WAVE header".into()));
    }

    let mut offset = 12usize;
    let mut audio_format: Option<u16> = None;
    let mut num_channels: Option<u16> = None;
    let mut sample_rate: Option<u32> = None;
    let mut bits_per_sample: Option<u16> = None;
    let mut data_slice: Option<&[u8]> = None;

    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let data_start = offset + 8;
        let data_end = data_start
            .checked_add(chunk_size)
            .ok_or_else(|| CoreError::InvalidInput("WAV chunk size overflow".into()))?;
        if data_end > bytes.len() {
            return Err(CoreError::InvalidInput("truncated WAV chunk".into()));
        }
        let payload = &bytes[data_start..data_end];

        if chunk_id == b"fmt " {
            if payload.len() < 16 {
                return Err(CoreError::InvalidInput("WAV fmt chunk too short".into()));
            }
            let mut fmt = u16::from_le_bytes([payload[0], payload[1]]);
            let channels = u16::from_le_bytes([payload[2], payload[3]]);
            let rate = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
            let bits = u16::from_le_bytes([payload[14], payload[15]]);
            if fmt == 0xFFFE && payload.len() >= 26 {
                // WAVE_FORMAT_EXTENSIBLE SubFormat GUID starts at byte 24.
                fmt = u16::from_le_bytes([payload[24], payload[25]]);
            }
            audio_format = Some(fmt);
            num_channels = Some(channels);
            sample_rate = Some(rate);
            bits_per_sample = Some(bits);
        } else if chunk_id == b"data" {
            data_slice = Some(payload);
        }

        // RIFF chunks are word-aligned (padded to even byte boundary).
        let pad = chunk_size & 1;
        offset = data_end.saturating_add(pad);
    }

    let fmt = audio_format.ok_or_else(|| CoreError::InvalidInput("WAV missing fmt chunk".into()))?;
    let ch_count = num_channels.unwrap_or(0) as usize;
    let rate = sample_rate.unwrap_or(0);
    let bits = bits_per_sample.unwrap_or(0);
    let data = data_slice.ok_or_else(|| CoreError::InvalidInput("WAV missing data chunk".into()))?;

    if ch_count == 0 || rate == 0 {
        return Err(CoreError::InvalidInput(
            "WAV has invalid channel count or sample rate".into(),
        ));
    }
    if data.is_empty() {
        return Err(CoreError::InvalidInput(
            "WAV data chunk contains no audio frames".into(),
        ));
    }

    let bytes_per_sample = match (fmt, bits) {
        (1, 16) => 2usize,
        (3, 32) => 4usize,
        _ => {
            return Err(CoreError::InvalidInput(format!(
                "unsupported WAV format (format={fmt}, bits={bits}); expected 16-bit PCM or 32-bit float"
            )));
        }
    };
    let frame_size = ch_count
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CoreError::InvalidInput("WAV frame size overflow".into()))?;
    let total_frames = data.len() / frame_size;
    if total_frames == 0 {
        return Err(CoreError::InvalidInput(
            "WAV data chunk contains no complete frames".into(),
        ));
    }

    let keep_channels = ch_count.min(2);
    let mut channels = vec![Vec::with_capacity(total_frames); keep_channels];
    for frame_idx in 0..total_frames {
        let base = frame_idx * frame_size;
        for (ch, channel_buf) in channels.iter_mut().enumerate().take(keep_channels) {
            let pos = base + ch * bytes_per_sample;
            let sample = if fmt == 1 {
                i16::from_le_bytes([data[pos], data[pos + 1]])
            } else {
                let f = f32::from_le_bytes([
                    data[pos],
                    data[pos + 1],
                    data[pos + 2],
                    data[pos + 3],
                ]);
                (f.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
            };
            channel_buf.push(sample);
        }
    }

    Ok(PcmAudio {
        sample_rate: rate,
        channels,
    })
}

fn rms_i16(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let scale = f64::from(i16::MAX);
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let n = f64::from(s) / scale;
            n * n
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt()
}

fn detect_speech_segments(
    samples: &[i16],
    sample_rate: u32,
    config: &SlicerConfig,
) -> Vec<(usize, usize)> {
    if samples.is_empty() {
        return Vec::new();
    }
    let window_frames = ((u64::from(sample_rate) * u64::from(config.frame_ms.max(1))) / 1000)
        .max(1) as usize;
    let min_silence_frames = ((u64::from(sample_rate) * u64::from(config.min_silence_ms)) / 1000)
        as usize;
    let min_speech_frames = ((u64::from(sample_rate) * u64::from(config.min_speech_ms)) / 1000)
        .max(1) as usize;

    let mut segments = Vec::new();
    let mut active_start: Option<usize> = None;
    let mut last_active_end: usize = 0;
    let mut silence_frames: usize = 0;

    let mut pos = 0usize;
    while pos < samples.len() {
        let end = (pos + window_frames).min(samples.len());
        let rms = rms_i16(&samples[pos..end]);
        let is_speech = rms >= config.silence_rms_threshold;

        if is_speech {
            if active_start.is_none() {
                active_start = Some(pos);
            }
            last_active_end = end;
            silence_frames = 0;
        } else if let Some(start) = active_start {
            silence_frames = silence_frames.saturating_add(end - pos);
            if silence_frames >= min_silence_frames {
                if last_active_end.saturating_sub(start) >= min_speech_frames {
                    segments.push((start, last_active_end));
                }
                active_start = None;
                silence_frames = 0;
            }
        }

        pos = end;
    }

    if let Some(start) = active_start {
        if last_active_end.saturating_sub(start) >= min_speech_frames {
            segments.push((start, last_active_end));
        }
    }

    segments
}

fn split_oversized_segment(
    samples: &[i16],
    seg_start: usize,
    seg_end: usize,
    sample_rate: u32,
    max_frames_per_chunk: usize,
    config: &SlicerConfig,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let window_frames = ((u64::from(sample_rate) * u64::from(config.frame_ms.max(1))) / 1000)
        .max(1) as usize;
    let mut cursor = seg_start;

    while cursor < seg_end {
        let remaining = seg_end - cursor;
        if remaining <= max_frames_per_chunk {
            out.push((cursor, seg_end));
            break;
        }

        let hard_cut = cursor + max_frames_per_chunk;
        let search_start = cursor + (max_frames_per_chunk * 4) / 5;
        let mut best_cut = hard_cut;
        let mut best_rms = f64::MAX;

        // If a quiet valley exists in the final 20%, split cleanly on that valley.
        let mut win_start = search_start;
        while win_start + window_frames <= hard_cut {
            let rms = rms_i16(&samples[win_start..win_start + window_frames]);
            if rms < config.silence_rms_threshold && rms < best_rms {
                best_rms = rms;
                best_cut = win_start + window_frames / 2;
            }
            win_start += window_frames;
        }

        if best_cut <= cursor {
            best_cut = hard_cut;
        }
        out.push((cursor, best_cut));
        cursor = best_cut;
    }

    out
}

pub fn encode_mono_wav(samples: &[i16], sample_rate: u32) -> CoreResult<Vec<u8>> {
    let data_len = samples
        .len()
        .checked_mul(2)
        .ok_or_else(|| CoreError::InvalidInput("WAV chunk data size overflow".into()))?;
    let data_len_u32 = u32::try_from(data_len)
        .map_err(|_| CoreError::InvalidInput("WAV chunk exceeds u32 RIFF limit".into()))?;
    let riff_size = 36u32
        .checked_add(data_len_u32)
        .ok_or_else(|| CoreError::InvalidInput("WAV RIFF size overflow".into()))?;

    let num_channels: u16 = 1;
    let bits_per_sample: u16 = 16;
    let block_align = num_channels * (bits_per_sample / 8);
    let byte_rate = sample_rate.saturating_mul(u32::from(block_align));

    let mut out = Vec::with_capacity(WAV_HEADER_LEN + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&num_channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len_u32.to_le_bytes());
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(out)
}

pub struct TranscriptMerger;

impl TranscriptMerger {
    /// Chronologically sorts segments, omits blank entries, and renders Knote Markdown
    /// with `audio: ./xxx.m4a` frontmatter, `[mm:ss]` / `[hh:mm:ss]` timestamps,
    /// and `**我**` / `**对方**` speaker labels.
    pub fn merge_and_format(mut segments: Vec<TranscriptSegment>, audio_rel_path: &str) -> String {
        segments.retain(|seg| !seg.text.trim().is_empty());
        segments.sort_by_key(|seg| (seg.start_ms, seg.end_ms, seg.track.sort_rank()));

        let audio_value = format_yaml_scalar(audio_rel_path);
        let mut out = String::new();
        out.push_str("---\n");
        out.push_str(&format!("audio: {audio_value}\n"));
        out.push_str("---\n");

        if !segments.is_empty() {
            out.push('\n');
            for (idx, seg) in segments.iter().enumerate() {
                if idx > 0 {
                    out.push_str("\n\n");
                }
                let ts = format_timestamp(seg.start_ms);
                let label = if seg.speaker_label.trim().is_empty() {
                    seg.track.label()
                } else {
                    seg.speaker_label.trim()
                };
                out.push_str(&format!("[{ts}] **{label}**：{}", seg.text.trim()));
            }
            out.push('\n');
        }
        out
    }
}

pub fn format_timestamp(ms: u64) -> String {
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

fn format_yaml_scalar(value: &str) -> String {
    let trimmed = value.trim();
    let needs_quote = trimmed.is_empty()
        || trimmed.contains(':')
        || trimmed.contains('#')
        || trimmed.contains('\n')
        || trimmed.starts_with('"')
        || trimmed.starts_with('\'');
    if needs_quote {
        serde_json::to_string(trimmed).unwrap_or_else(|_| format!("\"{trimmed}\""))
    } else {
        trimmed.to_string()
    }
}
