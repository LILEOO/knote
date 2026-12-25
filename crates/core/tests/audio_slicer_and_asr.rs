use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use knote_core::capture::asr::{
    AsrFuture, AsrProvider, CaptureJobRunner, CaptureJobStatus, CaptureJobStore,
    GeminiAsrProvider, OpenAiCompatibleWhisperProvider, VolcengineStreamingAsrProvider,
    GEMINI_MAX_RAW_CHUNK_BYTES,
};
use knote_core::capture::audio_host::{
    decode_event, encode_command, AudioCaptureHost, AudioCommand, AudioEvent, CaptureMode,
    PermissionState,
};
use knote_core::capture::slicer::{
    AudioChunk, AudioSlicer, SpeakerTrack, TranscriptMerger, TranscriptSegment,
    DEFAULT_MAX_CHUNK_BYTES,
};
use knote_core::secrets::keychain::{KeychainSecretStore, MemorySecretStore, SecretStore, KEYCHAIN_SERVICE};
use knote_core::CoreError;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::net::TcpListener;

/// Builds a synthetic 16-bit PCM stereo WAV (44-byte header + interleaved L/R frames).
fn write_stereo_wav(
    path: &Path,
    sample_rate: u32,
    duration_ms: u64,
    left_active: &[(u64, u64)],
    right_active: &[(u64, u64)],
) {
    let total_frames = ((duration_ms * u64::from(sample_rate)) / 1000) as usize;
    let num_channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let byte_rate = sample_rate * u32::from(num_channels) * u32::from(bits_per_sample / 8);
    let block_align = num_channels * (bits_per_sample / 8);
    let data_bytes = (total_frames * usize::from(block_align)) as u32;

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&num_channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for frame in 0..total_frames {
        let t_ms = (frame as u64 * 1000) / u64::from(sample_rate);
        let t_sec = frame as f64 / f64::from(sample_rate);
        let l_on = left_active.iter().any(|&(s, e)| t_ms >= s && t_ms < e);
        let r_on = right_active.iter().any(|&(s, e)| t_ms >= s && t_ms < e);

        let l_sample = if l_on {
            ((t_sec * 440.0 * std::f64::consts::TAU).sin() * 0.5 * f64::from(i16::MAX)) as i16
        } else {
            0i16
        };
        let r_sample = if r_on {
            ((t_sec * 660.0 * std::f64::consts::TAU).sin() * 0.5 * f64::from(i16::MAX)) as i16
        } else {
            0i16
        };

        out.extend_from_slice(&l_sample.to_le_bytes());
        out.extend_from_slice(&r_sample.to_le_bytes());
    }

    fs::write(path, out).expect("write synthetic stereo wav");
}

fn sha256_file(path: &Path) -> String {
    let bytes = fs::read(path).expect("read file for sha256");
    hex::encode(Sha256::digest(bytes))
}

struct MockAsrProvider {
    fail_chunk_index: Option<usize>,
    calls: Arc<Mutex<Vec<usize>>>,
}

impl AsrProvider for MockAsrProvider {
    fn name(&self) -> &'static str {
        "mock"
    }

    fn transcribe_chunk<'a>(
        &'a self,
        chunk: &'a AudioChunk,
        _glossary_hints: &'a [String],
    ) -> AsrFuture<'a, Vec<TranscriptSegment>> {
        let fail_index = self.fail_chunk_index;
        let calls = Arc::clone(&self.calls);
        let idx = chunk.index;
        let start_ms = chunk.start_ms;
        let end_ms = chunk.end_ms;
        let track = chunk.track;
        let speaker_label = chunk.speaker_label.clone();

        Box::pin(async move {
            calls.lock().unwrap().push(idx);
            if fail_index == Some(idx) {
                return Err(CoreError::Upstream {
                    status: 503,
                    message: "service unavailable".into(),
                });
            }
            let text = match idx {
                0 => "你好，今天同步 Knote 进度。",
                1 => "收到，双轨分片方案已经联调完成。",
                2 => "太好了，下午继续验收。",
                _ => "补充内容。",
            };
            Ok(vec![TranscriptSegment {
                start_ms,
                end_ms,
                track,
                speaker_label,
                text: text.into(),
            }])
        })
    }
}

#[test]
fn memory_secret_store_crud_and_keychain_service_scope() {
    let store = MemorySecretStore::new();
    assert_eq!(store.get("gemini_api_key").unwrap(), None);

    store.set("gemini_api_key", "sk-first").unwrap();
    assert_eq!(store.get("gemini_api_key").unwrap().as_deref(), Some("sk-first"));

    store.set("gemini_api_key", "sk-second").unwrap();
    assert_eq!(store.get("gemini_api_key").unwrap().as_deref(), Some("sk-second"));

    store.delete("gemini_api_key").unwrap();
    assert_eq!(store.get("gemini_api_key").unwrap(), None);
    // Deleting a non-existent key is idempotent.
    store.delete("gemini_api_key").unwrap();

    let empty_err = store.set("   ", "secret").unwrap_err();
    assert!(matches!(empty_err, CoreError::InvalidInput(_)));
    let empty_get = store.get("").unwrap_err();
    assert!(matches!(empty_get, CoreError::InvalidInput(_)));
    let empty_del = store.delete("").unwrap_err();
    assert!(matches!(empty_del, CoreError::InvalidInput(_)));

    assert_eq!(KEYCHAIN_SERVICE, "dev.knote.app");
    let kc = KeychainSecretStore::new();
    assert_eq!(kc.service(), "dev.knote.app");
}

#[test]
fn stereo_wav_slicer_splits_left_and_right_with_exact_offsets() {
    let tmp = TempDir::new().unwrap();
    let wav_path = tmp.path().join("meeting.wav");
    write_stereo_wav(
        &wav_path,
        16_000,
        9_000,
        &[(0, 3_000), (6_000, 8_000)],
        &[(3_500, 5_500)],
    );

    let max_bytes = 20 * 1024 * 1024;
    let chunks = AudioSlicer::slice_stereo_by_silence(&wav_path, 900, max_bytes).unwrap();
    assert_eq!(chunks.len(), 3, "expected L(0..3s), R(3.5..5.5s), L(6..8s)");

    assert_eq!(chunks[0].index, 0);
    assert_eq!(chunks[0].track, SpeakerTrack::Me);
    assert_eq!(chunks[0].speaker_label, "我");
    assert_eq!(chunks[0].start_ms, 0);
    assert_eq!(chunks[0].end_ms, 3_000);

    assert_eq!(chunks[1].index, 1);
    assert_eq!(chunks[1].track, SpeakerTrack::Other);
    assert_eq!(chunks[1].speaker_label, "对方");
    assert_eq!(chunks[1].start_ms, 3_500);
    assert_eq!(chunks[1].end_ms, 5_500);

    assert_eq!(chunks[2].index, 2);
    assert_eq!(chunks[2].track, SpeakerTrack::Me);
    assert_eq!(chunks[2].speaker_label, "我");
    assert_eq!(chunks[2].start_ms, 6_000);
    assert_eq!(chunks[2].end_ms, 8_000);

    for chunk in &chunks {
        assert!(chunk.wav_bytes.len() < max_bytes);
        assert!(chunk.end_ms - chunk.start_ms <= 900_000);
        assert_eq!(&chunk.wav_bytes[0..4], b"RIFF");
        assert_eq!(&chunk.wav_bytes[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes([chunk.wav_bytes[22], chunk.wav_bytes[23]]), 1);
    }
}

#[test]
fn stereo_wav_slicer_enforces_small_max_bytes_limit() {
    let tmp = TempDir::new().unwrap();
    let wav_path = tmp.path().join("long_left.wav");
    write_stereo_wav(&wav_path, 16_000, 4_000, &[(0, 4_000)], &[]);

    let small_limit = 32_000usize;
    let chunks = AudioSlicer::slice_stereo_by_silence(&wav_path, 900, small_limit).unwrap();
    assert!(chunks.len() >= 5, "4s at 16kHz 16-bit mono is ~128KB, expected >= 5 chunks");
    assert_eq!(chunks.first().unwrap().start_ms, 0);
    assert_eq!(chunks.last().unwrap().end_ms, 4_000);
    for (idx, window) in chunks.windows(2).enumerate() {
        assert_eq!(window[0].index, idx);
        assert_eq!(window[0].end_ms, window[1].start_ms);
    }
    for chunk in &chunks {
        assert!(
            chunk.wav_bytes.len() < small_limit,
            "chunk {} bytes {} must be < {}",
            chunk.index,
            chunk.wav_bytes.len(),
            small_limit
        );
    }
}

#[test]
fn slicer_rejects_empty_zero_byte_audio_with_invalid_input() {
    let tmp = TempDir::new().unwrap();
    let empty_wav = tmp.path().join("empty.wav");
    fs::write(&empty_wav, b"").unwrap();
    let err = AudioSlicer::slice_stereo_by_silence(&empty_wav, 900, 20 * 1024 * 1024).unwrap_err();
    assert!(matches!(err, CoreError::InvalidInput(_)), "got {err:?}");

    let empty_m4a = tmp.path().join("empty.m4a");
    fs::write(&empty_m4a, b"").unwrap();
    let err = AudioSlicer::slice_stereo_by_silence(&empty_m4a, 900, 20 * 1024 * 1024).unwrap_err();
    assert!(matches!(err, CoreError::InvalidInput(_)), "got {err:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn slicer_decodes_m4a_via_afconvert_and_preserves_stereo_tracks() {
    let tmp = TempDir::new().unwrap();
    let wav_path = tmp.path().join("source.wav");
    let m4a_path = tmp.path().join("meeting.m4a");
    write_stereo_wav(
        &wav_path,
        48_000,
        9_000,
        &[(0, 3_000), (6_000, 8_000)],
        &[(3_500, 5_500)],
    );

    let status = std::process::Command::new("/usr/bin/afconvert")
        .args([
            "-f",
            "m4af",
            "-d",
            "aac",
            "-b",
            "128000",
            wav_path.to_str().unwrap(),
            m4a_path.to_str().unwrap(),
        ])
        .status()
        .expect("invoke afconvert to create test m4a");
    assert!(status.success(), "afconvert failed with {status}");

    let chunks = AudioSlicer::slice_stereo_by_silence(&m4a_path, 900, 20 * 1024 * 1024).unwrap();
    assert_eq!(chunks.len(), 3, "expected 3 stereo segments from m4a: {chunks:#?}");
    assert_eq!(chunks[0].track, SpeakerTrack::Me);
    assert_eq!(chunks[1].track, SpeakerTrack::Other);
    assert_eq!(chunks[2].track, SpeakerTrack::Me);
}

#[tokio::test]
async fn asr_failure_503_preserves_audio_persists_checkpoint_and_resumes_only_remaining_chunks() {
    let tmp = TempDir::new().unwrap();
    let audio_path = tmp.path().join("meeting.wav");
    write_stereo_wav(
        &audio_path,
        16_000,
        9_000,
        &[(0, 3_000), (6_000, 8_000)],
        &[(3_500, 5_500)],
    );
    let original_sha = sha256_file(&audio_path);
    let chunks = AudioSlicer::slice_stereo_by_silence(&audio_path, 900, 20 * 1024 * 1024).unwrap();
    let store = CaptureJobStore::new(tmp.path().join("capture-jobs"));
    let hints = vec!["Knote".to_string()];

    // First attempt fails with HTTP 503 on chunk #1 (second chunk).
    let first_calls = Arc::new(Mutex::new(Vec::new()));
    let failing = MockAsrProvider {
        fail_chunk_index: Some(1),
        calls: Arc::clone(&first_calls),
    };
    let err = CaptureJobRunner::run_or_resume(
        &store,
        "job-meeting-01",
        &audio_path,
        "./meeting.m4a",
        &chunks,
        &failing,
        &hints,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, CoreError::Upstream { status: 503, .. }), "got {err:?}");
    assert_eq!(*first_calls.lock().unwrap(), vec![0, 1]);

    // Original audio file remains untouched on disk.
    assert!(audio_path.exists());
    assert_eq!(sha256_file(&audio_path), original_sha);

    // Persisted job checkpoint reflects failure on chunk #1 and completion on chunk #0.
    let saved = store.load("job-meeting-01").unwrap();
    assert_eq!(saved.status, CaptureJobStatus::Failed);
    assert!(saved.chunks[0].completed);
    assert_eq!(saved.chunks[0].segments.len(), 1);
    assert!(!saved.chunks[1].completed);
    assert!(saved.chunks[1].error.as_deref().unwrap_or("").contains("503"));
    assert!(!saved.chunks[2].completed);

    // Retry with a healthy provider resumes strictly from chunk #1 without re-running chunk #0.
    let retry_calls = Arc::new(Mutex::new(Vec::new()));
    let healthy = MockAsrProvider {
        fail_chunk_index: None,
        calls: Arc::clone(&retry_calls),
    };
    let done = CaptureJobRunner::run_or_resume(
        &store,
        "job-meeting-01",
        &audio_path,
        "./meeting.m4a",
        &chunks,
        &healthy,
        &hints,
    )
    .await
    .unwrap();

    assert_eq!(*retry_calls.lock().unwrap(), vec![1, 2]);
    assert_eq!(done.status, CaptureJobStatus::Completed);
    let md = done.markdown.expect("completed markdown");
    assert!(md.contains("audio: ./meeting.m4a"), "markdown: {md}");
    let p0 = md.find("[00:00]").expect("[00:00]");
    let p3 = md.find("[00:03]").expect("[00:03]");
    let p6 = md.find("[00:06]").expect("[00:06]");
    assert!(p0 < p3 && p3 < p6, "timestamps out of order: {md}");
    assert!(md.contains("**我**"));
    assert!(md.contains("**对方**"));
}

#[test]
fn transcript_merger_sorts_segments_filters_empty_and_formats_hours() {
    let md = TranscriptMerger::merge_and_format(
        vec![
            TranscriptSegment {
                start_ms: 6_000,
                end_ms: 8_000,
                track: SpeakerTrack::Me,
                speaker_label: "我".into(),
                text: "第三句".into(),
            },
            TranscriptSegment {
                start_ms: 3_661_000,
                end_ms: 3_665_000,
                track: SpeakerTrack::Other,
                speaker_label: "对方".into(),
                text: "一小时后".into(),
            },
            TranscriptSegment {
                start_ms: 1_000,
                end_ms: 2_000,
                track: SpeakerTrack::Me,
                speaker_label: "我".into(),
                text: "   ".into(),
            },
            TranscriptSegment {
                start_ms: 0,
                end_ms: 3_000,
                track: SpeakerTrack::Me,
                speaker_label: "我".into(),
                text: "第一句".into(),
            },
            TranscriptSegment {
                start_ms: 3_500,
                end_ms: 5_500,
                track: SpeakerTrack::Other,
                speaker_label: "对方".into(),
                text: "第二句".into(),
            },
        ],
        "./meeting.m4a",
    );

    assert!(md.starts_with("---\naudio: ./meeting.m4a\n---\n"));
    let p0 = md.find("[00:00] **我**：第一句").unwrap();
    let p3 = md.find("[00:03] **对方**：第二句").unwrap();
    let p6 = md.find("[00:06] **我**：第三句").unwrap();
    let ph = md.find("[01:01:01] **对方**：一小时后").unwrap();
    assert!(p0 < p3 && p3 < p6 && p6 < ph);
    assert!(!md.contains("[00:01]"));
}

#[derive(Clone, Default)]
struct CapturedRequest {
    uri: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

async fn spawn_mock_server<F>(handler: F) -> (String, Arc<Mutex<Option<CapturedRequest>>>)
where
    F: Fn(CapturedRequest) -> (StatusCode, Vec<(&'static str, &'static str)>, Value)
        + Send
        + Sync
        + 'static,
{
    let captured: Arc<Mutex<Option<CapturedRequest>>> = Arc::new(Mutex::new(None));
    let handler_arc: Arc<
        dyn Fn(CapturedRequest) -> (StatusCode, Vec<(&'static str, &'static str)>, Value)
            + Send
            + Sync,
    > = Arc::new(handler);
    let state = (Arc::clone(&captured), handler_arc);

    let app = Router::new()
        .route(
            "/{*path}",
            post(
                |State((slot, h)): State<(
                    Arc<Mutex<Option<CapturedRequest>>>,
                    Arc<dyn Fn(CapturedRequest) -> (StatusCode, Vec<(&'static str, &'static str)>, Value) + Send + Sync>,
                )>,
                 uri: Uri,
                 headers: HeaderMap,
                 body: Bytes| async move {
                    let req = CapturedRequest {
                        uri: uri.to_string(),
                        headers: headers
                            .iter()
                            .map(|(k, v)| (k.as_str().to_lowercase(), v.to_str().unwrap_or("").to_string()))
                            .collect(),
                        body: body.to_vec(),
                    };
                    *slot.lock().unwrap() = Some(req.clone());
                    let (status, resp_headers, json_body) = h(req);
                    let mut resp = Response::builder()
                        .status(status)
                        .header("content-type", "application/json");
                    for (k, v) in resp_headers {
                        resp = resp.header(k, v);
                    }
                    resp.body(axum::body::Body::from(json_body.to_string()))
                        .unwrap()
                        .into_response()
                },
            ),
        )
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), captured)
}

fn sample_chunk() -> AudioChunk {
    AudioChunk {
        index: 1,
        track: SpeakerTrack::Other,
        speaker_label: "对方".into(),
        start_ms: 3_500,
        end_ms: 5_500,
        sample_rate: 16_000,
        wav_bytes: b"RIFFxxxxWAVEfmt ".to_vec(),
        source_path: None,
    }
}

#[tokio::test]
async fn gemini_asr_provider_sends_header_key_parses_segments_and_redacts_secret() {
    let secret = "AIza-super-secret-gemini-key";
    let (base_url, captured) = spawn_mock_server(|_| {
        (
            StatusCode::OK,
            vec![],
            json!({
                "candidates": [{
                    "content": {
                        "parts": [{
                            "text": "[{\"start_ms\":100,\"end_ms\":1400,\"text\":\"你好 Gemini\"}]"
                        }]
                    }
                }]
            }),
        )
    })
    .await;

    let provider = GeminiAsrProvider::new(secret)
        .with_base_url(&base_url)
        .with_model("gemini-2.5-flash")
        .with_timeout(Duration::from_secs(5));
    let segs = provider
        .transcribe_chunk(&sample_chunk(), &["Knote".into(), "Milvus".into()])
        .await
        .unwrap();

    assert_eq!(segs.len(), 1);
    assert_eq!(segs[0].start_ms, 3_600);
    assert_eq!(segs[0].end_ms, 4_900);
    assert_eq!(segs[0].track, SpeakerTrack::Other);
    assert_eq!(segs[0].speaker_label, "对方");
    assert_eq!(segs[0].text, "你好 Gemini");

    let req = captured.lock().unwrap().clone().unwrap();
    assert_eq!(req.uri, "/v1beta/models/gemini-2.5-flash:generateContent");
    assert!(!req.uri.contains(secret), "API key must never travel in URL query string");
    assert!(req
        .headers
        .iter()
        .any(|(k, v)| k == "x-goog-api-key" && v == secret));
    let body_text = String::from_utf8(req.body).unwrap();
    assert!(body_text.contains("Knote"));
    assert!(body_text.contains("inline_data"));

    // Error response echoing the secret must redact it.
    let (err_url, _) = spawn_mock_server(move |_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            vec![],
            json!({ "error": format!("bad key {secret}") }),
        )
    })
    .await;
    let err_provider = GeminiAsrProvider::new(secret).with_base_url(&err_url);
    let err = err_provider.transcribe_chunk(&sample_chunk(), &[]).await.unwrap_err();
    assert!(
        !err.to_string().contains(secret),
        "secret leaked in error message: {err}"
    );
}

#[tokio::test]
async fn openai_whisper_provider_sends_multipart_parses_verbose_json_and_redacts_secret() {
    let secret = "sk-groq-whisper-top-secret";
    let (base_url, captured) = spawn_mock_server(|_| {
        (
            StatusCode::OK,
            vec![],
            json!({
                "text": "你好 Whisper",
                "segments": [
                    { "start": 0.2, "end": 1.8, "text": "你好 Whisper" }
                ]
            }),
        )
    })
    .await;

    let provider = OpenAiCompatibleWhisperProvider::new(secret)
        .with_base_url(format!("{base_url}/openai/v1"))
        .with_model("whisper-large-v3-turbo")
        .with_timeout(Duration::from_secs(5));
    let segs = provider
        .transcribe_chunk(&sample_chunk(), &["Knote".into()])
        .await
        .unwrap();

    assert_eq!(segs.len(), 1);
    assert_eq!(segs[0].start_ms, 3_700);
    assert_eq!(segs[0].end_ms, 5_300);
    assert_eq!(segs[0].track, SpeakerTrack::Other);
    assert_eq!(segs[0].text, "你好 Whisper");

    let req = captured.lock().unwrap().clone().unwrap();
    assert_eq!(req.uri, "/openai/v1/audio/transcriptions");
    assert!(req
        .headers
        .iter()
        .any(|(k, v)| k == "authorization" && v == &format!("Bearer {secret}")));
    let body_lossy = String::from_utf8_lossy(&req.body);
    assert!(body_lossy.contains("verbose_json"));
    assert!(body_lossy.contains("timestamp_granularities[]"));
    assert!(body_lossy.contains("whisper-large-v3-turbo"));
    assert!(body_lossy.contains("Knote"));

    let (err_url, _) = spawn_mock_server(move |_| {
        (
            StatusCode::UNAUTHORIZED,
            vec![],
            json!({ "error": format!("invalid token {secret}") }),
        )
    })
    .await;
    let err_provider = OpenAiCompatibleWhisperProvider::new(secret).with_base_url(err_url);
    let err = err_provider.transcribe_chunk(&sample_chunk(), &[]).await.unwrap_err();
    assert!(
        !err.to_string().contains(secret),
        "secret leaked in error message: {err}"
    );
}

#[tokio::test]
async fn volcengine_provider_uses_direct_bytes_parses_utterances_and_handles_api_error_status() {
    let app_id = "volc-app-123";
    let token = "volc-secret-access-token";
    let (base_url, captured) = spawn_mock_server(|_| {
        (
            StatusCode::OK,
            vec![("X-Api-Status-Code", "20000000")],
            json!({
                "result": {
                    "text": "火山直传测试",
                    "utterances": [
                        { "start_time": 150, "end_time": 1550, "text": "火山直传测试" }
                    ]
                }
            }),
        )
    })
    .await;

    let provider = VolcengineStreamingAsrProvider::new(app_id, token)
        .with_endpoint(format!("{base_url}/api/v3/auc/bigmodel/recognize/flash"))
        .with_timeout(Duration::from_secs(5));
    let segs = provider
        .transcribe_chunk(&sample_chunk(), &["Knote".into()])
        .await
        .unwrap();

    assert_eq!(segs.len(), 1);
    assert_eq!(segs[0].start_ms, 3_650);
    assert_eq!(segs[0].end_ms, 5_050);
    assert_eq!(segs[0].track, SpeakerTrack::Other);
    assert_eq!(segs[0].text, "火山直传测试");

    let req = captured.lock().unwrap().clone().unwrap();
    assert!(req
        .headers
        .iter()
        .any(|(k, v)| k == "x-api-app-key" && v == app_id));
    assert!(req
        .headers
        .iter()
        .any(|(k, v)| k == "x-api-access-key" && v == token));
    assert!(req.headers.iter().any(|(k, _)| k == "x-api-resource-id"));
    assert!(req.headers.iter().any(|(k, _)| k == "x-api-request-id"));
    assert!(
        req.headers
            .iter()
            .any(|(k, v)| k == "x-api-sequence" && v == "-1"),
        "expected X-Api-Sequence: -1 header, got {:?}",
        req.headers
    );
    let body_json: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body_json["audio"]["format"], "wav");
    assert!(body_json["audio"]["data"].is_string());
    assert_eq!(body_json["request"]["show_utterances"], true);
    assert!(body_json["request"].get("enable_utterance").is_none());
    let body_text = body_json.to_string();
    assert!(!body_text.contains("tos://"));

    // Single X-Api-Key mode sends X-Api-Key + X-Api-Sequence: -1 without legacy app/access headers.
    let single_key = "volc-single-api-key-secret";
    let (single_url, single_captured) = spawn_mock_server(|_| {
        (
            StatusCode::OK,
            vec![("X-Api-Status-Code", "20000000")],
            json!({
                "result": {
                    "text": "单 Key 模式识别"
                }
            }),
        )
    })
    .await;
    let single_provider = VolcengineStreamingAsrProvider::with_api_key(single_key)
        .with_endpoint(format!("{single_url}/flash"));
    let single_segs = single_provider
        .transcribe_chunk(&sample_chunk(), &[])
        .await
        .unwrap();
    assert_eq!(single_segs[0].text, "单 Key 模式识别");
    let single_req = single_captured.lock().unwrap().clone().unwrap();
    assert!(single_req
        .headers
        .iter()
        .any(|(k, v)| k == "x-api-key" && v == single_key));
    assert!(single_req
        .headers
        .iter()
        .any(|(k, v)| k == "x-api-sequence" && v == "-1"));
    assert!(!single_req.headers.iter().any(|(k, _)| k == "x-api-app-key"));
    assert!(!single_req.headers.iter().any(|(k, _)| k == "x-api-access-key"));

    // Volcengine can return HTTP 200 with non-20000000 X-Api-Status-Code.
    let (err_url, _) = spawn_mock_server(move |_| {
        (
            StatusCode::OK,
            vec![("X-Api-Status-Code", "45000001")],
            json!({ "message": format!("auth failed {token}") }),
        )
    })
    .await;
    let err_provider = VolcengineStreamingAsrProvider::new(app_id, token)
        .with_endpoint(format!("{err_url}/flash"));
    let err = err_provider.transcribe_chunk(&sample_chunk(), &[]).await.unwrap_err();
    assert!(err.to_string().contains("45000001"), "got {err}");
    assert!(
        !err.to_string().contains(token),
        "secret token leaked in error: {err}"
    );
}

#[test]
fn system_only_stereo_wav_maps_exclusively_to_other_speaker() {
    let tmp = TempDir::new().unwrap();
    let wav_path = tmp.path().join("system_only.wav");
    write_stereo_wav(&wav_path, 16_000, 6_000, &[], &[(3_500, 5_500)]);

    let chunks = AudioSlicer::slice_stereo_by_silence(&wav_path, 900, DEFAULT_MAX_CHUNK_BYTES).unwrap();
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].track, SpeakerTrack::Other);
    assert_eq!(chunks[0].speaker_label, "对方");
    assert_eq!(chunks[0].start_ms, 3_500);
    assert_eq!(chunks[0].end_ms, 5_500);
    assert!(chunks.iter().all(|c| c.track != SpeakerTrack::Me));
}

#[tokio::test]
async fn gemini_provider_enforces_raw_inline_byte_limit_and_runner_checks_provider_cap() {
    let gemini = GeminiAsrProvider::new("AIza-limit-test");
    let whisper = OpenAiCompatibleWhisperProvider::new("sk-limit-test");
    assert!(gemini.max_chunk_bytes() <= 14 * 1024 * 1024);
    assert_eq!(gemini.max_chunk_bytes(), GEMINI_MAX_RAW_CHUNK_BYTES);
    assert_eq!(whisper.max_chunk_bytes(), DEFAULT_MAX_CHUNK_BYTES);

    let oversized = AudioChunk {
        index: 0,
        track: SpeakerTrack::Me,
        speaker_label: "我".into(),
        start_ms: 0,
        end_ms: 10_000,
        sample_rate: 16_000,
        wav_bytes: vec![0u8; GEMINI_MAX_RAW_CHUNK_BYTES + 1],
        source_path: None,
    };
    let err = gemini.transcribe_chunk(&oversized, &[]).await.unwrap_err();
    assert!(matches!(err, CoreError::InvalidInput(_)), "got {err:?}");

    let tmp = TempDir::new().unwrap();
    let wav_path = tmp.path().join("meeting.wav");
    write_stereo_wav(&wav_path, 16_000, 1_000, &[(0, 1_000)], &[]);
    let store = CaptureJobStore::new(tmp.path().join("capture-jobs"));
    let runner_err = CaptureJobRunner::run_or_resume(
        &store,
        "job-oversized",
        &wav_path,
        "./meeting.m4a",
        &[oversized],
        &gemini,
        &[],
    )
    .await
    .unwrap_err();
    assert!(matches!(runner_err, CoreError::InvalidInput(_)), "got {runner_err:?}");
}

#[tokio::test]
async fn capture_job_resume_rejects_replaced_audio_and_shifted_chunk_boundaries() {
    let tmp = TempDir::new().unwrap();
    let audio_path = tmp.path().join("meeting.wav");
    write_stereo_wav(
        &audio_path,
        16_000,
        9_000,
        &[(0, 3_000), (6_000, 8_000)],
        &[(3_500, 5_500)],
    );
    let original_bytes = fs::read(&audio_path).unwrap();
    let chunks = AudioSlicer::slice_stereo_by_silence(&audio_path, 900, DEFAULT_MAX_CHUNK_BYTES).unwrap();
    let store = CaptureJobStore::new(tmp.path().join("capture-jobs"));

    let fail_calls = Arc::new(Mutex::new(Vec::new()));
    let failing = MockAsrProvider {
        fail_chunk_index: Some(1),
        calls: Arc::clone(&fail_calls),
    };
    let _ = CaptureJobRunner::run_or_resume(
        &store,
        "job-integrity",
        &audio_path,
        "./meeting.m4a",
        &chunks,
        &failing,
        &[],
    )
    .await
    .unwrap_err();
    let saved = store.load("job-integrity").unwrap();
    assert!(!saved.audio_sha256.is_empty());
    assert_eq!(saved.audio_sha256, sha256_file(&audio_path));

    // Replace audio bytes on disk -> resume must fail with Conflict without calling ASR.
    write_stereo_wav(&audio_path, 16_000, 9_000, &[(500, 2_500)], &[(3_000, 6_000)]);
    let replaced_calls = Arc::new(Mutex::new(Vec::new()));
    let healthy = MockAsrProvider {
        fail_chunk_index: None,
        calls: Arc::clone(&replaced_calls),
    };
    let err = CaptureJobRunner::run_or_resume(
        &store,
        "job-integrity",
        &audio_path,
        "./meeting.m4a",
        &chunks,
        &healthy,
        &[],
    )
    .await
    .unwrap_err();
    assert!(matches!(err, CoreError::Conflict(_)), "got {err:?}");
    assert!(replaced_calls.lock().unwrap().is_empty());

    // Restore original bytes, keep same chunk count (3), but alter chunk 1 end_ms boundary -> Conflict!
    fs::write(&audio_path, &original_bytes).unwrap();
    let mut shifted_chunks = chunks.clone();
    shifted_chunks[1].end_ms += 100;
    let shifted_calls = Arc::new(Mutex::new(Vec::new()));
    let healthy_shifted = MockAsrProvider {
        fail_chunk_index: None,
        calls: Arc::clone(&shifted_calls),
    };
    let err = CaptureJobRunner::run_or_resume(
        &store,
        "job-integrity",
        &audio_path,
        "./meeting.m4a",
        &shifted_chunks,
        &healthy_shifted,
        &[],
    )
    .await
    .unwrap_err();
    assert!(matches!(err, CoreError::Conflict(_)), "got {err:?}");
    assert!(shifted_calls.lock().unwrap().is_empty());

    // slice_and_run_or_resume uses provider.max_chunk_bytes() and succeeds cleanly on matching job.
    let done = CaptureJobRunner::slice_and_run_or_resume(
        &store,
        "job-sliced-fresh",
        &audio_path,
        "./meeting.m4a",
        900,
        &healthy,
        &[],
    )
    .await
    .unwrap();
    assert_eq!(done.status, CaptureJobStatus::Completed);
    assert_eq!(done.audio_sha256, sha256_file(&audio_path));
}

#[cfg(unix)]
#[tokio::test]
async fn audio_capture_host_shutdown_waits_for_graceful_exit_and_kills_on_timeout() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let sentinel = tmp.path().join("finalized.txt");
    let graceful_script = tmp.path().join("mock-graceful.sh");
    fs::write(
        &graceful_script,
        format!(
            "#!/bin/sh\n\
             while IFS= read -r line; do\n\
               case \"$line\" in\n\
                 *'\"cmd\":\"stop\"'*) sleep 0.15; printf 'finalized' > '{}'; printf '{{\"event\":\"stopped\",\"output_path\":\"/tmp/m.m4a\",\"duration_sec\":1.0,\"channels\":2}}\\n'; exit 0 ;;\n\
               esac\n\
             done\n\
             sleep 0.15\n\
             printf 'finalized' > '{}'\n\
             exit 0\n",
            sentinel.display(),
            sentinel.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&graceful_script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&graceful_script, perms).unwrap();

    let host = AudioCaptureHost::spawn(&graceful_script)
        .unwrap()
        .with_shutdown_timeout(Duration::from_secs(3));
    let mut rx = host.subscribe();
    host.shutdown().await;

    assert_eq!(fs::read_to_string(&sentinel).unwrap(), "finalized");
    let stopped_evt = tokio::time::timeout(Duration::from_millis(500), rx.recv())
        .await
        .expect("stopped event received")
        .expect("broadcast ok");
    assert_eq!(
        stopped_evt,
        AudioEvent::Stopped {
            output_path: "/tmp/m.m4a".into(),
            duration_sec: 1.0,
            channels: 2,
        }
    );

    // Timeout fallback: hung child must be force-killed after shutdown_timeout.
    let hung_script = tmp.path().join("mock-hung.sh");
    fs::write(&hung_script, "#!/bin/sh\ntrap '' TERM\nsleep 30\n").unwrap();
    let mut perms = fs::metadata(&hung_script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&hung_script, perms).unwrap();

    let start = std::time::Instant::now();
    let hung_host = AudioCaptureHost::spawn(&hung_script)
        .unwrap()
        .with_shutdown_timeout(Duration::from_millis(200));
    hung_host.shutdown().await;
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "shutdown hung for {:?}",
        start.elapsed()
    );
}

#[test]
fn audio_host_protocol_encodes_commands_and_decodes_events() {
    let check_cmd = encode_command(&AudioCommand::CheckPermissions).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&check_cmd).unwrap(), json!({"cmd": "check_permissions"}));

    let start_cmd = encode_command(&AudioCommand::Start {
        output_path: "/tmp/m.m4a".into(),
        mode: CaptureMode::Both,
    })
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&start_cmd).unwrap(),
        json!({"cmd": "start", "output_path": "/tmp/m.m4a", "mode": "both"})
    );

    let stop_cmd = encode_command(&AudioCommand::Stop).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&stop_cmd).unwrap(), json!({"cmd": "stop"}));

    assert_eq!(
        decode_event(r#"{"event":"permissions","mic":"granted","system_audio":"not_determined"}"#).unwrap(),
        AudioEvent::Permissions {
            mic: PermissionState::Granted,
            system_audio: PermissionState::NotDetermined,
        }
    );
    assert_eq!(
        decode_event(r#"{"event":"level","mic_db":-18.5,"sys_db":-24.0,"elapsed_sec":12.5}"#).unwrap(),
        AudioEvent::Level {
            mic_db: -18.5,
            sys_db: -24.0,
            elapsed_sec: 12.5,
        }
    );
    assert_eq!(
        decode_event(r#"{"event":"stopped","output_path":"/tmp/m.m4a","duration_sec":120.4,"channels":2}"#).unwrap(),
        AudioEvent::Stopped {
            output_path: "/tmp/m.m4a".into(),
            duration_sec: 120.4,
            channels: 2,
        }
    );
    assert_eq!(
        decode_event(r#"{"event":"error","code":"microphone_denied","message":"TCC denied"}"#).unwrap(),
        AudioEvent::Error {
            code: "microphone_denied".into(),
            message: "TCC denied".into(),
        }
    );
}
