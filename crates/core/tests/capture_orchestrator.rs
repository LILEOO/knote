use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::routing::post;
use axum::{Json, Router};
use knote_core::capture::asr::{
    AsrFuture, AsrProvider, CaptureJobRunner, CaptureJobStatus, CaptureJobStore,
};
use knote_core::capture::audio_host::CaptureMode;
use knote_core::capture::doubao::{clean_doubao_transcript, DoubaoCleanOptions};
use knote_core::capture::orchestrator::{
    AsrProviderFactory, CaptureOrchestrator, ImportTranscriptReq, RecordingState,
};
use knote_core::capture::slicer::{AudioChunk, SpeakerTrack, TranscriptSegment};
use knote_core::proposal::types::CallerRole;
use knote_core::secrets::keychain::MemorySecretStore;
use knote_core::vault::service::GitignoreStatus;
use knote_core::{CoreApp, CoreError, CoreResult};
use serde_json::json;
use tempfile::TempDir;
use tokio::net::TcpListener;

fn seed_glossary(vault: &Path) {
    let dir = vault.join(".agent-kb");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("glossary.yaml"),
        r#"entries:
  - canonical: 星辰
    aliases:
      - 星尘
    description: 星辰项目标准名称
    project_id: 星辰平台
    kind: term
  - canonical: Jira
    aliases:
      - java
    description: 任务追踪系统
    kind: term
  - canonical: 陈工
    aliases:
      - 说话人 2
    description: 架构技术负责人
    project_id: 星辰平台
    kind: speaker
"#,
    )
    .unwrap();
}

const REALISTIC_DOUBAO_RAW: &str = r#"星辰项目现场沟通

00:00
今天我们核对星尘平台的后台域名切换方案，确保周五能顺利上线。

项目负责人  00:12
今天我们核对星尘平台的后台域名切换方案，确保周五能顺利上线。

@说话人 1  00:17
他这个网站，是不是有个后台呀？另外 javascript 这块不用改，但 java 任务流得同步。

00:17
他这个网站，是不是有个后台呀？另外 javascript 这块不用改，但 java 任务流得同步。

发言人2  01:05
对，我们把接口文档发到群里，下周再做一次完整压测。
"#;

#[test]
fn doubao_cleaner_deduplicates_untagged_blocks_and_applies_glossary_safely() {
    let tmp = TempDir::new().unwrap();
    seed_glossary(tmp.path());
    let core = CoreApp::new(tmp.path().to_path_buf(), vec![], vec![]).unwrap();

    let cleaned = clean_doubao_transcript(
        REALISTIC_DOUBAO_RAW,
        core.glossary(),
        &DoubaoCleanOptions {
            title: Some("现场对接与陈工沟通".into()),
            apply_glossary: true,
            project_id: Some("星辰平台".into()),
        },
    )
    .unwrap();

    // Untagged duplicates removed, tagged blocks preserved with normalized speakers & timestamps
    assert!(cleaned.removed_duplicates >= 2, "expected >=2 removed duplicates, got {}", cleaned.removed_duplicates);
    assert!(cleaned.markdown.contains("**项目负责人** `[00:12]`"), "markdown:\n{}", cleaned.markdown);
    assert!(cleaned.markdown.contains("**说话人 1** `[00:17]`"), "markdown:\n{}", cleaned.markdown);
    assert!(cleaned.markdown.contains("**陈工** `[01:05]`"), "speaker alias should map 说话人 2 -> 陈工:\n{}", cleaned.markdown);

    // Exact phrase appears only once (no interleaved duplicate left behind)
    assert_eq!(
        cleaned.markdown.matches("确保周五能顺利上线").count(),
        1,
        "duplicate paragraph should appear once:\n{}",
        cleaned.markdown
    );
    assert_eq!(
        cleaned.markdown.matches("是不是有个后台呀").count(),
        1,
        "duplicate paragraph should appear once:\n{}",
        cleaned.markdown
    );

    // Glossary term correction applied with ASCII word boundary protection
    assert!(!cleaned.markdown.contains("星尘"), "typo 星尘 should be corrected to 星辰:\n{}", cleaned.markdown);
    assert!(cleaned.markdown.contains("星辰平台"), "markdown:\n{}", cleaned.markdown);
    assert!(cleaned.markdown.contains("javascript"), "word boundary must protect javascript:\n{}", cleaned.markdown);
    assert!(cleaned.markdown.contains("Jira 任务流"), "standalone java should map to Jira:\n{}", cleaned.markdown);
    assert!(cleaned.glossary_hints.iter().any(|h| h.canonical == "星辰" && h.matched_alias == "星尘"));
    assert!(cleaned.glossary_hints.iter().any(|h| h.canonical == "Jira" && h.matched_alias == "java"));
}

#[test]
fn import_transcript_writes_single_clean_md_caches_raw_and_prunes_old_cache() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join("vault");
    let runtime = tmp.path().join("runtime");
    fs::create_dir_all(vault.join("星辰平台")).unwrap();
    fs::create_dir_all(runtime.join("import-cache")).unwrap();
    seed_glossary(&vault);

    // Seed an 8-day-old synthetic cache file that MUST be pruned on import.
    let stale_cache = runtime.join("import-cache/stale-8d.txt");
    fs::write(&stale_cache, "stale raw text").unwrap();
    let eight_days_ago = SystemTime::now() - Duration::from_secs(8 * 24 * 3600);
    let file = fs::File::options().write(true).open(&stale_cache).unwrap();
    file.set_modified(eight_days_ago).unwrap();
    drop(file);

    let shadow_db = runtime.join("shadow.sqlite");
    let core = CoreApp::with_runtime(
        vault.clone(),
        vec![],
        vec![],
        &shadow_db,
        runtime.clone(),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();

    // Preview does NOT write anything to Vault or import-cache
    let preview = core
        .capture()
        .preview_transcript(&ImportTranscriptReq {
            project_id: "星辰平台".into(),
            raw_text: REALISTIC_DOUBAO_RAW.into(),
            title: Some("豆包导入纪要".into()),
            apply_glossary: Some(true),
        })
        .unwrap();
    assert!(!vault.join("星辰平台/豆包导入纪要.md").exists());
    assert!(stale_cache.exists(), "preview must not mutate import-cache");
    assert!(preview.removed_duplicates >= 2);
    assert!(!preview.placement_in_subfolder);

    // Commit writes EXACTLY 1 clean .md inside Vault project dir, caches raw in import-cache/, prunes 8d file
    let res = core
        .capture()
        .import_transcript(ImportTranscriptReq {
            project_id: "星辰平台".into(),
            raw_text: REALISTIC_DOUBAO_RAW.into(),
            title: Some("豆包导入纪要".into()),
            apply_glossary: Some(true),
        })
        .unwrap();

    assert_eq!(res.path, "星辰平台/豆包导入纪要.md");
    assert!(vault.join(&res.path).exists());
    assert!(!stale_cache.exists(), "8-day-old import cache file must be purged");

    let cache_path = runtime.join("import-cache").join(format!("{}.txt", res.cache_id));
    assert!(cache_path.exists());
    assert_eq!(fs::read_to_string(&cache_path).unwrap(), REALISTIC_DOUBAO_RAW);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&cache_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "import-cache file must be 0600");
    }

    // Count files inside Vault project dir: MUST be strictly 1 clean .md (zero duplicate raw copy)
    let project_files: Vec<_> = fs::read_dir(vault.join("星辰平台"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(project_files, vec!["豆包导入纪要.md"]);

    // Second import with identical title MUST NOT overwrite silently (creates suffixed copy)
    let res2 = core
        .capture()
        .import_transcript(ImportTranscriptReq {
            project_id: "星辰平台".into(),
            raw_text: REALISTIC_DOUBAO_RAW.into(),
            title: Some("豆包导入纪要".into()),
            apply_glossary: Some(true),
        })
        .unwrap();
    assert_ne!(res2.path, res.path);
    assert!(vault.join(&res2.path).exists());
    assert!(vault.join(&res.path).exists());
}

#[test]
fn gitignore_audio_guard_is_confirm_gated_and_idempotent() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join("vault");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join(".gitignore"), "node_modules/\n.DS_Store").unwrap();

    let core = CoreApp::new(vault.clone(), vec![], vec![]).unwrap();

    let check = core.vault().ensure_audio_gitignore(false).unwrap();
    match check {
        GitignoreStatus::NeedsConfirmation { missing_patterns, .. } => {
            assert_eq!(missing_patterns, vec!["*.m4a".to_string(), "*.wav".to_string()]);
        }
        other => panic!("expected NeedsConfirmation, got {other:?}"),
    }
    // Without confirmation, .gitignore must remain untouched
    assert_eq!(
        fs::read_to_string(vault.join(".gitignore")).unwrap(),
        "node_modules/\n.DS_Store"
    );

    // With confirmation, appends cleanly with trailing newline
    let updated = core.vault().ensure_audio_gitignore(true).unwrap();
    match updated {
        GitignoreStatus::Updated { added_patterns, .. } => {
            assert_eq!(added_patterns, vec!["*.m4a".to_string(), "*.wav".to_string()]);
        }
        other => panic!("expected Updated, got {other:?}"),
    }
    let content = fs::read_to_string(vault.join(".gitignore")).unwrap();
    assert!(content.ends_with('\n'));
    assert_eq!(content.matches("*.m4a").count(), 1);
    assert_eq!(content.matches("*.wav").count(), 1);
    assert!(content.contains("node_modules/\n.DS_Store\n"));

    // Calling again is 100% idempotent
    let second = core.vault().ensure_audio_gitignore(true).unwrap();
    assert!(matches!(second, GitignoreStatus::AlreadyIgnored { .. }));
    let content_after = fs::read_to_string(vault.join(".gitignore")).unwrap();
    assert_eq!(content_after, content);
}

#[test]
fn placement_rule_uses_flat_for_up_to_5_files_and_audio_subfolder_for_more_than_5() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join("vault");
    let small_proj = vault.join("小项目");
    let big_proj = vault.join("大项目");
    fs::create_dir_all(&small_proj).unwrap();
    fs::create_dir_all(&big_proj).unwrap();

    // 3 non-hidden files + 1 hidden file -> count = 3 <= 5 -> flat
    for i in 1..=3 {
        fs::write(small_proj.join(format!("doc-{i}.md")), format!("# {i}")).unwrap();
    }
    fs::write(small_proj.join(".hidden"), "ignored").unwrap();

    // 6 non-hidden files -> count = 6 > 5 -> 录音/
    for i in 1..=6 {
        fs::write(big_proj.join(format!("doc-{i}.md")), format!("# {i}")).unwrap();
    }

    let core = CoreApp::new(vault.clone(), vec![], vec![]).unwrap();

    let p_small = core.capture().resolve_capture_dir("小项目").unwrap();
    assert!(p_small.flat);
    assert_eq!(p_small.dir_rel, "小项目");
    assert_eq!(p_small.existing_file_count, 3);

    let p_big = core.capture().resolve_capture_dir("大项目").unwrap();
    assert!(!p_big.flat);
    assert_eq!(p_big.dir_rel, "大项目/录音");
    assert_eq!(p_big.existing_file_count, 6);

    // Importing into >5-file project writes into <project>/录音/
    let imported = core
        .capture()
        .import_transcript(ImportTranscriptReq {
            project_id: "大项目".into(),
            raw_text: REALISTIC_DOUBAO_RAW.into(),
            title: Some("周会转写".into()),
            apply_glossary: Some(false),
        })
        .unwrap();
    assert_eq!(imported.path, "大项目/录音/周会转写.md");
    assert!(vault.join(&imported.path).exists());
}

struct FlakyMockProvider {
    fail_once: Arc<Mutex<bool>>,
}

impl AsrProvider for FlakyMockProvider {
    fn name(&self) -> &'static str {
        "mock"
    }

    fn transcribe_chunk<'a>(
        &'a self,
        chunk: &'a AudioChunk,
        _glossary_hints: &'a [String],
    ) -> AsrFuture<'a, Vec<TranscriptSegment>> {
        let fail_once = Arc::clone(&self.fail_once);
        let start_ms = chunk.start_ms;
        let end_ms = chunk.end_ms;
        let track = chunk.track;
        let label = chunk.speaker_label.clone();
        Box::pin(async move {
            let mut flag = fail_once.lock().unwrap();
            if *flag {
                *flag = false;
                return Err(CoreError::Upstream {
                    status: 503,
                    message: "transient network error".into(),
                });
            }
            Ok(vec![TranscriptSegment {
                start_ms,
                end_ms,
                track,
                speaker_label: label,
                text: "测试音频转写结果。".into(),
            }])
        })
    }
}

struct FlakyMockFactory {
    fail_once: Arc<Mutex<bool>>,
}

impl AsrProviderFactory for FlakyMockFactory {
    fn build(&self, _provider: Option<&str>) -> CoreResult<Arc<dyn AsrProvider>> {
        Ok(Arc::new(FlakyMockProvider {
            fail_once: Arc::clone(&self.fail_once),
        }))
    }

    fn configured_providers(&self) -> Vec<knote_core::capture::orchestrator::AsrProviderStatus> {
        vec![]
    }
}

fn write_stereo_wav(path: &Path, sample_rate: u32, duration_ms: u64) {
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
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&num_channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for frame in 0..total_frames {
        let t_sec = frame as f64 / f64::from(sample_rate);
        let l = ((t_sec * 440.0 * std::f64::consts::TAU).sin() * 0.4 * f64::from(i16::MAX)) as i16;
        let r = 0i16;
        out.extend_from_slice(&l.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
    }
    fs::write(path, out).unwrap();
}

#[cfg(unix)]
fn write_mock_audio_helper(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    // Reads JSONL commands; on `start`, records target path; on `stop`/EOF, emits a valid stereo WAV to target path and exits 0.
    let script = format!(
        r#"#!/usr/bin/env python3
import json, math, struct, sys, wave

out_path = None
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    cmd = json.loads(line)
    kind = cmd.get("cmd")
    if kind == "check_permissions":
        print(json.dumps({{"event": "permissions", "mic": "granted", "system_audio": "granted"}}), flush=True)
    elif kind == "start":
        out_path = cmd["output_path"]
        print(json.dumps({{"event": "level", "mic_db": -18.0, "sys_db": -40.0, "elapsed_sec": 0.2}}), flush=True)
    elif kind == "stop":
        if out_path:
            sr = 16000
            frames = sr // 2
            with wave.open(out_path, "wb") as wf:
                wf.setnchannels(2)
                wf.setsampwidth(2)
                wf.setframerate(sr)
                buf = bytearray()
                for i in range(frames):
                    s = int(math.sin(2.0 * math.pi * 440.0 * i / sr) * 12000)
                    buf += struct.pack("<hh", s, 0)
                wf.writeframes(buf)
        print(json.dumps({{"event": "stopped", "output_path": out_path or "", "duration_sec": 0.5, "channels": 2}}), flush=True)
        break
"#
    );
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn orchestrator_start_stop_transcribe_preserves_audio_on_failure_and_retries() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join("vault");
    let runtime = tmp.path().join("runtime");
    fs::create_dir_all(vault.join("项目甲")).unwrap();

    let helper_path = tmp.path().join("mock-knote-audio-capture");
    write_mock_audio_helper(&helper_path);

    let fail_once = Arc::new(Mutex::new(true));
    let factory = Arc::new(FlakyMockFactory {
        fail_once: Arc::clone(&fail_once),
    });

    let shadow_db = runtime.join("shadow.sqlite");
    let core = CoreApp::with_runtime(
        vault.clone(),
        vec![],
        vec![],
        &shadow_db,
        runtime.clone(),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    let orchestrator = CaptureOrchestrator::new(
        Arc::clone(core.guard()),
        Arc::clone(core.vault()),
        Arc::clone(core.graph()),
        Arc::clone(core.glossary()),
        core.events().clone(),
        runtime.clone(),
        Arc::new(MemorySecretStore::new()),
    )
    .with_helper_binary(helper_path)
    .with_asr_factory(factory);

    // Start recording
    let session = orchestrator
        .start_recording("项目甲", CaptureMode::Both)
        .await
        .unwrap();
    assert_eq!(session.project_id, "项目甲");
    assert!(session.audio_rel_path.starts_with("项目甲/"));

    // Stop & transcribe: first attempt fails with 503, MUST flush audio + report NeedsConfirmation (no silent .gitignore write) + persist Failed job
    let failed_job = orchestrator
        .stop_and_transcribe(&session.session_id, Some("mock"))
        .await
        .unwrap();
    assert_eq!(failed_job.status, CaptureJobStatus::Failed);
    assert!(failed_job.last_error.as_deref().unwrap_or("").contains("503"));
    assert!(failed_job.audio_path.exists(), "audio file must be preserved on ASR failure");
    assert!(
        matches!(
            failed_job.gitignore_status,
            Some(GitignoreStatus::NeedsConfirmation { .. })
        ),
        "stop_and_transcribe must return NeedsConfirmation without silently modifying .gitignore: {:?}",
        failed_job.gitignore_status
    );
    assert!(
        !vault.join(".gitignore").exists(),
        "stop_and_transcribe must not silently write .gitignore without explicit human confirmation"
    );

    // Retry succeeds from persisted checkpoint and writes paired transcript .md with audio frontmatter
    let done_job = orchestrator.retry_job(&failed_job.id, Some("mock")).await.unwrap();
    assert_eq!(done_job.status, CaptureJobStatus::Completed);
    let transcript_rel = done_job.transcript_path.expect("transcript_path should be populated");
    let md = fs::read_to_string(vault.join(&transcript_rel)).unwrap();
    assert!(md.contains("audio: ./"));
    assert!(md.contains("测试音频转写结果。"));
}

#[tokio::test]
async fn retry_job_recovers_after_missing_api_key_and_supports_zero_done_rechunking() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join("vault");
    let runtime = tmp.path().join("runtime");
    fs::create_dir_all(vault.join("项目甲")).unwrap();

    // Local mock OpenAI-compatible Whisper endpoint returning verbose_json
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock_server = tokio::spawn(async move {
        let app = Router::new().route(
            "/v1/audio/transcriptions",
            post(|| async {
                Json(json!({
                    "text": "配置密钥后重试成功。",
                    "segments": [{ "start": 0.0, "end": 0.5, "text": "配置密钥后重试成功。" }]
                }))
            }),
        );
        let _ = axum::serve(listener, app).await;
    });

    let helper_path = tmp.path().join("mock-knote-audio-capture");
    write_mock_audio_helper(&helper_path);

    let secrets = Arc::new(MemorySecretStore::new());
    let shadow_db = runtime.join("shadow.sqlite");
    let core = CoreApp::with_runtime(
        vault.clone(),
        vec![],
        vec![],
        &shadow_db,
        runtime.clone(),
        secrets.clone(),
    )
    .unwrap();
    let orchestrator = CaptureOrchestrator::new(
        Arc::clone(core.guard()),
        Arc::clone(core.vault()),
        Arc::clone(core.graph()),
        Arc::clone(core.glossary()),
        core.events().clone(),
        runtime.clone(),
        secrets,
    )
    .with_helper_binary(helper_path);

    // Stop without ANY ASR key -> fails cleanly with empty chunks: vec![]
    let session = orchestrator
        .start_recording("项目甲", CaptureMode::Both)
        .await
        .unwrap();
    let failed_job = orchestrator
        .stop_and_transcribe(&session.session_id, None)
        .await
        .unwrap();
    assert_eq!(failed_job.status, CaptureJobStatus::Failed);
    assert!(failed_job.chunks.is_empty(), "pre-slicing failure saves empty chunks");
    assert!(failed_job.audio_path.exists());

    // Now configure OpenAI-compatible key + local mock base_url and retry the SAME job ID
    orchestrator
        .set_asr_secret(
            "openai_whisper",
            "sk-test-local-only",
            None,
            Some(&format!("http://{addr}/v1")),
        )
        .unwrap();
    let retried = orchestrator
        .retry_job(&failed_job.id, Some("openai_whisper"))
        .await
        .unwrap();
    assert_eq!(
        retried.status,
        CaptureJobStatus::Completed,
        "retry_job must succeed instead of returning Conflict: {:?}",
        retried.last_error
    );
    let transcript_rel = retried.transcript_path.expect("transcript_path should exist");
    let md = fs::read_to_string(vault.join(&transcript_rel)).unwrap();
    assert!(md.contains("audio: ./"));
    assert!(md.contains("配置密钥后重试成功。"));

    // Verify CaptureJobRunner still rejects boundary shift when >=1 chunk IS already completed
    let wav_path = vault.join("项目甲/guard.wav");
    write_stereo_wav(&wav_path, 16000, 500);
    let store = CaptureJobStore::new(runtime.join("runner-guard"));
    let chunk_a = AudioChunk {
        index: 0,
        track: SpeakerTrack::Me,
        speaker_label: "我".into(),
        start_ms: 0,
        end_ms: 200,
        sample_rate: 16000,
        wav_bytes: vec![0; 64],
        source_path: Some(wav_path.clone()),
    };
    let chunk_b = AudioChunk {
        index: 1,
        track: SpeakerTrack::Other,
        speaker_label: "对方".into(),
        start_ms: 200,
        end_ms: 500,
        sample_rate: 16000,
        wav_bytes: vec![0; 64],
        source_path: Some(wav_path.clone()),
    };
    let flaky = FlakyMockProvider {
        fail_once: Arc::new(Mutex::new(false)),
    };
    let _ = CaptureJobRunner::run_or_resume(
        &store,
        "job-partial",
        &wav_path,
        "./guard.wav",
        &[chunk_a, chunk_b.clone()],
        &flaky,
        &[],
    )
    .await
    .unwrap();
    // Shift boundary after completed checkpoint -> MUST fail with Conflict
    let mut shifted = chunk_b;
    shifted.start_ms = 123;
    let err = CaptureJobRunner::run_or_resume(
        &store,
        "job-partial",
        &wav_path,
        "./guard.wav",
        &[shifted],
        &flaky,
        &[],
    )
    .await
    .unwrap_err();
    assert!(matches!(err, CoreError::Conflict(_)));

    mock_server.abort();
}

#[cfg(unix)]
fn write_crashing_audio_helper(path: &Path, emit_error_event: bool) {
    use std::os::unix::fs::PermissionsExt;
    let tail = if emit_error_event {
        r#"print(json.dumps({"event": "error", "code": "device_lost", "message": "audio device disconnected"}), flush=True)"#
    } else {
        "sys.exit(1)"
    };
    let script = format!(
        r#"#!/usr/bin/env python3
import json, sys, time

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    cmd = json.loads(line)
    if cmd.get("cmd") == "start":
        print(json.dumps({{"event": "level", "mic_db": -20.0, "sys_db": -30.0, "elapsed_sec": 0.1}}), flush=True)
        time.sleep(0.35)
        {tail}
        break
"#
    );
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn orchestrator_clears_active_slot_after_async_helper_error_or_unexpected_exit() {
    for emit_error_event in [true, false] {
        let tmp = TempDir::new().unwrap();
        let vault = tmp.path().join("vault");
        let runtime = tmp.path().join("runtime");
        fs::create_dir_all(vault.join("项目甲")).unwrap();

        let helper_path = tmp.path().join("crash-helper");
        write_crashing_audio_helper(&helper_path, emit_error_event);

        let shadow_db = runtime.join("shadow.sqlite");
        let core = CoreApp::with_runtime(
            vault.clone(),
            vec![],
            vec![],
            &shadow_db,
            runtime.clone(),
            Arc::new(MemorySecretStore::new()),
        )
        .unwrap();
        let orchestrator = CaptureOrchestrator::new(
            Arc::clone(core.guard()),
            Arc::clone(core.vault()),
            Arc::clone(core.graph()),
            Arc::clone(core.glossary()),
            core.events().clone(),
            runtime.clone(),
            Arc::new(MemorySecretStore::new()),
        )
        .with_helper_binary(helper_path);

        let first = orchestrator
            .start_recording("项目甲", CaptureMode::Both)
            .await
            .unwrap();

        // Wait past the 350ms async crash/error window until state resets to Idle
        let mut recovered = false;
        for _ in 0..30 {
            if orchestrator.recording_status().state == RecordingState::Idle {
                recovered = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            recovered,
            "state must return to Idle after async helper failure (emit_error_event={emit_error_event})"
        );

        // Subsequent start_recording MUST succeed (never permanently locked with Conflict)
        let second = orchestrator
            .start_recording("项目甲", CaptureMode::Both)
            .await
            .expect("second start_recording should succeed after helper failure");
        assert_ne!(second.session_id, first.session_id);
        let _ = orchestrator.stop_and_transcribe(&second.session_id, None).await;
    }
}

#[test]
fn doubao_cleaner_scopes_glossary_entries_by_project_id() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path();
    fs::create_dir_all(vault.join(".agent-kb")).unwrap();
    fs::write(
        vault.join(".agent-kb/glossary.yaml"),
        r#"entries:
  - canonical: 星辰
    aliases:
      - 星尘
    project_id: 项目A
    kind: term
  - canonical: Jira
    aliases:
      - java
    kind: term
"#,
    )
    .unwrap();
    let core = CoreApp::new(vault.to_path_buf(), vec![], vec![]).unwrap();
    let raw = "项目负责人  00:12\n今天确认星尘任务和 java 流程。\n";

    let res_a = clean_doubao_transcript(
        raw,
        core.glossary(),
        &DoubaoCleanOptions {
            title: Some("A".into()),
            apply_glossary: true,
            project_id: Some("项目A".into()),
        },
    )
    .unwrap();
    assert!(res_a.markdown.contains("星辰任务"), "project A alias must apply in A");
    assert!(res_a.markdown.contains("Jira 流程"), "global alias must apply in A");

    let res_b = clean_doubao_transcript(
        raw,
        core.glossary(),
        &DoubaoCleanOptions {
            title: Some("B".into()),
            apply_glossary: true,
            project_id: Some("项目B".into()),
        },
    )
    .unwrap();
    assert!(res_b.markdown.contains("星尘任务"), "project A alias MUST NOT bleed into project B");
    assert!(!res_b.markdown.contains("星辰任务"));
    assert!(res_b.markdown.contains("Jira 流程"), "global alias must still apply in B");
}

#[test]
fn read_asset_range_streams_exact_slice_from_disk() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path();
    fs::create_dir_all(vault.join("proj")).unwrap();
    let payload: Vec<u8> = (0..1024).map(|i| (i % 251) as u8).collect();
    fs::write(vault.join("proj/stream.m4a"), &payload).unwrap();

    let core = CoreApp::new(vault.to_path_buf(), vec![], vec![]).unwrap();
    let range = core.vault().read_asset_range("proj/stream.m4a", 100, 149).unwrap();
    assert_eq!(range.total_size, 1024);
    assert_eq!(range.start, 100);
    assert_eq!(range.end_inclusive, 149);
    assert_eq!(range.bytes, payload[100..=149]);

    let meta = core.vault().inspect_asset_meta("proj/stream.m4a").unwrap();
    assert_eq!(meta.total_size, 1024);
    assert_eq!(meta.mime_type, "audio/mp4");
}

#[tokio::test]
async fn tool_registry_acl_blocks_sleep_agent_from_mutating_capture_tools() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join("vault");
    fs::create_dir_all(vault.join("项目甲")).unwrap();
    let core = CoreApp::new(vault.clone(), vec![], vec![]).unwrap();
    let tools = core.tools();

    // SleepAgent may read recording_status
    let status = tools.dispatch(CallerRole::SleepAgent, "capture.recording_status", json!({})).unwrap();
    assert_eq!(status["state"], "idle");

    // SleepAgent MUST be rejected from import_transcript, recording_start, recording_stop, transcribe_audio
    let err = tools
        .dispatch(
            CallerRole::SleepAgent,
            "capture.import_transcript",
            json!({ "project_id": "项目甲", "raw_text": REALISTIC_DOUBAO_RAW }),
        )
        .unwrap_err();
    assert!(matches!(err, CoreError::AccessDenied(_)));

    let err_start = tools
        .dispatch_async(
            CallerRole::SleepAgent,
            "capture.recording_start",
            json!({ "project_id": "项目甲", "mode": "both" }),
        )
        .await
        .unwrap_err();
    assert!(matches!(err_start, CoreError::AccessDenied(_)));

    let err_stop = tools
        .dispatch_async(
            CallerRole::SleepAgent,
            "capture.recording_stop",
            json!({ "session_id": "s-1" }),
        )
        .await
        .unwrap_err();
    assert!(matches!(err_stop, CoreError::AccessDenied(_)));

    // Direct transcribe_audio on a synthetic WAV fails closed for SleepAgent
    let wav_path = vault.join("项目甲/sample.wav");
    write_stereo_wav(&wav_path, 16000, 400);
    let err_tr = tools
        .dispatch_async(
            CallerRole::SleepAgent,
            "capture.transcribe_audio",
            json!({ "audio_rel_path": "项目甲/sample.wav" }),
        )
        .await
        .unwrap_err();
    assert!(matches!(err_tr, CoreError::AccessDenied(_)));

    // InteractiveAgent CAN import_transcript cleanly
    let imported = tools
        .dispatch(
            CallerRole::InteractiveAgent,
            "capture.import_transcript",
            json!({ "project_id": "项目甲", "raw_text": REALISTIC_DOUBAO_RAW, "title": "agent导入" }),
        )
        .unwrap();
    assert_eq!(imported["path"], "项目甲/agent导入.md");
}

#[tokio::test]
async fn retry_job_with_unconfigured_provider_preserves_existing_chunk_checkpoints() {
    use knote_core::capture::asr::{CaptureJob, ChunkCheckpoint};
    use knote_core::vault::service::sha256_hex;

    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join("vault");
    let runtime = tmp.path().join("runtime");
    fs::create_dir_all(vault.join("项目甲")).unwrap();

    let wav_path = vault.join("项目甲/partial.wav");
    write_stereo_wav(&wav_path, 16000, 600);
    let wav_path = fs::canonicalize(vault.join("项目甲/partial.wav")).unwrap();
    let wav_sha = sha256_hex(&fs::read(&wav_path).unwrap());

    let shadow_db = runtime.join("shadow.sqlite");
    let secrets = Arc::new(MemorySecretStore::new());
    let core = CoreApp::with_runtime(
        vault.clone(),
        vec![],
        vec![],
        &shadow_db,
        runtime.clone(),
        secrets.clone(),
    )
    .unwrap();
    let orchestrator = CaptureOrchestrator::new(
        Arc::clone(core.guard()),
        Arc::clone(core.vault()),
        Arc::clone(core.graph()),
        Arc::clone(core.glossary()),
        core.events().clone(),
        runtime.clone(),
        secrets,
    );

    let store = CaptureJobStore::new(runtime.join("capture-jobs"));
    let saved_chunk = ChunkCheckpoint {
        index: 0,
        track: SpeakerTrack::Me,
        start_ms: 0,
        end_ms: 300,
        completed: true,
        segments: vec![TranscriptSegment {
            start_ms: 0,
            end_ms: 300,
            track: SpeakerTrack::Me,
            speaker_label: "我".into(),
            text: "已完成的切片文本。".into(),
        }],
        error: None,
    };
    let seeded = CaptureJob {
        id: "job-keep-chunks".into(),
        audio_path: wav_path,
        audio_rel_path: "./partial.wav".into(),
        audio_sha256: wav_sha,
        status: CaptureJobStatus::Failed,
        chunks: vec![saved_chunk.clone()],
        last_error: Some("previous 503".into()),
        markdown: None,
        transcript_path: None,
        provider: Some("gemini".into()),
        gitignore_status: None,
        updated_at_ms: 1,
    };
    store.save(&seeded).unwrap();

    // Retry with unconfigured provider (no keys in MemorySecretStore).
    let after = orchestrator
        .retry_job("job-keep-chunks", Some("gemini"))
        .await
        .unwrap();
    assert_eq!(after.status, CaptureJobStatus::Failed);
    assert_eq!(after.provider.as_deref(), Some("gemini"));
    assert!(after.last_error.is_some());
    assert_eq!(
        after.chunks,
        vec![saved_chunk.clone()],
        "existing chunk checkpoints must be preserved on unconfigured-provider retry"
    );

    let reloaded = store.load("job-keep-chunks").unwrap();
    assert_eq!(reloaded.chunks, vec![saved_chunk]);
    assert!(reloaded.updated_at_ms > 1);
}

#[tokio::test]
async fn capture_orchestrator_blocks_embedded_code_repo_without_orphan_cache() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join("vault");
    let runtime = tmp.path().join("runtime");
    let embedded_repo = vault.join("项目甲/app-repo");
    fs::create_dir_all(embedded_repo.join(".git")).unwrap();
    fs::create_dir_all(embedded_repo.join("src")).unwrap();
    fs::write(embedded_repo.join("src/main.rs"), "fn main() {}\n").unwrap();

    let shadow_db = runtime.join("shadow.sqlite");
    let core = CoreApp::with_runtime(
        vault.clone(),
        vec![],
        vec![],
        &shadow_db,
        runtime.clone(),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();

    // Register space so EmbeddedRepoIndex discovers 项目甲/app-repo
    core.projects()
        .upsert_space(
            CallerRole::HumanUI,
            knote_core::UpsertSpaceReq {
                space_id: Some("space-a".into()),
                vault_dir: "项目甲".into(),
                display_name: Some("项目甲".into()),
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    assert!(core.embedded_index().is_embedded_repo_path("项目甲/app-repo"));

    let req = ImportTranscriptReq {
        project_id: "项目甲/app-repo".into(),
        raw_text: "说话人 1 00:00:01\n这是代码仓里的测试文本。".into(),
        title: Some("不应写入".into()),
        apply_glossary: Some(false),
    };

    // 1. preview_transcript must reject embedded repo path
    let preview_err = core.capture().preview_transcript(&req);
    assert!(
        matches!(preview_err, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for preview_transcript inside embedded repo, got {preview_err:?}"
    );

    // 2. import_transcript must reject BEFORE writing import-cache/
    let import_err = core.capture().import_transcript(ImportTranscriptReq {
        project_id: "项目甲/app-repo/src".into(),
        ..req.clone()
    });
    assert!(
        matches!(import_err, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for import_transcript inside embedded repo subdir, got {import_err:?}"
    );
    let cache_dir = core.capture().import_cache_dir();
    if cache_dir.is_dir() {
        let cached_files: Vec<_> = fs::read_dir(&cache_dir)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(
            cached_files.is_empty(),
            "import_transcript left orphan files in import-cache/: {cached_files:?}"
        );
    }

    // 3. start_recording must reject embedded repo path before creating audio files
    let rec_err = core
        .capture()
        .start_recording("项目甲/app-repo", CaptureMode::Both)
        .await;
    assert!(
        matches!(rec_err, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for start_recording inside embedded repo, got {rec_err:?}"
    );
}
