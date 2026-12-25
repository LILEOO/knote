use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HOST};
use hyper::Request;
use hyper_util::rt::TokioIo;
use knote_core::{HumanRuntimeInfo, RuntimeInfo, HUMAN_RUNTIME_JSON_NAME, RUNTIME_JSON_NAME};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use tokio::net::UnixStream;

pub fn default_runtime_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("KNOTE_RUNTIME_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    dirs::data_dir()
        .map(|d| d.join("Knote"))
        .unwrap_or_else(|| PathBuf::from("/tmp/knote-runtime"))
}

pub struct UdsClient {
    runtime_dir: PathBuf,
    no_autolaunch: bool,
}

impl UdsClient {
    pub fn new(runtime_dir: PathBuf, no_autolaunch: bool) -> Self {
        Self {
            runtime_dir,
            no_autolaunch,
        }
    }

    pub async fn get_json(&self, path_and_query: &str) -> Result<serde_json::Value, String> {
        let info = self.ensure_running().await?;
        let (status, body) = send_uds_request(
            &info.socket_path,
            &info.bearer_token,
            "GET",
            path_and_query,
            None,
            None,
        )
        .await?;
        parse_json_response(status, &body)
    }

    pub async fn post_json(
        &self,
        path_and_query: &str,
        payload: Option<&serde_json::Value>,
        caller_header: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        let info = self.ensure_running().await?;
        let body_bytes = match payload {
            Some(val) => Some(
                serde_json::to_vec(val)
                    .map_err(|e| format!("failed to serialize request body: {e}"))?,
            ),
            None => None,
        };
        let (status, body) = send_uds_request(
            &info.socket_path,
            &info.bearer_token,
            "POST",
            path_and_query,
            body_bytes,
            caller_header,
        )
        .await?;
        parse_json_response(status, &body)
    }

    pub async fn post_mcp(
        &self,
        payload: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, String> {
        // Strictly uses agent-scoped runtime.json token; never reads human-runtime.json.
        let info = self.ensure_running().await?;
        let body_bytes = serde_json::to_vec(payload)
            .map_err(|e| format!("failed to serialize MCP payload: {e}"))?;
        let (status, body) = send_uds_request(
            &info.socket_path,
            &info.bearer_token,
            "POST",
            "/api/v1/mcp",
            Some(body_bytes),
            Some("mcp"),
        )
        .await?;
        if status == 204 || body.is_empty() {
            return Ok(None);
        }
        let parsed = parse_json_response(status, &body)?;
        Ok(Some(parsed))
    }

    pub async fn post_json_as_human(
        &self,
        path_and_query: &str,
        payload: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, String> {
        let _ = self.ensure_running().await?;
        let human_info = read_human_runtime_info(&self.runtime_dir)?;
        let body_bytes = match payload {
            Some(val) => Some(
                serde_json::to_vec(val)
                    .map_err(|e| format!("failed to serialize request body: {e}"))?,
            ),
            None => None,
        };
        let (status, body) = send_uds_request(
            &human_info.socket_path,
            &human_info.human_token,
            "POST",
            path_and_query,
            body_bytes,
            Some("human"),
        )
        .await?;
        parse_json_response(status, &body)
    }

    pub fn encode_query_value(value: &str) -> String {
        utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
    }

    async fn ensure_running(&self) -> Result<RuntimeInfo, String> {
        if let Ok(info) = self.read_and_probe().await {
            return Ok(info);
        }

        if self.no_autolaunch {
            return Err(format!(
                "Knote host is not running at '{}' (--no-autolaunch specified)",
                self.runtime_dir.join(RUNTIME_JSON_NAME).display()
            ));
        }

        #[cfg(target_os = "macos")]
        {
            let status = Command::new("open")
                .args(["-g", "-j", "-a", "Knote", "--args", "--background"])
                .status()
                .map_err(|e| format!("failed to launch Knote.app: {e}"))?;
            if !status.success() {
                return Err("failed to auto-launch Knote.app (exit non-zero)".into());
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            return Err("Knote host is not running and auto-launch is only supported on macOS".into());
        }

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(info) = self.read_and_probe().await {
                return Ok(info);
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }

        Err(format!(
            "timed out waiting for Knote host at '{}'",
            self.runtime_dir.join(RUNTIME_JSON_NAME).display()
        ))
    }

    async fn read_and_probe(&self) -> Result<RuntimeInfo, String> {
        let info = read_runtime_info(&self.runtime_dir)?;
        let (status, _) = send_uds_request(
            &info.socket_path,
            &info.bearer_token,
            "GET",
            "/api/v1/health",
            None,
            None,
        )
        .await?;
        if status == 200 {
            Ok(info)
        } else {
            Err(format!("health probe returned HTTP {status}"))
        }
    }
}

fn read_runtime_info(runtime_dir: &Path) -> Result<RuntimeInfo, String> {
    let path = runtime_dir.join(RUNTIME_JSON_NAME);
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid runtime.json: {e}"))
}

fn read_human_runtime_info(runtime_dir: &Path) -> Result<HumanRuntimeInfo, String> {
    let path = runtime_dir.join(HUMAN_RUNTIME_JSON_NAME);
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid human-runtime.json: {e}"))
}

fn parse_json_response(status: u16, body: &[u8]) -> Result<serde_json::Value, String> {
    let parsed: serde_json::Value = serde_json::from_slice(body)
        .map_err(|e| format!("invalid JSON response (HTTP {status}): {e}"))?;
    if status >= 400 {
        let msg = parsed
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("request failed");
        return Err(format!("HTTP {status}: {msg}"));
    }
    Ok(parsed)
}

async fn send_uds_request(
    socket_path: &Path,
    token: &str,
    method: &str,
    path_and_query: &str,
    body_bytes: Option<Vec<u8>>,
    caller_header: Option<&str>,
) -> Result<(u16, Vec<u8>), String> {
    let stream = UnixStream::connect(socket_path)
        .await
        .map_err(|e| format!("failed to connect UDS '{}': {e}", socket_path.display()))?;
    let io = TokioIo::new(stream);

    let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(|e| format!("UDS HTTP handshake failed: {e}"))?;

    tokio::spawn(async move {
        let _ = conn.await;
    });

    let mut builder = Request::builder()
        .method(method)
        .uri(path_and_query)
        .header(HOST, "localhost")
        .header(AUTHORIZATION, format!("Bearer {token}"));
    if let Some(caller) = caller_header {
        builder = builder.header("X-Knote-Caller", caller);
    }
    let body = if let Some(bytes) = body_bytes {
        builder = builder.header(CONTENT_TYPE, "application/json");
        Full::new(Bytes::from(bytes))
    } else {
        Full::new(Bytes::new())
    };
    let req = builder
        .body(body)
        .map_err(|e| format!("failed to build request: {e}"))?;

    let res = sender
        .send_request(req)
        .await
        .map_err(|e| format!("UDS request failed: {e}"))?;
    let status = res.status().as_u16();
    let collected = res
        .into_body()
        .collect()
        .await
        .map_err(|e| format!("failed to read response body: {e}"))?;
    Ok((status, collected.to_bytes().to_vec()))
}
