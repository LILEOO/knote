use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{broadcast, watch, Mutex};
use tokio::task::JoinHandle;

use crate::error::{CoreError, CoreResult};

pub const AUDIO_CAPTURE_BINARY_NAME: &str = "knote-audio-capture";
pub const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMode {
    Both,
    Mic,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionState {
    Granted,
    Denied,
    NotDetermined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum AudioCommand {
    CheckPermissions,
    Start {
        output_path: String,
        mode: CaptureMode,
    },
    Stop,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AudioEvent {
    Permissions {
        mic: PermissionState,
        system_audio: PermissionState,
    },
    Level {
        mic_db: f32,
        sys_db: f32,
        elapsed_sec: f64,
    },
    Stopped {
        output_path: String,
        duration_sec: f64,
        channels: u32,
    },
    Error {
        code: String,
        message: String,
    },
}

pub fn encode_command(cmd: &AudioCommand) -> CoreResult<String> {
    Ok(serde_json::to_string(cmd)?)
}

pub fn decode_event(line: &str) -> CoreResult<AudioEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput("empty audio event line".into()));
    }
    Ok(serde_json::from_str(trimmed)?)
}

/// Resolves the `knote-audio-capture` sidecar binary owned by `Knote.app`.
pub fn resolve_helper_binary(preferred: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = preferred {
        if path.is_file() {
            return Some(path.to_path_buf());
        }
    }
    if let Ok(env_path) = std::env::var("KNOTE_AUDIO_CAPTURE_BIN") {
        let candidate = PathBuf::from(env_path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(AUDIO_CAPTURE_BINARY_NAME);
            if sibling.is_file() {
                return Some(sibling);
            }
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            {
                let triple_sibling = dir.join(format!("{AUDIO_CAPTURE_BINARY_NAME}-aarch64-apple-darwin"));
                if triple_sibling.is_file() {
                    return Some(triple_sibling);
                }
            }
            #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
            {
                let triple_sibling = dir.join(format!("{AUDIO_CAPTURE_BINARY_NAME}-x86_64-apple-darwin"));
                if triple_sibling.is_file() {
                    return Some(triple_sibling);
                }
            }
        }
    }
    let dev_release = PathBuf::from("sidecars/audio-capture/.build/release").join(AUDIO_CAPTURE_BINARY_NAME);
    if dev_release.is_file() {
        return Some(dev_release);
    }
    None
}

/// Host-owned JSONL bridge to the Swift 6 `knote-audio-capture` helper binary.
/// Must only be instantiated by `Knote.app` so TCC grants remain scoped to `dev.knote.app`.
pub struct AudioCaptureHost {
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    child: Arc<Mutex<Child>>,
    events: broadcast::Sender<AudioEvent>,
    exit_rx: watch::Receiver<bool>,
    reader_task: Option<JoinHandle<()>>,
    shutdown_timeout: Duration,
}

impl AudioCaptureHost {
    pub fn spawn(binary_path: &Path) -> CoreResult<Self> {
        if !binary_path.is_file() {
            return Err(CoreError::NotFound(format!(
                "audio capture helper not found: {}",
                binary_path.display()
            )));
        }

        let mut child = Command::new(binary_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| CoreError::Internal(format!("failed to spawn audio helper: {e}")))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| CoreError::Internal("audio helper stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| CoreError::Internal("audio helper stdout unavailable".into()))?;
        let stderr = child.stderr.take();

        let (events, _) = broadcast::channel(128);
        let events_tx = events.clone();
        let (exit_tx, exit_rx) = watch::channel(false);

        let reader_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line.trim().is_empty() {
                    continue;
                }
                match decode_event(&line) {
                    Ok(evt) => {
                        let _ = events_tx.send(evt);
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "ignored malformed JSONL line from audio helper");
                    }
                }
            }
            let _ = exit_tx.send(true);
        });

        if let Some(stderr_pipe) = stderr {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr_pipe).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(target: "knote_audio_capture", "{line}");
                }
            });
        }

        Ok(Self {
            stdin: Arc::new(Mutex::new(Some(stdin))),
            child: Arc::new(Mutex::new(child)),
            events,
            exit_rx,
            reader_task: Some(reader_task),
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
        })
    }

    pub fn with_shutdown_timeout(mut self, timeout: Duration) -> Self {
        self.shutdown_timeout = timeout;
        self
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AudioEvent> {
        self.events.subscribe()
    }

    /// Signals `true` as soon as the helper process closes stdout (normal exit or unexpected crash).
    pub fn subscribe_exit(&self) -> watch::Receiver<bool> {
        self.exit_rx.clone()
    }

    pub async fn send_command(&self, command: &AudioCommand) -> CoreResult<()> {
        let mut line = encode_command(command)?;
        line.push('\n');
        let mut stdin_guard = self.stdin.lock().await;
        let stdin = stdin_guard
            .as_mut()
            .ok_or_else(|| CoreError::Internal("audio helper stdin already closed".into()))?;
        stdin.write_all(line.as_bytes()).await.map_err(CoreError::Io)?;
        stdin.flush().await.map_err(CoreError::Io)?;
        Ok(())
    }

    pub async fn check_permissions(&self) -> CoreResult<()> {
        self.send_command(&AudioCommand::CheckPermissions).await
    }

    pub async fn start_recording(&self, output_path: &Path, mode: CaptureMode) -> CoreResult<()> {
        self.send_command(&AudioCommand::Start {
            output_path: output_path.to_string_lossy().into_owned(),
            mode,
        })
        .await
    }

    pub async fn stop_recording(&self) -> CoreResult<()> {
        self.send_command(&AudioCommand::Stop).await
    }

    /// Sends `stop`, closes `stdin` (triggering EOF finalization in the helper),
    /// and waits up to `shutdown_timeout` for graceful exit so `.m4a` `moov` atoms finalize
    /// intact. Falls back to `SIGKILL` only if the helper fails to exit before the deadline.
    pub async fn shutdown(mut self) {
        let _ = self.stop_recording().await;
        {
            let mut stdin_guard = self.stdin.lock().await;
            drop(stdin_guard.take());
        }
        {
            let mut child = self.child.lock().await;
            match tokio::time::timeout(self.shutdown_timeout, child.wait()).await {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "error waiting for audio helper graceful exit");
                }
                Err(_) => {
                    tracing::warn!(
                        timeout_ms = self.shutdown_timeout.as_millis() as u64,
                        "audio helper did not exit within shutdown timeout; forcing kill"
                    );
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
            }
        }
        if let Some(task) = self.reader_task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(1), task).await;
        }
    }
}
