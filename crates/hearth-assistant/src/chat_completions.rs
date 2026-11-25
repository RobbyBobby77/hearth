//! Chat Completions SSE and model discovery.
//! https://developers.openai.com/api/reference/resources/chat
//! https://developers.openai.com/api/reference/resources/models/methods/list
//! https://openrouter.ai/docs/api_reference/streaming
//! https://ai.google.dev/gemini-api/docs/openai
//! https://docs.ollama.com/api/openai-compatibility
//! https://lmstudio.ai/docs/developer/openai-compat/tools
//! https://lmstudio.ai/docs/developer/openai-compat/models

use crate::client::{MAX_STREAM_BYTES, retry_after};
use crate::sse::SseParser;
use crate::{
    AssistantError, Block, Completion, Content, Message, Provider, ProviderTurn, Role, StopReason,
    StreamPiece, Usage, tools,
};
use futures_util::StreamExt;
use reqwest::{RequestBuilder, Response, Url, header::HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    #[default]
    Anthropic,
    OpenAi,
    OpenRouter,
    Gemini,
    Ollama,
    LmStudio,
    Custom,
}

impl Preset {
    pub const ALL: [Self; 7] = [
        Self::Anthropic,
        Self::OpenAi,
        Self::OpenRouter,
        Self::Gemini,
        Self::Ollama,
        Self::LmStudio,
        Self::Custom,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::OpenRouter => "openrouter",
            Self::Gemini => "gemini",
            Self::Ollama => "ollama",
            Self::LmStudio => "lmstudio",
            Self::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "Claude",
            Self::OpenAi => "OpenAI",
            Self::OpenRouter => "OpenRouter",
            Self::Gemini => "Google Gemini",
            Self::Ollama => "Ollama",
            Self::LmStudio => "LM Studio",
            Self::Custom => "Custom",
        }
    }

    pub fn base(self) -> Option<&'static str> {
        match self {
            Self::OpenAi => Some("https://api.openai.com/v1"),
            Self::OpenRouter => Some("https://openrouter.ai/api/v1"),
            Self::Gemini => Some("https://generativelanguage.googleapis.com/v1beta/openai/"),
            Self::Ollama => Some("http://localhost:11434/v1"),
            Self::LmStudio => Some("http://localhost:1234/v1"),
            Self::Anthropic | Self::Custom => None,
        }
    }

    pub fn local(self) -> bool {
        matches!(self, Self::Ollama | Self::LmStudio)
    }

    pub fn requires_key(self) -> bool {
        !self.local() && self != Self::Custom
    }

    pub fn message(self, error: &AssistantError) -> String {
        if self == Self::Anthropic {
            error.user_message()
        } else {
            error.user_message_for(self.label(), self.label())
        }
    }
}

pub fn compatible_base(base: &str) -> Result<Url, AssistantError> {
    let url = Url::parse(base.trim()).map_err(|_| AssistantError::InvalidEndpoint)?;
    let host = url.host_str().unwrap_or_default();
    let loopback = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if host.is_empty()
        || !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(AssistantError::InvalidEndpoint);
    }
    Ok(url)
}

pub struct ChatClient {
    http: reqwest::Client,
    base: Url,
    auth: Option<HeaderValue>,
    preset: Preset,
}

impl ChatClient {
    /// An explicit base supports custom servers and loopback test fixtures.
    pub fn new(preset: Preset, base: &str, key: Option<&str>) -> Result<Self, AssistantError> {
        let base = compatible_base(base)?;
        let key = key.filter(|key| !key.trim().is_empty() && !preset.local());
        if key.is_none() && preset.requires_key() {
            return Err(AssistantError::Unauthorized);
        }
        let auth = key
            .map(|key| {
                let mut value = HeaderValue::from_str(&format!("Bearer {}", key.trim()))
                    .map_err(|_| AssistantError::Unauthorized)?;
                value.set_sensitive(true);
                Ok(value)
            })
            .transpose()?;
        let mut http = reqwest::Client::builder()
            .timeout(Duration::from_secs(180))
            .connect_timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none());
        if preset.local() {
            http = http.no_proxy();
        }
        Ok(Self {
            http: http.build().map_err(|_| AssistantError::Network)?,
            base,
            auth,
            preset,
        })
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}/{path}", self.base.as_str().trim_end_matches('/'))
    }

    fn request(&self, request: RequestBuilder) -> RequestBuilder {
        let mut request = request;
        if let Some(auth) = &self.auth {
            request = request.header(reqwest::header::AUTHORIZATION, auth.clone());
        }
        if self.preset == Preset::OpenRouter {
            // https://openrouter.ai/docs/app-attribution
            request = request
                .header("HTTP-Referer", "https://github.com/RobbyBobby77/hearth")
                .header("X-Title", "Hearth Mod Manager");
        }
        request
    }

    pub async fn models(&self) -> Result<Vec<String>, AssistantError> {
        let mut request = self
            .http
            .get(self.endpoint("models"))
            .timeout(Duration::from_secs(15));
        if self.preset == Preset::OpenRouter {
            // https://openrouter.ai/docs/api/api-reference/models/list-all-models-and-their-properties
            request = request.query(&[("supported_parameters", "tools")]);
        }
        let result = checked(self.request(request)).await?;
        crate::model_ids(result).await
    }

    async fn complete(
        &self,
        model: &str,
        system: &str,
        messages: &[Message],
        on_event: &mut (dyn FnMut(StreamPiece) + Send),
    ) -> Result<Completion, AssistantError> {
        let mut body = request_body(model, system, messages);
        if matches!(
            self.preset,
            Preset::OpenAi | Preset::Gemini | Preset::Ollama
        ) {
            body["stream_options"] = json!({ "include_usage": true });
        }
        if self.preset == Preset::OpenRouter {
            // https://openrouter.ai/docs/guides/routing/provider-selection
            body["provider"] = json!({ "require_parameters": true });
        }
        let request = self
            .request(self.http.post(self.endpoint("chat/completions")))
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .json(&body);
        let mut stream = checked(request).await?.bytes_stream();
        let mut parser = SseParser::default();
        let mut assembler = Assembler::default();
        let mut received = 0;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| AssistantError::Network)?;
            received += chunk.len();
            if received > MAX_STREAM_BYTES {
                return Err(AssistantError::Incomplete);
            }
            for event in parser.push(&chunk) {
                if assembler.push(self.preset, &event.data, on_event)? {
                    return assembler.finish(self.preset);
                }
            }
        }
        for event in parser.finish() {
            if assembler.push(self.preset, &event.data, on_event)? {
                break;
            }
        }
        assembler.finish(self.preset)
    }
}

impl Provider for ChatClient {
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

fn request_body(model: &str, system: &str, messages: &[Message]) -> Value {
    let mut wire = vec![json!({ "role": "system", "content": system })];
    for message in messages {
        match (&message.role, &message.content) {
            (role, Content::Text(text)) => wire.push(json!({ "role": role, "content": text })),
            (Role::Assistant, Content::Blocks(blocks)) => wire.push(assistant_message(blocks)),
            (Role::User, Content::Blocks(blocks)) => {
                for block in blocks {
                    if let Block::ToolResult(result) = block {
                        // Chat Completions has no is_error field on tool messages.
                        let content = if result.is_error {
                            json!({ "is_error": true, "error": result.content }).to_string()
                        } else {
                            result.content.clone()
                        };
                        wire.push(json!({
                            "role": "tool", "tool_call_id": result.tool_use_id, "content": content
                        }));
                    }
                }
            }
        }
    }
    let tools: Vec<_> = tools()
        .iter()
        .map(|tool| {
            json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.schema(),
                }
            })
        })
        .collect();
    json!({ "model": model, "messages": wire, "tools": tools, "stream": true })
}

fn assistant_message(blocks: &[Block]) -> Value {
    let mut message = json!({ "role": "assistant", "content": null });
    let mut text = String::new();
    let mut calls = Vec::new();
    for block in blocks {
        match block {
            Block::Text { text: part, extra } => {
                text.push_str(part);
                if let Some(value) = extra.get("extra_content") {
                    message["extra_content"] = value.clone();
                }
            }
            Block::Thinking { extra, .. } => {
                if let Some(details) = extra.get("reasoning_details") {
                    message["reasoning_details"] = details.clone();
                }
            }
            Block::ToolUse {
                id,
                name,
                input,
                extra,
            } => {
                let mut call = json!({
                    "id": id, "type": "function",
                    "function": { "name": name, "arguments": input.to_string() }
                });
                if let Some(value) = extra.get("extra_content") {
                    call["extra_content"] = value.clone();
                }
                calls.push(call);
            }
            _ => {}
        }
    }
    if !text.is_empty() || calls.is_empty() {
        message["content"] = json!(text);
    }
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
    }
    message
}

async fn checked(request: RequestBuilder) -> Result<Response, AssistantError> {
    let response = request.send().await.map_err(|_| AssistantError::Network)?;
    let status = response.status().as_u16();
    match status {
        200..=299 => Ok(response),
        401 | 403 => Err(AssistantError::Unauthorized),
        429 => Err(AssistantError::RateLimited {
            retry_after_secs: retry_after(response.headers()),
        }),
        500..=599 => Err(AssistantError::Overloaded),
        400 | 404 | 422 => Err(if response_lacks_tools(response).await {
            AssistantError::ToolsUnsupported
        } else {
            AssistantError::Rejected { status }
        }),
        _ => Err(AssistantError::Rejected { status }),
    }
}

pub(crate) async fn read_bounded(
    response: Response,
    limit: usize,
) -> Result<Vec<u8>, AssistantError> {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| AssistantError::Network)?;
        if body.len() + chunk.len() > limit {
            return Err(AssistantError::Incomplete);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub(crate) async fn response_lacks_tools(response: Response) -> bool {
    let body = read_bounded(response, 64 * 1024).await.unwrap_or_default();
    tools_unsupported(&String::from_utf8_lossy(&body))
}

fn tools_unsupported(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    let mentions_tools = [
        "tools",
        "tool use",
        "tool calling",
        "function calling",
        "function_calling",
    ]
    .iter()
    .any(|term| message.contains(term));
    (mentions_tools
        && [
            "not support",
            "unsupported",
            "not available",
            "not enabled",
            "not compatible",
            "not allowed",
        ]
        .iter()
        .any(|term| message.contains(term)))
        || message.contains("no endpoints found that support the requested parameters")
}

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    arguments: String,
    extra: Map<String, Value>,
}

#[derive(Default)]
struct Assembler {
    text: String,
    text_extra: Map<String, Value>,
    thinking: String,
    reasoning_details: Vec<Value>,
    calls: BTreeMap<u64, Call>,
    reason: Option<StopReason>,
    refusal: bool,
    usage: Usage,
}

impl Assembler {
    fn push(
        &mut self,
        preset: Preset,
        data: &str,
        emit: &mut dyn FnMut(StreamPiece),
    ) -> Result<bool, AssistantError> {
        if data.trim() == "[DONE]" {
            return Ok(true);
        }
        let frame: Value = serde_json::from_str(data).map_err(|_| AssistantError::Incomplete)?;
        if let Some(error) = frame.get("error").filter(|error| !error.is_null()) {
            let status = error["code"].as_u64().unwrap_or(400);
            return Err(match status {
                401 | 403 => AssistantError::Unauthorized,
                429 => AssistantError::RateLimited {
                    retry_after_secs: 1,
                },
                500..=599 => AssistantError::Overloaded,
                _ if tools_unsupported(error["message"].as_str().unwrap_or_default()) => {
                    AssistantError::ToolsUnsupported
                }
                _ => AssistantError::Rejected { status: 400 },
            });
        }
        if let Some(usage) = frame["usage"].as_object() {
            self.usage.input_tokens = usage
                .get("prompt_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            self.usage.output_tokens = usage
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            self.usage.cache_read_input_tokens = usage
                .get("prompt_tokens_details")
                .and_then(|details| details["cached_tokens"].as_u64())
                .unwrap_or(0);
        }
        let choices = frame["choices"]
            .as_array()
            .ok_or(AssistantError::Incomplete)?;
        if choices.is_empty() {
            return Ok(false);
        }
        let [choice] = choices.as_slice() else {
            return Err(AssistantError::Incomplete);
        };
        let delta = &choice["delta"];
        if let Some(text) = delta["content"].as_str().filter(|text| !text.is_empty()) {
            self.text.push_str(text);
            emit(StreamPiece::Text(text.into()));
        }
        self.refusal |= delta["refusal"]
            .as_str()
            .is_some_and(|text| !text.is_empty());
        if preset == Preset::Gemini
            && let Some(extra) = delta.get("extra_content")
        {
            self.text_extra
                .insert("extra_content".into(), extra.clone());
        }
        if preset == Preset::OpenRouter {
            // https://openrouter.ai/docs/guides/best-practices/reasoning-tokens
            if let Some(details) = delta["reasoning_details"].as_array() {
                for detail in details {
                    if let Some(text) = detail["text"]
                        .as_str()
                        .or_else(|| detail["summary"].as_str())
                    {
                        self.thinking.push_str(text);
                        emit(StreamPiece::Thinking(text.into()));
                    }
                }
                self.reasoning_details.extend(details.iter().cloned());
            }
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            for call in calls {
                self.push_call(preset, call)?;
            }
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            let reason = match reason {
                "tool_calls" => StopReason::ToolCalls,
                "stop" => StopReason::EndTurn,
                "length" => StopReason::MaxTokens,
                "content_filter" => StopReason::Refusal,
                "function_call" => return Err(AssistantError::ToolsUnsupported),
                _ => return Err(AssistantError::Incomplete),
            };
            if self.reason.is_some_and(|earlier| earlier != reason) {
                return Err(AssistantError::Incomplete);
            }
            self.reason = Some(reason);
        }
        Ok(false)
    }

    fn push_call(&mut self, preset: Preset, call: &Value) -> Result<(), AssistantError> {
        if call["type"].as_str().is_some_and(|kind| kind != "function") {
            return Err(AssistantError::Incomplete);
        }
        let id = call["id"].as_str();
        let index = match call["index"].as_u64() {
            Some(index) => index,
            // Gemini also streams complete function calls identified by ID.
            None if preset == Preset::Gemini && id.is_some() => self
                .calls
                .iter()
                .find(|(_, state)| Some(state.id.as_str()) == id)
                .map_or_else(
                    || {
                        self.calls
                            .last_key_value()
                            .map_or(0, |(index, _)| index + 1)
                    },
                    |(index, _)| *index,
                ),
            None => return Err(AssistantError::Incomplete),
        };
        if index >= 32 {
            return Err(AssistantError::Incomplete);
        }
        let state = self.calls.entry(index).or_default();
        if let Some(id) = id
            && state.id != id
        {
            state.id.push_str(id);
        }
        if let Some(name) = call["function"]["name"].as_str() {
            state.name.push_str(name);
        }
        if let Some(arguments) = call["function"]["arguments"].as_str() {
            state.arguments.push_str(arguments);
        }
        // https://ai.google.dev/gemini-api/docs/generate-content/thought-signatures
        if preset == Preset::Gemini
            && let Some(extra) = call.get("extra_content")
        {
            state.extra.insert("extra_content".into(), extra.clone());
        }
        Ok(())
    }

    fn finish(self, preset: Preset) -> Result<Completion, AssistantError> {
        let mut stop_reason = self.reason.ok_or(AssistantError::Incomplete)?;
        if self.refusal && stop_reason == StopReason::EndTurn {
            stop_reason = StopReason::Refusal;
        }
        // Gemini can report a natural stop after a complete function-call delta.
        if preset == Preset::Gemini && stop_reason == StopReason::EndTurn && !self.calls.is_empty()
        {
            stop_reason = StopReason::ToolCalls;
        }
        let mut content = Vec::new();
        let mut invalid_inputs = Vec::new();
        if !self.thinking.is_empty() || !self.reasoning_details.is_empty() {
            content.push(Block::Thinking {
                thinking: self.thinking,
                extra: Map::from_iter([(
                    "reasoning_details".into(),
                    json!(self.reasoning_details),
                )]),
            });
        }
        if !self.text.is_empty() || !self.text_extra.is_empty() {
            content.push(Block::Text {
                text: self.text,
                extra: self.text_extra,
            });
        }
        for call in self.calls.into_values() {
            let input = serde_json::from_str(&call.arguments).unwrap_or_else(|_| {
                invalid_inputs.push(content.len());
                json!({})
            });
            content.push(Block::ToolUse {
                id: call.id,
                name: call.name,
                input,
                extra: call.extra,
            });
        }
        Ok(Completion {
            content,
            stop_reason,
            usage: self.usage,
            invalid_inputs,
        })
    }
}
