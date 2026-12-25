use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::capture::asr::redact_secret;
use crate::error::{CoreError, CoreResult};
use crate::secrets::keychain::SecretStore;

pub const LLM_CONFIG_NAME: &str = "llm-config.json";
pub const SECRET_KEY_OPENAI_LLM: &str = "llm.openai.api_key";
pub const SECRET_KEY_GEMINI_LLM: &str = "llm.gemini.api_key";

pub const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_OPENAI_MODEL: &str = "gpt-4o-mini";
pub const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-2.5-flash";

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LlmProviderKind {
    #[default]
    OpenAiCompatible,
    Gemini,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LlmConfig {
    #[serde(default)]
    pub active_provider: LlmProviderKind,
    #[serde(default = "default_openai_base_url")]
    pub openai_base_url: String,
    #[serde(default = "default_openai_model")]
    pub openai_model: String,
    #[serde(default = "default_gemini_base_url")]
    pub gemini_base_url: String,
    #[serde(default = "default_gemini_model")]
    pub gemini_model: String,
}

fn default_openai_base_url() -> String {
    DEFAULT_OPENAI_BASE_URL.to_string()
}
fn default_openai_model() -> String {
    DEFAULT_OPENAI_MODEL.to_string()
}
fn default_gemini_base_url() -> String {
    DEFAULT_GEMINI_BASE_URL.to_string()
}
fn default_gemini_model() -> String {
    DEFAULT_GEMINI_MODEL.to_string()
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            active_provider: LlmProviderKind::OpenAiCompatible,
            openai_base_url: default_openai_base_url(),
            openai_model: default_openai_model(),
            gemini_base_url: default_gemini_base_url(),
            gemini_model: default_gemini_model(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LlmStatus {
    pub active_provider: LlmProviderKind,
    pub openai_base_url: String,
    pub openai_model: String,
    pub openai_key_configured: bool,
    pub gemini_base_url: String,
    pub gemini_model: String,
    pub gemini_key_configured: bool,
    pub ready: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LlmRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmMessage {
    pub role: LlmRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<LlmToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone)]
pub struct LlmRequest {
    pub system: String,
    pub messages: Vec<LlmMessage>,
    pub tools: Vec<LlmToolDef>,
}

#[derive(Debug, Clone)]
pub struct LlmResponse {
    pub text: String,
    pub tool_calls: Vec<LlmToolCall>,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait LlmProvider: Send + Sync {
    fn complete<'a>(&'a self, req: &'a LlmRequest) -> BoxFuture<'a, CoreResult<LlmResponse>>;
}

pub struct OpenAiCompatibleProvider {
    client: Client,
    base_url: String,
    model: String,
    api_key: Option<String>,
}

impl OpenAiCompatibleProvider {
    pub fn new(base_url: String, model: String, api_key: Option<String>) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(90))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            client,
            base_url,
            model,
            api_key: api_key.filter(|k| !k.trim().is_empty()),
        }
    }

    fn endpoint(&self) -> String {
        let base = self.base_url.trim().trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }
}

impl LlmProvider for OpenAiCompatibleProvider {
    fn complete<'a>(&'a self, req: &'a LlmRequest) -> BoxFuture<'a, CoreResult<LlmResponse>> {
        Box::pin(async move {
            // OpenAI-compatible APIs require tool names matching `^[a-zA-Z0-9_-]{1,64}$`.
            // Map canonical dotted names (`.` -> `__`) deterministically per request.
            let mut canonical_to_wire: HashMap<String, String> = HashMap::new();
            let mut wire_to_canonical: HashMap<String, String> = HashMap::new();
            for t in &req.tools {
                let wire = encode_openai_tool_name(&t.name);
                canonical_to_wire.insert(t.name.clone(), wire.clone());
                wire_to_canonical.insert(wire, t.name.clone());
            }

            let mut msgs: Vec<Value> = Vec::with_capacity(req.messages.len() + 1);
            if !req.system.trim().is_empty() {
                msgs.push(json!({ "role": "system", "content": req.system }));
            }
            for m in &req.messages {
                match m.role {
                    LlmRole::System => {
                        msgs.push(json!({ "role": "system", "content": m.content }));
                    }
                    LlmRole::User => {
                        msgs.push(json!({ "role": "user", "content": m.content }));
                    }
                    LlmRole::Assistant => {
                        if m.tool_calls.is_empty() {
                            msgs.push(json!({ "role": "assistant", "content": m.content }));
                        } else {
                            let tc: Vec<Value> = m
                                .tool_calls
                                .iter()
                                .map(|c| {
                                    let wire = canonical_to_wire
                                        .get(&c.name)
                                        .cloned()
                                        .unwrap_or_else(|| encode_openai_tool_name(&c.name));
                                    wire_to_canonical
                                        .entry(wire.clone())
                                        .or_insert_with(|| c.name.clone());
                                    json!({
                                        "id": c.id,
                                        "type": "function",
                                        "function": {
                                            "name": wire,
                                            "arguments": serde_json::to_string(&c.arguments).unwrap_or_else(|_| "{}".into())
                                        }
                                    })
                                })
                                .collect();
                            msgs.push(json!({
                                "role": "assistant",
                                "content": if m.content.is_empty() { Value::Null } else { Value::String(m.content.clone()) },
                                "tool_calls": tc
                            }));
                        }
                    }
                    LlmRole::Tool => {
                        msgs.push(json!({
                            "role": "tool",
                            "tool_call_id": m.tool_call_id.clone().unwrap_or_default(),
                            "content": m.content
                        }));
                    }
                }
            }

            let mut body = json!({
                "model": self.model,
                "messages": msgs,
            });
            if !req.tools.is_empty() {
                let tools: Vec<Value> = req
                    .tools
                    .iter()
                    .map(|t| {
                        let wire = canonical_to_wire
                            .get(&t.name)
                            .cloned()
                            .unwrap_or_else(|| encode_openai_tool_name(&t.name));
                        json!({
                            "type": "function",
                            "function": {
                                "name": wire,
                                "description": t.description,
                                "parameters": t.parameters
                            }
                        })
                    })
                    .collect();
                body["tools"] = Value::Array(tools);
                body["tool_choice"] = json!("auto");
            }

            let mut builder = self.client.post(self.endpoint()).json(&body);
            if let Some(key) = &self.api_key {
                builder = builder.bearer_auth(key);
            }

            let resp = builder.send().await.map_err(|e| CoreError::Upstream {
                status: 502,
                message: format!(
                    "LLM 请求失败: {}",
                    redact_llm_error(&e.to_string(), self.api_key.as_deref())
                ),
            })?;
            let status = resp.status().as_u16();
            let raw_text = resp.text().await.unwrap_or_default();
            if status >= 400 {
                let snippet = redact_llm_error(&raw_text, self.api_key.as_deref());
                return Err(CoreError::Upstream {
                    status,
                    message: format!("LLM 接口返回 HTTP {status}: {snippet}"),
                });
            }

            let parsed: Value = serde_json::from_str(&raw_text).map_err(|e| CoreError::Upstream {
                status: 502,
                message: format!("LLM 返回非 JSON 响应: {e}"),
            })?;
            let msg = parsed
                .get("choices")
                .and_then(|c| c.as_array())
                .and_then(|a| a.first())
                .and_then(|c| c.get("message"))
                .ok_or_else(|| CoreError::Upstream {
                    status: 502,
                    message: "LLM 响应缺少 choices[0].message".into(),
                })?;

            let text = msg
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let mut tool_calls = Vec::new();
            if let Some(arr) = msg.get("tool_calls").and_then(|v| v.as_array()) {
                for item in arr {
                    let id = item
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("tc_{}", Uuid::new_v4().simple()));
                    let func = item.get("function").unwrap_or(&Value::Null);
                    let Some(wire_name) = func.get("name").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let canonical_name = wire_to_canonical
                        .get(wire_name)
                        .cloned()
                        .unwrap_or_else(|| wire_name.to_string());
                    let arguments = match func.get("arguments") {
                        Some(Value::String(raw_args)) => {
                            serde_json::from_str(raw_args).unwrap_or_else(|_| json!({}))
                        }
                        Some(v) => v.clone(),
                        None => json!({}),
                    };
                    tool_calls.push(LlmToolCall {
                        id,
                        name: canonical_name,
                        arguments,
                    });
                }
            }

            Ok(LlmResponse { text, tool_calls })
        })
    }
}

pub struct GeminiLlmProvider {
    client: Client,
    base_url: String,
    model: String,
    api_key: String,
}

impl GeminiLlmProvider {
    pub fn new(base_url: String, model: String, api_key: String) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(90))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            client,
            base_url,
            model,
            api_key,
        }
    }

    fn endpoint(&self) -> String {
        let base = self.base_url.trim().trim_end_matches('/');
        format!("{base}/models/{}:generateContent", self.model.trim())
    }
}

impl LlmProvider for GeminiLlmProvider {
    fn complete<'a>(&'a self, req: &'a LlmRequest) -> BoxFuture<'a, CoreResult<LlmResponse>> {
        Box::pin(async move {
            let mut contents: Vec<Value> = Vec::new();
            for m in &req.messages {
                match m.role {
                    LlmRole::System => continue,
                    LlmRole::User => {
                        contents.push(json!({
                            "role": "user",
                            "parts": [{ "text": m.content }]
                        }));
                    }
                    LlmRole::Assistant => {
                        let mut parts: Vec<Value> = Vec::new();
                        if !m.content.is_empty() {
                            parts.push(json!({ "text": m.content }));
                        }
                        for tc in &m.tool_calls {
                            parts.push(json!({
                                "functionCall": {
                                    "name": tc.name,
                                    "args": tc.arguments
                                }
                            }));
                        }
                        if !parts.is_empty() {
                            contents.push(json!({ "role": "model", "parts": parts }));
                        }
                    }
                    LlmRole::Tool => {
                        let name = m.name.clone().unwrap_or_else(|| "tool".to_string());
                        let parsed_resp: Value = serde_json::from_str(&m.content)
                            .unwrap_or_else(|_| json!({ "output": m.content }));
                        contents.push(json!({
                            "role": "user",
                            "parts": [{
                                "functionResponse": {
                                    "name": name,
                                    "response": { "result": parsed_resp }
                                }
                            }]
                        }));
                    }
                }
            }

            let mut body = json!({ "contents": contents });
            if !req.system.trim().is_empty() {
                body["systemInstruction"] = json!({
                    "parts": [{ "text": req.system }]
                });
            }
            if !req.tools.is_empty() {
                let decls: Vec<Value> = req
                    .tools
                    .iter()
                    .map(|t| {
                        json!({
                            "name": t.name,
                            "description": t.description,
                            "parameters": sanitize_gemini_schema(&t.parameters)
                        })
                    })
                    .collect();
                body["tools"] = json!([{ "functionDeclarations": decls }]);
            }

            let resp = self
                .client
                .post(self.endpoint())
                .header("x-goog-api-key", &self.api_key)
                .json(&body)
                .send()
                .await
                .map_err(|e| CoreError::Upstream {
                    status: 502,
                    message: format!(
                        "Gemini 请求失败: {}",
                        redact_llm_error(&e.to_string(), Some(&self.api_key))
                    ),
                })?;

            let status = resp.status().as_u16();
            let raw_text = resp.text().await.unwrap_or_default();
            if status >= 400 {
                let snippet = redact_llm_error(&raw_text, Some(&self.api_key));
                return Err(CoreError::Upstream {
                    status,
                    message: format!("Gemini API 返回 HTTP {status}: {snippet}"),
                });
            }

            let parsed: Value = serde_json::from_str(&raw_text).map_err(|e| CoreError::Upstream {
                status: 502,
                message: format!("Gemini 返回非 JSON 响应: {e}"),
            })?;
            let parts = parsed
                .get("candidates")
                .and_then(|c| c.as_array())
                .and_then(|a| a.first())
                .and_then(|c| c.get("content"))
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array())
                .cloned()
                .unwrap_or_default();

            let mut text_parts = Vec::new();
            let mut tool_calls = Vec::new();
            for p in parts {
                if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                    text_parts.push(t.to_string());
                }
                if let Some(fc) = p.get("functionCall") {
                    if let Some(name) = fc.get("name").and_then(|v| v.as_str()) {
                        let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                        tool_calls.push(LlmToolCall {
                            id: format!("gc_{}", Uuid::new_v4().simple()),
                            name: name.to_string(),
                            arguments: args,
                        });
                    }
                }
            }

            Ok(LlmResponse {
                text: text_parts.join(""),
                tool_calls,
            })
        })
    }
}

fn encode_openai_tool_name(canonical: &str) -> String {
    canonical.replace('.', "__")
}

/// Redacts exact API key values plus common credential token prefixes (`sk-...`, `AIza...`,
/// and `Bearer ...`) before truncating upstream error text.
pub fn redact_llm_error(raw: &str, api_key: Option<&str>) -> String {
    let mut keys: Vec<&str> = Vec::new();
    if let Some(k) = api_key {
        if !k.is_empty() {
            keys.push(k);
        }
        let trimmed = k.trim();
        if !trimmed.is_empty() && trimmed != k {
            keys.push(trimmed);
        }
    }
    let step1 = redact_secret(raw, &keys);
    let step2 = scrub_token_prefix(&step1, "sk-");
    let step3 = scrub_token_prefix(&step2, "AIza");
    let step4 = scrub_bearer_value(&step3);
    step4.chars().take(240).collect()
}

fn scrub_token_prefix(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        out.push_str(&rest[..idx]);
        let after = &rest[idx..];
        let tok_len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
            .unwrap_or(after.len());
        let token = &after[..tok_len];
        if token.len() >= prefix.len() + 6 {
            out.push_str("[REDACTED]");
        } else {
            out.push_str(token);
        }
        rest = &after[tok_len..];
    }
    out.push_str(rest);
    out
}

fn scrub_bearer_value(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    let marker = "Bearer ";
    while let Some(idx) = rest.find(marker) {
        out.push_str(&rest[..idx + marker.len()]);
        let after = &rest[idx + marker.len()..];
        let tok_len = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')'))
            .unwrap_or(after.len());
        if tok_len >= 6 {
            out.push_str("[REDACTED]");
        } else {
            out.push_str(&after[..tok_len]);
        }
        rest = &after[tok_len..];
    }
    out.push_str(rest);
    out
}

fn sanitize_gemini_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if k == "additionalProperties" || k == "$schema" {
                    continue;
                }
                out.insert(k.clone(), sanitize_gemini_schema(v));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_gemini_schema).collect()),
        other => other.clone(),
    }
}

pub struct LlmManager {
    runtime_dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
    config: StdMutex<LlmConfig>,
}

impl LlmManager {
    pub fn new(runtime_dir: PathBuf, secrets: Arc<dyn SecretStore>) -> Self {
        let cfg = load_config(&runtime_dir);
        Self {
            runtime_dir,
            secrets,
            config: StdMutex::new(cfg),
        }
    }

    /// Re-anchors `llm-config.json` storage to the shared global runtime directory
    /// so LLM provider/model choices persist across isolated Vault switches.
    pub fn with_config_dir(mut self, config_dir: PathBuf) -> Self {
        let cfg = load_config(&config_dir);
        self.runtime_dir = config_dir;
        self.config = StdMutex::new(cfg);
        self
    }

    pub fn config(&self) -> LlmConfig {
        self.config.lock().map(|c| c.clone()).unwrap_or_default()
    }

    pub fn status(&self) -> LlmStatus {
        let cfg = self.config();
        let openai_key_configured = self.key_present(SECRET_KEY_OPENAI_LLM);
        let gemini_key_configured = self.key_present(SECRET_KEY_GEMINI_LLM);
        let is_local_openai = is_local_ollama_like(&cfg.openai_base_url);
        let ready = match cfg.active_provider {
            LlmProviderKind::OpenAiCompatible => {
                !cfg.openai_base_url.trim().is_empty()
                    && !cfg.openai_model.trim().is_empty()
                    && (openai_key_configured || is_local_openai)
            }
            LlmProviderKind::Gemini => {
                !cfg.gemini_model.trim().is_empty() && gemini_key_configured
            }
        };

        LlmStatus {
            active_provider: cfg.active_provider,
            openai_base_url: cfg.openai_base_url,
            openai_model: cfg.openai_model,
            openai_key_configured,
            gemini_base_url: cfg.gemini_base_url,
            gemini_model: cfg.gemini_model,
            gemini_key_configured,
            ready,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_config(
        &self,
        active_provider: Option<LlmProviderKind>,
        openai_base_url: Option<String>,
        openai_model: Option<String>,
        gemini_base_url: Option<String>,
        gemini_model: Option<String>,
        openai_api_key: Option<String>,
        gemini_api_key: Option<String>,
    ) -> CoreResult<LlmStatus> {
        let updated = {
            let mut guard = self
                .config
                .lock()
                .map_err(|_| CoreError::Internal("llm config lock poisoned".into()))?;
            if let Some(p) = active_provider {
                guard.active_provider = p;
            }
            if let Some(url) = openai_base_url.map(|s| s.trim().to_string()) {
                if !url.is_empty() {
                    guard.openai_base_url = url;
                }
            }
            if let Some(model) = openai_model.map(|s| s.trim().to_string()) {
                if !model.is_empty() {
                    guard.openai_model = model;
                }
            }
            if let Some(url) = gemini_base_url.map(|s| s.trim().to_string()) {
                if !url.is_empty() {
                    guard.gemini_base_url = url;
                }
            }
            if let Some(model) = gemini_model.map(|s| s.trim().to_string()) {
                if !model.is_empty() {
                    guard.gemini_model = model;
                }
            }
            guard.clone()
        };
        save_config(&self.runtime_dir, &updated)?;

        if let Some(key) = openai_api_key.map(|s| s.trim().to_string()) {
            if !key.is_empty() {
                self.secrets.set(SECRET_KEY_OPENAI_LLM, &key)?;
            }
        }
        if let Some(key) = gemini_api_key.map(|s| s.trim().to_string()) {
            if !key.is_empty() {
                self.secrets.set(SECRET_KEY_GEMINI_LLM, &key)?;
            }
        }

        Ok(self.status())
    }

    pub fn build_provider(&self) -> CoreResult<Arc<dyn LlmProvider>> {
        let cfg = self.config();
        match cfg.active_provider {
            LlmProviderKind::OpenAiCompatible => {
                let key = self
                    .secrets
                    .get(SECRET_KEY_OPENAI_LLM)?
                    .filter(|v| !v.trim().is_empty());
                if key.is_none() && !is_local_ollama_like(&cfg.openai_base_url) {
                    return Err(CoreError::InvalidInput(
                        "请先在「设置 → LLM 模型」配置 OpenAI 兼容 API Key（本地 Ollama 除外）"
                            .into(),
                    ));
                }
                Ok(Arc::new(OpenAiCompatibleProvider::new(
                    cfg.openai_base_url,
                    cfg.openai_model,
                    key,
                )))
            }
            LlmProviderKind::Gemini => {
                let key = self
                    .secrets
                    .get(SECRET_KEY_GEMINI_LLM)?
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| {
                        CoreError::InvalidInput(
                            "请先在「设置 → LLM 模型」配置 Google Gemini API Key".into(),
                        )
                    })?;
                Ok(Arc::new(GeminiLlmProvider::new(
                    cfg.gemini_base_url,
                    cfg.gemini_model,
                    key,
                )))
            }
        }
    }

    fn key_present(&self, key: &str) -> bool {
        self.secrets
            .get(key)
            .ok()
            .flatten()
            .is_some_and(|v| !v.trim().is_empty())
    }
}

fn is_local_ollama_like(base_url: &str) -> bool {
    let lower = base_url.trim().to_ascii_lowercase();
    let Some(after_scheme) = lower.strip_prefix("http://") else {
        return false;
    };
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    if authority.contains('@') {
        return false;
    }
    let host = if let Some(rest) = authority.strip_prefix('[') {
        let Some(close_idx) = rest.find(']') else {
            return false;
        };
        let after_bracket = &rest[close_idx + 1..];
        if !after_bracket.is_empty() && !after_bracket.starts_with(':') {
            return false;
        }
        if let Some(port) = after_bracket.strip_prefix(':') {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
        }
        &authority[..=close_idx + 1]
    } else if let Some((h, port)) = authority.split_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        h
    } else {
        authority
    };
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

fn load_config(runtime_dir: &Path) -> LlmConfig {
    let path = runtime_dir.join(LLM_CONFIG_NAME);
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_config(runtime_dir: &Path, cfg: &LlmConfig) -> CoreResult<()> {
    fs::create_dir_all(runtime_dir)?;
    let path = runtime_dir.join(LLM_CONFIG_NAME);
    let tmp = runtime_dir.join(format!(".llm-cfg.tmp.{}", Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(cfg)?;
    let res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true).mode(0o600);
        let mut file = opts.open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, &path)?;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        Ok(())
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(CoreError::Io(e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_local_ollama_like;

    #[test]
    fn is_local_ollama_like_strictly_matches_http_loopback_hosts() {
        assert!(is_local_ollama_like("http://127.0.0.1:11434/v1"));
        assert!(is_local_ollama_like("http://localhost:11434"));
        assert!(is_local_ollama_like("http://[::1]:11434/v1"));
        assert!(is_local_ollama_like("http://localhost"));
        assert!(is_local_ollama_like("http://localhost?foo=1"));
        assert!(is_local_ollama_like("http://127.0.0.1#frag"));

        assert!(!is_local_ollama_like("http://localhost.evil.com/v1"));
        assert!(!is_local_ollama_like("http://127.0.0.1.nip.io/v1"));
        assert!(!is_local_ollama_like("https://localhost:11434/v1"));
        assert!(!is_local_ollama_like("http://localhost@evil.com/v1"));
        assert!(!is_local_ollama_like("http://[::1].evil.com/v1"));
        assert!(!is_local_ollama_like("http://127.0.0.1:notaport/v1"));
        assert!(!is_local_ollama_like("http://localhost:/v1"));
    }
}
