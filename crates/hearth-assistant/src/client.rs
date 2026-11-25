//! One streaming call to `POST /v1/messages`.
//!
//! The request body is fixed apart from the model, the system prompt, and the
//! messages. Thinking blocks are rebuilt from the stream and returned whole
//! so the next turn can send them back unchanged.

use crate::error::AssistantError;
use crate::sse::SseParser;
use crate::provider::{Block, Completion, Message, Provider, ProviderTurn, StopReason, StreamPiece, Usage};
use crate::tools::{ToolSpec, tools};
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{Map, Value, json};
use std::time::Duration;

pub const ANTHROPIC_VERSION: &str = "2026-10-21";
pub const ANTHROPIC_BETA: &str = "server-side-fallback-2026-07-01";
pub const DEFAULT_API_ORIGIN: &str = "https://api.anthropic.com";
pub(crate) const MAX_STREAM_BYTES: usize = 8 * 1024 * 1024;
const MAX_CONTENT_BLOCKS: usize = 512;
const MAX_RETRY_WAIT: u64 = 60;

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    /// Origin or origin + `/v1`. The key is not part of Debug.
    base: String,
    api_key: String,
    server_backoff: Vec<Duration>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl Client {
    pub fn new(api_key: impl Into<String>) -> Result<Self, AssistantError> {
        Self::build(
            api_key.into(),
            DEFAULT_API_ORIGIN,
            vec![Duration::from_millis(400), Duration::from_millis(1200)],
            Duration::from_secs(180),
            Duration::from_secs(15),
        )
    }

    pub fn with_base(api_key: impl Into<String>, base: &str) -> Result<Self, AssistantError> {
        Self::build(
            api_key.into(),
            base,
            vec![Duration::from_millis(400), Duration::from_millis(1200)],
            Duration::from_secs(180),
            Duration::from_secs(15),
        )
    }

    /// Short timeouts and no sleep between retries. For the fake server only.
    pub fn for_tests(api_key: impl Into<String>, base: &str) -> Result<Self, AssistantError> {
        Self::build(
            api_key.into(),
            base,
            vec![Duration::ZERO, Duration::ZERO],
            Duration::from_secs(5),
            Duration::from_millis(200),
        )
    }

    fn build(
        api_key: String,
        base: &str,
        server_backoff: Vec<Duration>,
        timeout: Duration,
        connect_timeout: Duration,
    ) -> Result<Self, AssistantError> {
        let api_key = api_key.trim().to_string();
        if api_key.is_empty() || HeaderValue::from_str(&api_key).is_err() {
            return Err(AssistantError::Unauthorized);
        }
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(connect_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| AssistantError::Network)?;
        Ok(Self {
            http,
            base: base.trim().trim_end_matches('/').to_string(),
            api_key,
            server_backoff,
        })
    }

    pub async fn models(&self) -> Result<Vec<String>, AssistantError> {
        // https://platform.claude.com/docs/en/api/models/list
        let url = api_url(&self.base, "models");
        let mut key = HeaderValue::from_str(&self.api_key)
            .map_err(|_| AssistantError::Unauthorized)?;
        key.set_sensitive(true);
        let response = self.http.get(url)
            .header("x-api-key", key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .timeout(Duration::from_secs(15))
            .send().await.map_err(|_| AssistantError::Network)?;
        match response.status().as_u16() {
            200..=299 => crate::model_ids(response).await,
            401 | 403 => Err(AssistantError::Unauthorized),
            429 => Err(AssistantError::RateLimited { retry_after_secs: retry_after(response.headers()) }),
            500..=599 => Err(AssistantError::Overloaded),
            status => Err(AssistantError::Rejected { status }),
        }
    }

    pub async fn complete(
        &self,
        model: &str,
        system: &str,
        messages: &[Message],
        on_event: &mut (dyn FnMut(StreamPiece) + Send),
    ) -> Result<Completion, AssistantError> {
        let mut server_tries = 0usize;
        let mut retried_limit = false;
        loop {
            // A stream that already painted text must not be retried: the UI
            // would show the answer twice. HTTP 429/5xx fail before any event.
            let mut emitted = false;
            let mut relay = |piece: StreamPiece| {
                emitted = true;
                on_event(piece);
            };
            match self.once(model, system, messages, &mut relay).await {
                Err(AssistantError::Overloaded)
                    if !emitted && server_tries < self.server_backoff.len() =>
                {
                    let wait = self.server_backoff[server_tries];
                    server_tries += 1;
                    tokio::time::sleep(wait).await;
                }
                Err(AssistantError::RateLimited { retry_after_secs })
                    if !emitted && !retried_limit && retry_after_secs <= MAX_RETRY_WAIT =>
                {
                    retried_limit = true;
                    tokio::time::sleep(Duration::from_secs(retry_after_secs)).await;
                }
                other => {
                    if let Ok(done) = &other {
                        log_usage(&done.usage);
                    }
                    return other;
                }
            }
        }
    }

    async fn once(
        &self,
        model: &str,
        system: &str,
        messages: &[Message],
        on_event: &mut (dyn FnMut(StreamPiece) + Send),
    ) -> Result<Completion, AssistantError> {
        let url = messages_url(&self.base);
        let mut key = HeaderValue::from_str(&self.api_key).map_err(|_| AssistantError::Unauthorized)?;
        key.set_sensitive(true);
        let mut request = self
            .http
            .post(&url)
            .header("x-api-key", key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .json(&request_body(model, system, messages));
        if server_fallback(model) {
            request = request.header("anthropic-beta", ANTHROPIC_BETA);
        }
        let response = request
            .send()
            .await
            .map_err(|_| AssistantError::Network)?;

        let status = response.status();
        if !status.is_success() {
            let retry_after_secs = retry_after(response.headers());
            if status.as_u16() == 401 {
                return Err(AssistantError::Unauthorized);
            }
            if status.as_u16() == 429 {
                return Err(AssistantError::RateLimited { retry_after_secs });
            }
            if status.as_u16() == 529 || status.is_server_error() {
                tracing::debug!(status = %status, "anthropic server error");
                return Err(AssistantError::Overloaded);
            }
            if matches!(status.as_u16(), 400 | 422)
                && crate::chat_completions::response_lacks_tools(response).await
            {
                return Err(AssistantError::ToolsUnsupported);
            }
            tracing::debug!(status = %status, "anthropic request rejected");
            return Err(AssistantError::Rejected {
                status: status.as_u16(),
            });
        }

        let mut parser = SseParser::default();
        let mut assembler = Assembler::default();
        let mut stream = response.bytes_stream();
        let mut received = 0usize;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| AssistantError::Network)?;
            received = received.saturating_add(chunk.len());
            if received > MAX_STREAM_BYTES {
                return Err(AssistantError::Incomplete);
            }
            for event in parser.push(&chunk) {
                assembler.push(&event.data, on_event)?;
                if assembler.stopped {
                    return assembler.finish();
                }
            }
        }
        for event in parser.finish() {
            assembler.push(&event.data, on_event)?;
        }
        assembler.finish()
    }
}

impl Provider for Client {
    fn stream_turn<'a>(
        &'a self,
        model: &'a str,
        system: &'a str,
        messages: &'a [Message],
        on_event: &'a mut (dyn FnMut(StreamPiece) + Send),
    ) -> ProviderTurn<'a> {
        Box::pin(self.complete(model, system, messages, on_event))
    }
}

/// `https://host/v1/messages`, whether `base` already ends in `/v1` or not.
pub fn messages_url(base: &str) -> String {
    api_url(base, "messages")
}

fn api_url(base: &str, resource: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    let root = base.strip_suffix("/v1").unwrap_or(base);
    format!("{root}/v1/{resource}")
}

pub fn request_body(model: &str, system: &str, messages: &[Message]) -> Value {
    let tools: Vec<Value> = tools().iter().map(|tool: &ToolSpec| json!({
        "name": tool.name,
        "description": tool.description,
        "input_schema": tool.schema(),
        "strict": true,
        "eager_input_streaming": true,
    })).collect();
    let mut body = json!({
        "model": model,
        "max_tokens": 64000,
        "stream": true,
        "system": system,
        "messages": messages,
        "tools": tools,
        "thinking": { "type": "adaptive", "display": "summarized" },
        "output_config": { "effort": "medium" },
        "cache_control": { "type": "ephemeral" },
    });
    if server_fallback(model) {
        body["fallbacks"] = json!("default");
    }
    body
}

fn server_fallback(model: &str) -> bool {
    matches!(model, "claude-opus-5-5" | "claude-sonnet-5-5")
}

struct WireBlock {
    obj: Map<String, Value>,
    json_buf: String,
    invalid_input: bool,
}

#[derive(Default)]
struct Assembler {
    blocks: Vec<WireBlock>,
    stop_reason: String,
    usage: Usage,
    stopped: bool,
    open: Option<usize>,
}

impl Assembler {
    fn push(
        &mut self,
        data: &str,
        on_event: &mut dyn FnMut(StreamPiece),
    ) -> Result<(), AssistantError> {
        let value: Value = serde_json::from_str(data).map_err(|_| AssistantError::Incomplete)?;
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "ping" => {}
            "message_stop" => self.stopped = true,
            "error" => return Err(map_stream_error(&value)),
            "message_start" => {
                if let Some(usage) = value.get("message").and_then(|m| m.get("usage")) {
                    absorb_usage(&mut self.usage, usage);
                }
            }
            "message_delta" => {
                if let Some(reason) = value.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    self.stop_reason = reason.to_string();
                }
                if let Some(usage) = value.get("usage") {
                    absorb_usage(&mut self.usage, usage);
                }
            }
            "content_block_start" => {
                let index = block_index(&value)?;
                if self.open.is_some() || index != self.blocks.len() || index >= MAX_CONTENT_BLOCKS {
                    return Err(AssistantError::Incomplete);
                }
                let obj = value.get("content_block").and_then(Value::as_object)
                    .ok_or(AssistantError::Incomplete)?.clone();
                self.blocks.push(WireBlock {
                    obj,
                    json_buf: String::new(),
                    invalid_input: false,
                });
                self.open = Some(index);
            }
            "content_block_delta" => {
                let index = block_index(&value)?;
                if self.open != Some(index) {
                    return Err(AssistantError::Incomplete);
                }
                if let Some(block) = self.blocks.get_mut(index)
                    && let Some(delta) = value.get("delta")
                {
                    apply_delta(block, delta, on_event);
                }
            }
            "content_block_stop" => {
                let index = block_index(&value)?;
                if self.open.take() != Some(index) {
                    return Err(AssistantError::Incomplete);
                }
                if let Some(block) = self.blocks.get_mut(index) {
                    finish_input(block);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Completion, AssistantError> {
        if !self.stopped || self.stop_reason.is_empty() || self.open.is_some() {
            return Err(AssistantError::Incomplete);
        }
        for block in &mut self.blocks {
            finish_input(block);
        }
        let stop_reason = match self.stop_reason.as_str() {
            "tool_use" => StopReason::ToolCalls,
            "refusal" => StopReason::Refusal,
            "max_tokens" | "model_context_window_exceeded" => StopReason::MaxTokens,
            "pause_turn" => StopReason::Pause,
            _ => StopReason::EndTurn,
        };
        let fallback = self.blocks.iter().rposition(|block| block.obj.get("type").is_some_and(|kind| kind == "fallback"));
        let mut invalid_inputs = Vec::new();
        let mut content = Vec::new();
        for (index, block) in self.blocks.into_iter().enumerate() {
            let kind = block.obj.get("type").and_then(Value::as_str).unwrap_or_default();
            if fallback.is_some_and(|boundary| index < boundary)
                && !matches!(kind, "text" | "fallback")
            {
                continue;
            }
            let parsed: Block = serde_json::from_value(Value::Object(block.obj))
                .map_err(|_| AssistantError::Incomplete)?;
            if block.invalid_input {
                invalid_inputs.push(content.len());
            }
            content.push(parsed);
        }
        Ok(Completion {
            content,
            stop_reason,
            usage: self.usage,
            invalid_inputs,
        })
    }
}

fn block_index(value: &Value) -> Result<usize, AssistantError> {
    value.get("index").and_then(Value::as_u64)
        .and_then(|index| usize::try_from(index).ok())
        .ok_or(AssistantError::Incomplete)
}

fn apply_delta(block: &mut WireBlock, delta: &Value, on_event: &mut dyn FnMut(StreamPiece)) {
    match delta.get("type").and_then(Value::as_str) {
        Some("text_delta") => {
            let piece = delta.get("text").and_then(Value::as_str).unwrap_or("");
            append_field(&mut block.obj, "text", piece);
            if !piece.is_empty() {
                on_event(StreamPiece::Text(piece.to_string()));
            }
        }
        Some("thinking_delta") => {
            let piece = delta.get("thinking").and_then(Value::as_str).unwrap_or("");
            append_field(&mut block.obj, "thinking", piece);
            if !piece.is_empty() {
                on_event(StreamPiece::Thinking(piece.to_string()));
            }
        }
        Some("signature_delta") => {
            let piece = delta.get("signature").and_then(Value::as_str).unwrap_or("");
            append_field(&mut block.obj, "signature", piece);
        }
        Some("input_json_delta") => {
            if let Some(piece) = delta.get("partial_json").and_then(Value::as_str) {
                block.json_buf.push_str(piece);
            }
        }
        _ => {}
    }
}

fn finish_input(block: &mut WireBlock) {
    if block.obj.get("type").and_then(Value::as_str) != Some("tool_use") {
        return;
    }
    if block.json_buf.is_empty() {
        if !block.obj.contains_key("input") {
            block.obj.insert("input".into(), json!({}));
        }
        return;
    }
    match serde_json::from_str::<Value>(&block.json_buf) {
        Ok(value) => {
            block.obj.insert("input".into(), value);
        }
        Err(_) => {
            block.invalid_input = true;
            block.obj.insert("input".into(), json!({}));
        }
    }
}

fn append_field(obj: &mut Map<String, Value>, key: &str, piece: &str) {
    let slot = obj
        .entry(key)
        .or_insert_with(|| Value::String(String::new()));
    if let Value::String(text) = slot {
        text.push_str(piece);
    } else {
        *slot = Value::String(piece.to_string());
    }
}

fn log_usage(usage: &Usage) {
    // Tests share one callsite. A thread with no subscriber can cache it as
    // disabled, so rebuild interest on the logging thread before the line.
    #[cfg(test)]
    let _gate = usage_log_gate();
    #[cfg(test)]
    tracing::callsite::rebuild_interest_cache();
    tracing::debug!(
        cache_read_input_tokens = usage.cache_read_input_tokens,
        cache_creation_input_tokens = usage.cache_creation_input_tokens,
        input_tokens = usage.input_tokens,
        output_tokens = usage.output_tokens,
        "anthropic usage"
    );
}

#[cfg(test)]
fn usage_log_gate() -> std::sync::MutexGuard<'static, ()> {
    static GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GATE.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn absorb_usage(usage: &mut Usage, value: &Value) {
    if let Some(n) = value.get("input_tokens").and_then(Value::as_u64) {
        usage.input_tokens = n;
    }
    if let Some(n) = value.get("output_tokens").and_then(Value::as_u64) {
        usage.output_tokens = n;
    }
    if let Some(n) = value.get("cache_read_input_tokens").and_then(Value::as_u64) {
        usage.cache_read_input_tokens = n;
    }
    if let Some(n) = value
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64)
    {
        usage.cache_creation_input_tokens = n;
    }
}

fn map_stream_error(value: &Value) -> AssistantError {
    let kind = value
        .pointer("/error/type")
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "authentication_error" => AssistantError::Unauthorized,
        "rate_limit_error" => AssistantError::RateLimited {
            retry_after_secs: 1,
        },
        "overloaded_error" | "api_error" => AssistantError::Overloaded,
        _ => AssistantError::Rejected { status: 400 },
    }
}

pub(crate) fn retry_after(headers: &HeaderMap) -> u64 {
    let Some(raw) = headers.get("retry-after").and_then(|v| v.to_str().ok()) else {
        return 1;
    };
    let raw = raw.trim();
    if let Ok(seconds) = raw.parse::<u64>() {
        return seconds;
    }
    if let Ok(when) = httpdate::parse_http_date(raw) {
        let now = std::time::SystemTime::now();
        return when.duration_since(now)
            .map(|d| d.as_secs() + u64::from(d.subsec_nanos() != 0)).unwrap_or(0);
    }
    1
}

#[cfg(test)]
mod url_tests {
    use super::messages_url;

    #[test]
    fn messages_url_accepts_an_origin_or_a_v1_base() {
        assert_eq!(
            messages_url("https://api.anthropic.com"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            messages_url("https://api.anthropic.com/"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            messages_url("http://127.0.0.1:9555/v1"),
            "http://127.0.0.1:9555/v1/messages"
        );
    }
}
