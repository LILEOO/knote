use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use reqwest::multipart::{Form, Part};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::capture::slicer::{
    AudioChunk, AudioSlicer, SpeakerTrack, TranscriptMerger, TranscriptSegment,
    DEFAULT_MAX_CHUNK_BYTES,
};
use crate::error::{CoreError, CoreResult};
use crate::vault::service::GitignoreStatus;

pub const DEFAULT_ASR_TIMEOUT: Duration = Duration::from_secs(60);
/// Conservative raw WAV cap so base64 encoding (+33%) plus prompt JSON stays under Gemini's 20 MB inline limit.
pub const GEMINI_MAX_RAW_CHUNK_BYTES: usize = 14 * 1024 * 1024;
const MAX_ERROR_BODY_CHARS: usize = 512;

pub type AsrFuture<'a, T> = Pin<Box<dyn Future<Output = CoreResult<T>> + Send + 'a>>;

/// BYOK ASR provider trait. Every implementation talks directly with local audio bytes —
/// zero cloud object storage (TOS/OSS) bucket dependency.
pub trait AsrProvider: Send + Sync {
    fn name(&self) -> &'static str;

    /// Maximum raw WAV bytes allowed per chunk before provider-specific encoding overhead.
    fn max_chunk_bytes(&self) -> usize {
        DEFAULT_MAX_CHUNK_BYTES
    }

    fn transcribe_chunk<'a>(
        &'a self,
        chunk: &'a AudioChunk,
        glossary_hints: &'a [String],
    ) -> AsrFuture<'a, Vec<TranscriptSegment>>;
}

/// Replaces any occurrence of sensitive credential strings before returning or persisting errors.
pub fn redact_secret(text: &str, secrets: &[&str]) -> String {
    let mut sanitized = text.to_string();
    for secret in secrets {
        if !secret.is_empty() {
            sanitized = sanitized.replace(secret, "[REDACTED]");
        }
    }
    sanitized
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let truncated: String = text.chars().take(max_chars).collect();
    format!("{truncated}...")
}

fn strip_code_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```json") {
        if let Some(inner) = rest.strip_suffix("```") {
            return inner.trim();
        }
    }
    if let Some(rest) = trimmed.strip_prefix("```") {
        if let Some(inner) = rest.strip_suffix("```") {
            return inner.trim();
        }
    }
    trimmed
}

fn validate_non_empty_secret(label: &str, val: &str) -> CoreResult<()> {
    if val.trim().is_empty() {
        return Err(CoreError::InvalidInput(format!("{label} must not be empty")));
    }
    Ok(())
}

fn sha256_file_stream(path: &Path) -> CoreResult<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

// ---------------------------------------------------------------------------
// 1. Gemini Inline Audio ASR Provider (no TOS/OSS bucket)
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct GeminiAsrProvider {
    api_key: String,
    model: String,
    base_url: String,
    timeout: Duration,
    client: Client,
}

impl GeminiAsrProvider {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: "gemini-2.5-flash".into(),
            base_url: "https://generativelanguage.googleapis.com".into(),
            timeout: DEFAULT_ASR_TIMEOUT,
            client: Client::new(),
        }
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn build_prompt(glossary_hints: &[String]) -> String {
        let mut prompt = String::from(
            "Transcribe this audio verbatim in its spoken language. \
             Return a JSON array of objects with keys start_ms (integer offset from audio start), \
             end_ms (integer offset), and text (string). If there is no speech, return [].",
        );
        let clean_hints: Vec<&str> = glossary_hints
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if !clean_hints.is_empty() {
            prompt.push_str(" Domain glossary terms (prefer these spellings): ");
            prompt.push_str(&clean_hints.join(", "));
            prompt.push('.');
        }
        prompt
    }
}

#[derive(Deserialize)]
struct GeminiRawSegment {
    #[serde(default)]
    start_ms: Option<u64>,
    #[serde(default)]
    end_ms: Option<u64>,
    text: String,
}

impl AsrProvider for GeminiAsrProvider {
    fn name(&self) -> &'static str {
        "gemini"
    }

    fn max_chunk_bytes(&self) -> usize {
        GEMINI_MAX_RAW_CHUNK_BYTES
    }

    fn transcribe_chunk<'a>(
        &'a self,
        chunk: &'a AudioChunk,
        glossary_hints: &'a [String],
    ) -> AsrFuture<'a, Vec<TranscriptSegment>> {
        Box::pin(async move {
            validate_non_empty_secret("gemini api_key", &self.api_key)?;
            if chunk.wav_bytes.len() > GEMINI_MAX_RAW_CHUNK_BYTES {
                return Err(CoreError::InvalidInput(format!(
                    "chunk {} exceeds Gemini raw inline audio limit ({} > {} bytes)",
                    chunk.index,
                    chunk.wav_bytes.len(),
                    GEMINI_MAX_RAW_CHUNK_BYTES
                )));
            }

            let url = format!(
                "{}/v1beta/models/{}:generateContent",
                self.base_url.trim_end_matches('/'),
                self.model.trim()
            );
            let encoded_audio = BASE64_STANDARD.encode(&chunk.wav_bytes);
            let payload = json!({
                "contents": [{
                    "parts": [
                        { "text": Self::build_prompt(glossary_hints) },
                        {
                            "inline_data": {
                                "mime_type": "audio/wav",
                                "data": encoded_audio
                            }
                        }
                    ]
                }],
                "generationConfig": {
                    "responseMimeType": "application/json",
                    "temperature": 0.0
                }
            });

            // Send API key via header instead of query string so URLs/errors never leak it.
            let resp = self
                .client
                .post(&url)
                .header("x-goog-api-key", self.api_key.trim())
                .timeout(self.timeout)
                .json(&payload)
                .send()
                .await
                .map_err(|err| CoreError::Upstream {
                    status: err.status().map(|s| s.as_u16()).unwrap_or(0),
                    message: redact_secret(&err.to_string(), &[&self.api_key]),
                })?;

            let status = resp.status();
            let body_text = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(CoreError::Upstream {
                    status: status.as_u16(),
                    message: truncate_chars(
                        &redact_secret(&body_text, &[&self.api_key]),
                        MAX_ERROR_BODY_CHARS,
                    ),
                });
            }

            let parsed: Value = serde_json::from_str(&body_text).map_err(|err| {
                CoreError::Upstream {
                    status: status.as_u16(),
                    message: format!("invalid Gemini JSON envelope: {err}"),
                }
            })?;
            let text_out = parsed
                .pointer("/candidates/0/content/parts/0/text")
                .and_then(Value::as_str)
                .unwrap_or("");
            let cleaned = strip_code_fences(text_out);
            if cleaned.is_empty() {
                return Ok(Vec::new());
            }

            if let Ok(items) = serde_json::from_str::<Vec<GeminiRawSegment>>(cleaned) {
                let mut segments = Vec::new();
                for item in items {
                    let trimmed = item.text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let rel_start = item.start_ms.unwrap_or(0);
                    let start_ms = chunk.start_ms.saturating_add(rel_start);
                    let end_ms = item
                        .end_ms
                        .map(|e| chunk.start_ms.saturating_add(e))
                        .unwrap_or(chunk.end_ms)
                        .max(start_ms);
                    segments.push(TranscriptSegment {
                        start_ms,
                        end_ms,
                        track: chunk.track,
                        speaker_label: chunk.speaker_label.clone(),
                        text: trimmed.to_string(),
                    });
                }
                return Ok(segments);
            }

            Ok(vec![TranscriptSegment {
                start_ms: chunk.start_ms,
                end_ms: chunk.end_ms,
                track: chunk.track,
                speaker_label: chunk.speaker_label.clone(),
                text: cleaned.to_string(),
            }])
        })
    }
}

// ---------------------------------------------------------------------------
// 2. OpenAI-Compatible Whisper Provider (OpenAI / Groq / Self-Hosted)
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct OpenAiCompatibleWhisperProvider {
    api_key: String,
    model: String,
    base_url: String,
    language: Option<String>,
    timeout: Duration,
    client: Client,
}

impl OpenAiCompatibleWhisperProvider {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: "whisper-1".into(),
            base_url: "https://api.openai.com/v1".into(),
            language: None,
            timeout: DEFAULT_ASR_TIMEOUT,
            client: Client::new(),
        }
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = Some(language.into());
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

#[derive(Deserialize)]
struct WhisperVerboseResponse {
    #[serde(default)]
    text: String,
    #[serde(default)]
    segments: Vec<WhisperRawSegment>,
}

#[derive(Deserialize)]
struct WhisperRawSegment {
    start: f64,
    end: f64,
    text: String,
}

impl AsrProvider for OpenAiCompatibleWhisperProvider {
    fn name(&self) -> &'static str {
        "openai_whisper"
    }

    fn transcribe_chunk<'a>(
        &'a self,
        chunk: &'a AudioChunk,
        glossary_hints: &'a [String],
    ) -> AsrFuture<'a, Vec<TranscriptSegment>> {
        Box::pin(async move {
            validate_non_empty_secret("whisper api_key", &self.api_key)?;
            let url = format!(
                "{}/audio/transcriptions",
                self.base_url.trim_end_matches('/')
            );

            let file_part = Part::bytes(chunk.wav_bytes.clone())
                .file_name(format!("chunk-{}.wav", chunk.index))
                .mime_str("audio/wav")
                .map_err(|e| CoreError::Internal(format!("invalid audio mime type: {e}")))?;

            let mut form = Form::new()
                .part("file", file_part)
                .text("model", self.model.clone())
                .text("response_format", "verbose_json")
                .text("timestamp_granularities[]", "segment");

            if let Some(ref lang) = self.language {
                if !lang.trim().is_empty() {
                    form = form.text("language", lang.trim().to_string());
                }
            }

            let hints: Vec<&str> = glossary_hints
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if !hints.is_empty() {
                form = form.text("prompt", hints.join(", "));
            }

            let resp = self
                .client
                .post(&url)
                .bearer_auth(self.api_key.trim())
                .timeout(self.timeout)
                .multipart(form)
                .send()
                .await
                .map_err(|err| CoreError::Upstream {
                    status: err.status().map(|s| s.as_u16()).unwrap_or(0),
                    message: redact_secret(&err.to_string(), &[&self.api_key]),
                })?;

            let status = resp.status();
            let body_text = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(CoreError::Upstream {
                    status: status.as_u16(),
                    message: truncate_chars(
                        &redact_secret(&body_text, &[&self.api_key]),
                        MAX_ERROR_BODY_CHARS,
                    ),
                });
            }

            let parsed: WhisperVerboseResponse = serde_json::from_str(&body_text).map_err(|err| {
                CoreError::Upstream {
                    status: status.as_u16(),
                    message: format!("invalid Whisper verbose_json response: {err}"),
                }
            })?;

            if !parsed.segments.is_empty() {
                let mut out = Vec::new();
                for seg in parsed.segments {
                    let trimmed = seg.text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let rel_start = (seg.start.max(0.0) * 1000.0).round() as u64;
                    let rel_end = (seg.end.max(0.0) * 1000.0).round() as u64;
                    let start_ms = chunk.start_ms.saturating_add(rel_start);
                    let end_ms = chunk.start_ms.saturating_add(rel_end).max(start_ms);
                    out.push(TranscriptSegment {
                        start_ms,
                        end_ms,
                        track: chunk.track,
                        speaker_label: chunk.speaker_label.clone(),
                        text: trimmed.to_string(),
                    });
                }
                return Ok(out);
            }

            let trimmed = parsed.text.trim();
            if trimmed.is_empty() {
                return Ok(Vec::new());
            }
            Ok(vec![TranscriptSegment {
                start_ms: chunk.start_ms,
                end_ms: chunk.end_ms,
                track: chunk.track,
                speaker_label: chunk.speaker_label.clone(),
                text: trimmed.to_string(),
            }])
        })
    }
}

// ---------------------------------------------------------------------------
// 3. Volcengine / Doubao BigModel Flash Direct Bytes Provider (zero TOS bucket)
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct VolcengineStreamingAsrProvider {
    app_id: String,
    access_token: String,
    resource_id: String,
    endpoint: String,
    timeout: Duration,
    client: Client,
}

impl VolcengineStreamingAsrProvider {
    /// Legacy credential mode sending `X-Api-App-Key` + `X-Api-Access-Key`.
    pub fn new(app_id: impl Into<String>, access_token: impl Into<String>) -> Self {
        Self {
            app_id: app_id.into(),
            access_token: access_token.into(),
            resource_id: "volc.bigasr.auc_turbo".into(),
            endpoint: "https://openspeech.bytedance.com/api/v3/auc/bigmodel/recognize/flash".into(),
            timeout: DEFAULT_ASR_TIMEOUT,
            client: Client::new(),
        }
    }

    /// Single API-key credential mode sending `X-Api-Key`.
    pub fn with_api_key(api_key: impl Into<String>) -> Self {
        Self {
            app_id: String::new(),
            access_token: api_key.into(),
            resource_id: "volc.bigasr.auc_turbo".into(),
            endpoint: "https://openspeech.bytedance.com/api/v3/auc/bigmodel/recognize/flash".into(),
            timeout: DEFAULT_ASR_TIMEOUT,
            client: Client::new(),
        }
    }

    pub fn with_resource_id(mut self, resource_id: impl Into<String>) -> Self {
        self.resource_id = resource_id.into();
        self
    }

    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

#[derive(Deserialize)]
struct VolcengineResponse {
    #[serde(default)]
    result: Option<VolcengineResult>,
}

#[derive(Deserialize)]
struct VolcengineResult {
    #[serde(default)]
    text: String,
    #[serde(default)]
    utterances: Vec<VolcengineUtterance>,
}

#[derive(Deserialize)]
struct VolcengineUtterance {
    #[serde(default)]
    start_time: u64,
    #[serde(default)]
    end_time: u64,
    text: String,
}

impl AsrProvider for VolcengineStreamingAsrProvider {
    fn name(&self) -> &'static str {
        "volcengine"
    }

    fn transcribe_chunk<'a>(
        &'a self,
        chunk: &'a AudioChunk,
        glossary_hints: &'a [String],
    ) -> AsrFuture<'a, Vec<TranscriptSegment>> {
        Box::pin(async move {
            validate_non_empty_secret("volcengine access_token / api_key", &self.access_token)?;

            let encoded_audio = BASE64_STANDARD.encode(&chunk.wav_bytes);
            let mut request_obj = json!({
                "model_name": "bigmodel",
                "enable_itn": true,
                "enable_punc": true,
                "show_utterances": true
            });
            let hotwords: Vec<Value> = glossary_hints
                .iter()
                .map(|w| w.trim())
                .filter(|w| !w.is_empty())
                .map(|w| json!({ "word": w }))
                .collect();
            if !hotwords.is_empty() {
                if let Ok(ctx_str) = serde_json::to_string(&json!({ "hotwords": hotwords })) {
                    request_obj["corpus"] = json!({ "context": ctx_str });
                }
            }

            let payload = json!({
                "user": { "uid": "knote-desktop" },
                "audio": {
                    "format": "wav",
                    "data": encoded_audio
                },
                "request": request_obj
            });

            let mut req_builder = self
                .client
                .post(&self.endpoint)
                .header("X-Api-Resource-Id", self.resource_id.trim())
                .header("X-Api-Request-Id", Uuid::new_v4().to_string())
                .header("X-Api-Sequence", "-1")
                .timeout(self.timeout)
                .json(&payload);

            if self.app_id.trim().is_empty() {
                req_builder = req_builder.header("X-Api-Key", self.access_token.trim());
            } else {
                req_builder = req_builder
                    .header("X-Api-App-Key", self.app_id.trim())
                    .header("X-Api-Access-Key", self.access_token.trim());
            }

            let secrets: [&str; 2] = [self.access_token.as_str(), self.app_id.as_str()];
            let resp = req_builder
                .send()
                .await
                .map_err(|err| CoreError::Upstream {
                    status: err.status().map(|s| s.as_u16()).unwrap_or(0),
                    message: redact_secret(&err.to_string(), &secrets),
                })?;

            let status = resp.status();
            let api_status = resp
                .headers()
                .get("x-api-status-code")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let body_text = resp.text().await.unwrap_or_default();

            if !status.is_success() {
                return Err(CoreError::Upstream {
                    status: status.as_u16(),
                    message: truncate_chars(&redact_secret(&body_text, &secrets), MAX_ERROR_BODY_CHARS),
                });
            }

            if let Some(code) = api_status.as_deref() {
                if code != "20000000" {
                    return Err(CoreError::Upstream {
                        status: status.as_u16(),
                        message: format!(
                            "volcengine api status {code}: {}",
                            truncate_chars(&redact_secret(&body_text, &secrets), MAX_ERROR_BODY_CHARS)
                        ),
                    });
                }
            }

            let parsed: VolcengineResponse = serde_json::from_str(&body_text).map_err(|err| {
                CoreError::Upstream {
                    status: status.as_u16(),
                    message: format!("invalid Volcengine response JSON: {err}"),
                }
            })?;

            let Some(result) = parsed.result else {
                return Ok(Vec::new());
            };

            if !result.utterances.is_empty() {
                let mut out = Vec::new();
                for utt in result.utterances {
                    let trimmed = utt.text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let start_ms = chunk.start_ms.saturating_add(utt.start_time);
                    let end_ms = chunk.start_ms.saturating_add(utt.end_time).max(start_ms);
                    out.push(TranscriptSegment {
                        start_ms,
                        end_ms,
                        track: chunk.track,
                        speaker_label: chunk.speaker_label.clone(),
                        text: trimmed.to_string(),
                    });
                }
                return Ok(out);
            }

            let trimmed = result.text.trim();
            if trimmed.is_empty() {
                return Ok(Vec::new());
            }
            Ok(vec![TranscriptSegment {
                start_ms: chunk.start_ms,
                end_ms: chunk.end_ms,
                track: chunk.track,
                speaker_label: chunk.speaker_label.clone(),
                text: trimmed.to_string(),
            }])
        })
    }
}

// ---------------------------------------------------------------------------
// Durable CaptureJob Checkpoint Store & Resume Runner (Review Focus #5)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureJobStatus {
    Pending,
    Running,
    Failed,
    Completed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChunkCheckpoint {
    pub index: usize,
    pub track: SpeakerTrack,
    pub start_ms: u64,
    pub end_ms: u64,
    pub completed: bool,
    pub segments: Vec<TranscriptSegment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaptureJob {
    pub id: String,
    pub audio_path: PathBuf,
    pub audio_rel_path: String,
    pub audio_sha256: String,
    pub status: CaptureJobStatus,
    pub chunks: Vec<ChunkCheckpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gitignore_status: Option<GitignoreStatus>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone)]
pub struct CaptureJobStore {
    dir: PathBuf,
}

impl CaptureJobStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn validate_job_id(job_id: &str) -> CoreResult<&str> {
        let trimmed = job_id.trim();
        let valid = !trimmed.is_empty()
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !valid {
            return Err(CoreError::InvalidInput(format!(
                "invalid capture job id '{job_id}'"
            )));
        }
        Ok(trimmed)
    }

    fn job_path(&self, job_id: &str) -> CoreResult<PathBuf> {
        let valid = Self::validate_job_id(job_id)?;
        Ok(self.dir.join(format!("{valid}.json")))
    }

    pub fn save(&self, job: &CaptureJob) -> CoreResult<PathBuf> {
        fs::create_dir_all(&self.dir)?;
        let target = self.job_path(&job.id)?;
        let tmp = self.dir.join(format!(".{}.{}.tmp", job.id, Uuid::new_v4()));
        let payload = serde_json::to_vec_pretty(job)?;
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            file.write_all(&payload)?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &target)?;
        Ok(target)
    }

    pub fn load(&self, job_id: &str) -> CoreResult<CaptureJob> {
        let path = self.job_path(job_id)?;
        if !path.exists() {
            return Err(CoreError::NotFound(format!(
                "capture job not found: {job_id}"
            )));
        }
        let raw = fs::read(&path)?;
        let job: CaptureJob = serde_json::from_slice(&raw)?;
        Ok(job)
    }

    pub fn list(&self) -> CoreResult<Vec<CaptureJob>> {
        if !self.dir.exists() {
            return Ok(Vec::new());
        }
        let mut jobs = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("json") {
                if let Ok(raw) = fs::read(&path) {
                    if let Ok(job) = serde_json::from_slice::<CaptureJob>(&raw) {
                        jobs.push(job);
                    }
                }
            }
        }
        jobs.sort_by_key(|j| std::cmp::Reverse(j.updated_at_ms));
        Ok(jobs)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn fresh_chunk_checkpoints(chunks: &[AudioChunk]) -> Vec<ChunkCheckpoint> {
    chunks
        .iter()
        .map(|c| ChunkCheckpoint {
            index: c.index,
            track: c.track,
            start_ms: c.start_ms,
            end_ms: c.end_ms,
            completed: false,
            segments: Vec::new(),
            error: None,
        })
        .collect()
}

fn checkpoint_matches_chunks(existing: &CaptureJob, audio_path: &Path, audio_sha256: &str, chunks: &[AudioChunk]) -> bool {
    if existing.audio_path != audio_path
        || existing.audio_sha256 != audio_sha256
        || existing.chunks.len() != chunks.len()
    {
        return false;
    }
    existing.chunks.iter().zip(chunks.iter()).all(|(cp, ch)| {
        cp.index == ch.index
            && cp.track == ch.track
            && cp.start_ms == ch.start_ms
            && cp.end_ms == ch.end_ms
    })
}

pub struct CaptureJobRunner;

impl CaptureJobRunner {
    /// Slices `audio_path` using `provider.max_chunk_bytes()` and runs/resumes transcription durably.
    pub async fn slice_and_run_or_resume(
        store: &CaptureJobStore,
        job_id: &str,
        audio_path: &Path,
        audio_rel_path: &str,
        max_chunk_sec: u32,
        provider: &dyn AsrProvider,
        glossary_hints: &[String],
    ) -> CoreResult<CaptureJob> {
        let chunks = AudioSlicer::slice_stereo_by_silence(
            audio_path,
            max_chunk_sec,
            provider.max_chunk_bytes(),
        )?;
        Self::run_or_resume(
            store,
            job_id,
            audio_path,
            audio_rel_path,
            &chunks,
            provider,
            glossary_hints,
        )
        .await
    }

    /// Runs chunk transcription durably with per-chunk JSON checkpoints.
    /// Validates `audio_sha256` and every chunk's `(index, track, start_ms, end_ms)` before
    /// reusing completed checkpoints; returns `CoreError::Conflict` instead of merging stale data.
    /// On failure, the original audio file is left untouched on disk and retrying resumes strictly
    /// from incomplete chunks.
    pub async fn run_or_resume(
        store: &CaptureJobStore,
        job_id: &str,
        audio_path: &Path,
        audio_rel_path: &str,
        chunks: &[AudioChunk],
        provider: &dyn AsrProvider,
        glossary_hints: &[String],
    ) -> CoreResult<CaptureJob> {
        CaptureJobStore::validate_job_id(job_id)?;

        let max_chunk_bytes = provider.max_chunk_bytes();
        for chunk in chunks {
            if chunk.wav_bytes.len() > max_chunk_bytes {
                return Err(CoreError::InvalidInput(format!(
                    "chunk {} exceeds provider '{}' byte limit ({} > {} bytes)",
                    chunk.index,
                    provider.name(),
                    chunk.wav_bytes.len(),
                    max_chunk_bytes
                )));
            }
        }

        let current_sha256 = sha256_file_stream(audio_path)?;

        let mut job = match store.load(job_id) {
            Ok(existing) => {
                if existing.audio_path != audio_path || existing.audio_sha256 != current_sha256 {
                    return Err(CoreError::Conflict(format!(
                        "capture job '{job_id}' checkpoint does not match current audio path or sha256"
                    )));
                }
                if checkpoint_matches_chunks(&existing, audio_path, &current_sha256, chunks) {
                    existing
                } else if existing.chunks.is_empty()
                    || existing.chunks.iter().all(|c| !c.completed)
                {
                    // Zero completed chunks for the same verified audio file: rebuild chunk plan
                    // cleanly so retries after pre-slicing errors or provider switches succeed.
                    let mut reset = existing;
                    reset.chunks = fresh_chunk_checkpoints(chunks);
                    reset.audio_rel_path = audio_rel_path.to_string();
                    reset.provider = Some(provider.name().to_string());
                    reset.last_error = None;
                    reset
                } else {
                    return Err(CoreError::Conflict(format!(
                        "capture job '{job_id}' checkpoint does not match current chunk boundaries"
                    )));
                }
            }
            Err(CoreError::NotFound(_)) => CaptureJob {
                id: job_id.to_string(),
                audio_path: audio_path.to_path_buf(),
                audio_rel_path: audio_rel_path.to_string(),
                audio_sha256: current_sha256,
                status: CaptureJobStatus::Pending,
                chunks: fresh_chunk_checkpoints(chunks),
                last_error: None,
                markdown: None,
                transcript_path: None,
                provider: Some(provider.name().to_string()),
                gitignore_status: None,
                updated_at_ms: now_ms(),
            },
            Err(err) => return Err(err),
        };

        job.status = CaptureJobStatus::Running;
        job.last_error = None;
        job.updated_at_ms = now_ms();
        store.save(&job)?;

        for (pos, chunk) in chunks.iter().enumerate() {
            if job.chunks[pos].completed {
                continue;
            }
            match provider.transcribe_chunk(chunk, glossary_hints).await {
                Ok(segments) => {
                    job.chunks[pos].completed = true;
                    job.chunks[pos].segments = segments;
                    job.chunks[pos].error = None;
                    job.updated_at_ms = now_ms();
                    store.save(&job)?;
                }
                Err(err) => {
                    let message = err.to_string();
                    job.chunks[pos].error = Some(message.clone());
                    job.status = CaptureJobStatus::Failed;
                    job.last_error = Some(message);
                    job.updated_at_ms = now_ms();
                    store.save(&job)?;
                    return Err(err);
                }
            }
        }

        let all_segments: Vec<TranscriptSegment> = job
            .chunks
            .iter()
            .flat_map(|c| c.segments.clone())
            .collect();
        let markdown = TranscriptMerger::merge_and_format(all_segments, &job.audio_rel_path);
        job.markdown = Some(markdown);
        job.status = CaptureJobStatus::Completed;
        job.last_error = None;
        job.updated_at_ms = now_ms();
        store.save(&job)?;
        Ok(job)
    }
}
