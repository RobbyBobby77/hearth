//! OpenAI Chat Completions, which most other services copy: the request body
//! and the answer stream.
//! https://developers.openai.com/api/reference/resources/chat
//! https://openrouter.ai/docs/api_reference/streaming
//! https://ai.google.dev/gemini-api/docs/openai
//! https://docs.ollama.com/api/openai-compatibility
//! https://lmstudio.ai/docs/developer/openai-compat/tools

use crate::client::Assembler;
use crate::error::classify_event;
use crate::provider::{Block, Completion, Content, Message, Role, StopReason, StreamPiece, Usage};
use crate::tools::{parse_input, tools};
use crate::{AssistantError, Preset};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const MAX_CALLS: u64 = 32;

pub(crate) fn request_body(preset: Preset, model: &str, system: &str, messages: &[Message]) -> Value {
    let mut wire = vec![json!({ "role": "system", "content": system })];
    for message in messages {
        match (&message.role, &message.content) {
            (role, Content::Text(text)) => wire.push(json!({ "role": role, "content": text })),
            (Role::Assistant, Content::Blocks(blocks)) => wire.push(assistant_message(blocks)),
            (Role::User, Content::Blocks(blocks)) => {
                for block in blocks {
                    if let Block::ToolResult(result) = block {
                        wire.push(json!({
                            "role": "tool", "tool_call_id": result.tool_use_id, "content": result.as_text()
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
    let mut body = json!({ "model": model, "messages": wire, "tools": tools, "stream": true });
    if matches!(preset, Preset::Gemini | Preset::Ollama | Preset::OllamaCloud) {
        body["stream_options"] = json!({ "include_usage": true });
    }
    if preset == Preset::OpenRouter {
        // https://openrouter.ai/docs/guides/routing/provider-selection
        body["provider"] = json!({ "require_parameters": true });
    }
    body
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
                for key in ["reasoning_details", "reasoning_content"] {
                    if let Some(value) = extra.get(key) {
                        message[key] = value.clone();
                    }
                }
            }
            Block::ToolUse { id, name, input, extra } => {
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

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    arguments: String,
    extra: Map<String, Value>,
}

pub(crate) struct ChatStream {
    preset: Preset,
    text: String,
    text_extra: Map<String, Value>,
    thinking: String,
    /// Must go back with the answer's tool calls: DeepSeek, Kimi and GLM.
    reasoning_content: String,
    /// The same for OpenRouter.
    reasoning_details: Vec<Value>,
    calls: BTreeMap<u64, Call>,
    reason: Option<StopReason>,
    usage: Usage,
}

impl ChatStream {
    pub(crate) fn new(preset: Preset) -> Self {
        Self {
            preset,
            text: String::new(),
            text_extra: Map::new(),
            thinking: String::new(),
            reasoning_content: String::new(),
            reasoning_details: Vec::new(),
            calls: BTreeMap::new(),
            reason: None,
            usage: Usage::default(),
        }
    }

    fn think(&mut self, text: &str, emit: &mut dyn FnMut(StreamPiece)) {
        if !text.is_empty() {
            self.thinking.push_str(text);
            emit(StreamPiece::Thinking(text.into()));
        }
    }

    fn push_call(&mut self, call: &Value) -> Result<(), AssistantError> {
        if call["type"].as_str().is_some_and(|kind| kind != "function") {
            return Err(AssistantError::Incomplete);
        }
        let id = call["id"].as_str().unwrap_or_default();
        // Gemini and some local servers send whole calls without an index.
        let index = call["index"].as_u64().unwrap_or_else(|| {
            let known = self.calls.iter().find(|(_, state)| !id.is_empty() && state.id == id);
            let next = self.calls.last_key_value().map_or(0, |(index, _)| index + 1);
            known.map_or(next, |(index, _)| *index)
        });
        if index >= MAX_CALLS {
            return Err(AssistantError::Incomplete);
        }
        let state = self.calls.entry(index).or_default();
        // Names and ids can arrive in pieces, or whole in every piece.
        if state.id != id {
            state.id.push_str(id);
        }
        let name = call["function"]["name"].as_str().unwrap_or_default();
        if state.name != name {
            state.name.push_str(name);
        }
        match &call["function"]["arguments"] {
            Value::String(piece) => state.arguments.push_str(piece),
            Value::Object(whole) => state.arguments = Value::Object(whole.clone()).to_string(),
            _ => {}
        }
        // https://ai.google.dev/gemini-api/docs/generate-content/thought-signatures
        if let Some(extra) = call.get("extra_content") {
            state.extra.insert("extra_content".into(), extra.clone());
        }
        Ok(())
    }
}

impl Assembler for ChatStream {
    fn push(&mut self, data: &str, emit: &mut dyn FnMut(StreamPiece)) -> Result<bool, AssistantError> {
        let frame: Value = serde_json::from_str(data).map_err(|_| AssistantError::Incomplete)?;
        if let Some(error) = frame.get("error").filter(|error| !error.is_null()) {
            return Err(classify_event(error));
        }
        if let Some(usage) = frame.get("usage").filter(|usage| usage.is_object()) {
            self.usage.input_tokens = usage["prompt_tokens"].as_u64().unwrap_or(0);
            self.usage.output_tokens = usage["completion_tokens"].as_u64().unwrap_or(0);
            self.usage.cache_read_input_tokens = usage["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0);
        }
        // Frames that only carry usage or a keep-alive have no choice.
        let choice = match frame["choices"].as_array().map(Vec::as_slice) {
            None | Some([]) => return Ok(false),
            Some([choice]) => choice,
            Some(_) => return Err(AssistantError::Incomplete),
        };
        let delta = &choice["delta"];
        if let Some(text) = delta["content"].as_str().filter(|text| !text.is_empty()) {
            self.text.push_str(text);
            emit(StreamPiece::Text(text.into()));
        }
        if let Some(text) = delta["refusal"].as_str().filter(|text| !text.is_empty()) {
            self.text.push_str(text);
            emit(StreamPiece::Text(text.into()));
        }
        if self.preset == Preset::Gemini
            && let Some(extra) = delta.get("extra_content")
        {
            self.text_extra.insert("extra_content".into(), extra.clone());
        }
        // https://openrouter.ai/docs/guides/best-practices/reasoning-tokens
        if let Some(details) = delta["reasoning_details"].as_array() {
            for detail in details {
                let text = detail["text"].as_str().or_else(|| detail["summary"].as_str());
                self.think(text.unwrap_or_default(), emit);
            }
            self.reasoning_details.extend(details.iter().cloned());
        } else if let Some(text) = delta["reasoning_content"].as_str() {
            self.reasoning_content.push_str(text);
            self.think(text, emit);
        } else if let Some(text) = delta["reasoning"].as_str() {
            self.think(text, emit);
        }
        for call in delta["tool_calls"].as_array().into_iter().flatten() {
            self.push_call(call)?;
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
            // The final frame can repeat the reason, or follow it with a plain stop.
            self.reason = Some(self.reason.filter(|earlier| *earlier != StopReason::EndTurn).unwrap_or(reason));
        }
        Ok(false)
    }

    fn finish(self: Box<Self>) -> Result<Completion, AssistantError> {
        let mut stop_reason = self.reason.ok_or(AssistantError::Incomplete)?;
        // Gemini and some local servers report a plain stop after tool calls.
        if stop_reason == StopReason::EndTurn && !self.calls.is_empty() {
            stop_reason = StopReason::ToolCalls;
        }
        let mut content = Vec::new();
        let mut invalid_inputs = Vec::new();
        if !self.thinking.is_empty() || !self.reasoning_details.is_empty() {
            let mut extra = Map::new();
            if !self.reasoning_details.is_empty() {
                extra.insert("reasoning_details".into(), json!(self.reasoning_details));
            }
            if !self.reasoning_content.is_empty() {
                extra.insert("reasoning_content".into(), json!(self.reasoning_content));
            }
            content.push(Block::Thinking { thinking: self.thinking, extra });
        }
        if !self.text.is_empty() || !self.text_extra.is_empty() {
            content.push(Block::Text { text: self.text, extra: self.text_extra });
        }
        for (index, call) in self.calls {
            let input = parse_input(&call.arguments).unwrap_or_else(|| {
                invalid_inputs.push(content.len());
                json!({})
            });
            // The id only has to match the result sent back with it.
            let id = if call.id.is_empty() { format!("call_{index}") } else { call.id };
            content.push(Block::ToolUse { id, name: call.name, input, extra: call.extra });
        }
        Ok(Completion { content, stop_reason, usage: self.usage, invalid_inputs })
    }
}
