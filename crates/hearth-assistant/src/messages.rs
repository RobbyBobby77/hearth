//! Anthropic Messages: the request body and the answer stream.
//! https://platform.claude.com/docs/en/api/messages
//!
//! Thinking blocks are rebuilt from the stream and kept whole, because the
//! next turn has to send them back unchanged.

use crate::client::Assembler;
use crate::error::classify_event;
use crate::provider::{Block, Completion, Content, Message, Role, StopReason, StreamPiece, Usage};
use crate::tools::tools;
use crate::AssistantError;
use serde_json::{Map, Value, json};

pub(crate) const VERSION: &str = "2026-10-21";
/// Lets Anthropic answer with another Claude model when the first declines.
/// https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/server-side-fallback
pub(crate) const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const FALLBACK_MODELS: &[&str] = &[
    "claude-fable-5-2",
    "claude-fable-5-1",
    "claude-fable-5",
    "claude-opus-5-6",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-6",
    "claude-sonnet-5-5",
];
const MAX_TOKENS: u32 = 32_000;
const MAX_CONTENT_BLOCKS: usize = 512;

pub(crate) fn falls_back(model: &str) -> bool {
    FALLBACK_MODELS.contains(&model)
}

/// `direct` is true when Anthropic itself gets the request. Other services
/// that copy this format may refuse its newer fields.
pub(crate) fn request_body(model: &str, system: &str, messages: &[Message], direct: bool) -> Value {
    let tools: Vec<Value> = tools()
        .iter()
        .map(|tool| {
            let mut wire = json!({
                "name": tool.name,
                "description": tool.description,
                "input_schema": tool.schema(),
            });
            if direct {
                // Inputs arrive as they are written. `turn` checks each one
                // against its schema, because the API no longer does.
                wire["eager_input_streaming"] = json!(true);
            }
            wire
        })
        .collect();
    let mut body = json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "stream": true,
        "system": [{ "type": "text", "text": system, "cache_control": { "type": "ephemeral" } }],
        "messages": wire_messages(messages),
        "tools": tools,
    });
    if thinks_adaptively(model) {
        body["thinking"] = json!({ "type": "adaptive", "display": "summarized" });
        body["output_config"] = json!({ "effort": "medium" });
    }
    if direct && falls_back(model) {
        body["fallbacks"] = json!("default");
    }
    body
}

/// Adaptive thinking and effort arrived with Claude 4.6. Older models, and
/// other companies' models behind this format, refuse both.
fn thinks_adaptively(model: &str) -> bool {
    claude_version(model).is_some_and(|version| version >= (4, 6))
}

/// `claude-<line>-<major>[-<minor>]`, ignoring a trailing date.
fn claude_version(model: &str) -> Option<(u32, u32)> {
    let mut parts = model.strip_prefix("claude-")?.split('-');
    if !parts.next()?.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return None;
    }
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|part| part.parse().ok()).filter(|minor| *minor < 100);
    Some((major, minor.unwrap_or(0)))
}

fn wire_messages(messages: &[Message]) -> Vec<Value> {
    let mut wire: Vec<Value> = messages
        .iter()
        .map(|message| {
            let content = match &message.content {
                Content::Text(text) => json!([{ "type": "text", "text": text }]),
                Content::Blocks(blocks) => json!(blocks),
            };
            json!({ "role": message.role, "content": content })
        })
        .collect();
    // Everything up to the newest question or tool result can be reused by the
    // next request, which makes long chats much cheaper.
    if let Some(index) = messages.iter().rposition(|message| message.role == Role::User)
        && let Some(last) = wire[index]["content"].as_array_mut().and_then(|blocks| blocks.last_mut())
    {
        last["cache_control"] = json!({ "type": "ephemeral" });
    }
    wire
}

struct WireBlock {
    obj: Map<String, Value>,
    input: String,
    invalid_input: bool,
}

#[derive(Default)]
pub(crate) struct MessagesStream {
    blocks: Vec<WireBlock>,
    stop_reason: String,
    usage: Usage,
    stopped: bool,
    open: Option<usize>,
}

impl Assembler for MessagesStream {
    fn push(&mut self, data: &str, emit: &mut dyn FnMut(StreamPiece)) -> Result<bool, AssistantError> {
        let value: Value = serde_json::from_str(data).map_err(|_| AssistantError::Incomplete)?;
        match value["type"].as_str().unwrap_or_default() {
            "message_stop" => self.stopped = true,
            "error" => return Err(classify_event(&value["error"])),
            "message_start" => absorb_usage(&mut self.usage, &value["message"]["usage"]),
            "message_delta" => {
                if let Some(reason) = value["delta"]["stop_reason"].as_str() {
                    self.stop_reason = reason.to_string();
                }
                absorb_usage(&mut self.usage, &value["usage"]);
            }
            "content_block_start" => {
                let index = block_index(&value)?;
                if self.open.is_some() || index != self.blocks.len() || index >= MAX_CONTENT_BLOCKS {
                    return Err(AssistantError::Incomplete);
                }
                let obj = value["content_block"].as_object().ok_or(AssistantError::Incomplete)?.clone();
                self.blocks.push(WireBlock { obj, input: String::new(), invalid_input: false });
                self.open = Some(index);
            }
            "content_block_delta" => {
                let index = block_index(&value)?;
                if self.open != Some(index) {
                    return Err(AssistantError::Incomplete);
                }
                if let Some(block) = self.blocks.get_mut(index) {
                    apply_delta(block, &value["delta"], emit);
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
            // Pings, and whatever event Anthropic adds next.
            _ => {}
        }
        Ok(self.stopped)
    }

    fn finish(self: Box<Self>) -> Result<Completion, AssistantError> {
        if !self.stopped || self.stop_reason.is_empty() || self.open.is_some() {
            return Err(AssistantError::Incomplete);
        }
        let stop_reason = match self.stop_reason.as_str() {
            "tool_use" => StopReason::ToolCalls,
            "refusal" => StopReason::Refusal,
            "max_tokens" => StopReason::MaxTokens,
            "model_context_window_exceeded" => StopReason::ContextFull,
            "pause_turn" => StopReason::Pause,
            _ => StopReason::EndTurn,
        };
        // Text the first model wrote stays. Its thinking and tool calls don't
        // belong to the model that took over.
        let handover = self.blocks.iter().rposition(|block| block.obj.get("type").is_some_and(|kind| kind == "fallback"));
        let mut invalid_inputs = Vec::new();
        let mut content = Vec::new();
        for (index, block) in self.blocks.into_iter().enumerate() {
            let kind = block.obj.get("type").and_then(Value::as_str).unwrap_or_default();
            let earlier_model = handover.is_some_and(|boundary| index < boundary);
            if earlier_model && !matches!(kind, "text" | "fallback") {
                continue;
            }
            // Sending an empty text block back is refused.
            if kind == "text" && block.obj.get("text").and_then(Value::as_str).is_none_or(str::is_empty) {
                continue;
            }
            if block.invalid_input {
                invalid_inputs.push(content.len());
            }
            content.push(serde_json::from_value::<Block>(Value::Object(block.obj)).map_err(|_| AssistantError::Incomplete)?);
        }
        Ok(Completion { content, stop_reason, usage: self.usage, invalid_inputs })
    }
}

fn block_index(value: &Value) -> Result<usize, AssistantError> {
    value["index"]
        .as_u64()
        .and_then(|index| usize::try_from(index).ok())
        .ok_or(AssistantError::Incomplete)
}

fn apply_delta(block: &mut WireBlock, delta: &Value, emit: &mut dyn FnMut(StreamPiece)) {
    match delta["type"].as_str().unwrap_or_default() {
        "text_delta" => {
            let piece = delta["text"].as_str().unwrap_or_default();
            append(&mut block.obj, "text", piece);
            if !piece.is_empty() {
                emit(StreamPiece::Text(piece.to_string()));
            }
        }
        "thinking_delta" => {
            let piece = delta["thinking"].as_str().unwrap_or_default();
            append(&mut block.obj, "thinking", piece);
            if !piece.is_empty() {
                emit(StreamPiece::Thinking(piece.to_string()));
            }
        }
        "signature_delta" => append(&mut block.obj, "signature", delta["signature"].as_str().unwrap_or_default()),
        "input_json_delta" => block.input.push_str(delta["partial_json"].as_str().unwrap_or_default()),
        _ => {}
    }
}

fn finish_input(block: &mut WireBlock) {
    if block.obj.get("type").and_then(Value::as_str) != Some("tool_use") {
        return;
    }
    if block.input.trim().is_empty() {
        block.obj.entry("input").or_insert_with(|| json!({}));
        return;
    }
    let input = serde_json::from_str::<Value>(&block.input).unwrap_or_else(|_| {
        block.invalid_input = true;
        json!({})
    });
    block.obj.insert("input".into(), input);
}

fn append(obj: &mut Map<String, Value>, key: &str, piece: &str) {
    let slot = obj.entry(key).or_insert_with(|| json!(""));
    match slot {
        Value::String(text) => text.push_str(piece),
        other => *other = json!(piece),
    }
}

fn absorb_usage(usage: &mut Usage, value: &Value) {
    for (slot, key) in [
        (&mut usage.input_tokens, "input_tokens"),
        (&mut usage.output_tokens, "output_tokens"),
        (&mut usage.cache_read_input_tokens, "cache_read_input_tokens"),
        (&mut usage.cache_creation_input_tokens, "cache_creation_input_tokens"),
    ] {
        if let Some(count) = value[key].as_u64() {
            *slot = count;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claude_4_6_and_newer_get_adaptive_thinking() {
        for model in ["claude-opus-5-6", "claude-sonnet-4-6", "claude-haiku-5-5", "claude-fable-5", "claude-opus-4-8"] {
            let body = request_body(model, "s", &[], true);
            assert_eq!(body["thinking"], json!({ "type": "adaptive", "display": "summarized" }), "{model}");
            assert_eq!(body["output_config"], json!({ "effort": "medium" }), "{model}");
        }
        for model in ["claude-haiku-4-5", "claude-sonnet-4-5-20250929", "claude-opus-4-5", "claude-3-5-haiku-20241022", "qwen3.8-flash"] {
            let body = request_body(model, "s", &[], true);
            assert!(body.get("thinking").is_none() && body.get("output_config").is_none(), "{model}");
        }
    }

    #[test]
    fn newer_fields_go_only_to_anthropic_itself() {
        let direct = request_body("claude-opus-5-6", "s", &[Message::user("hi")], true);
        assert_eq!(direct["fallbacks"], "default");
        assert_eq!(direct["tools"][0]["eager_input_streaming"], true);
        let relayed = request_body("claude-opus-5-6", "s", &[Message::user("hi")], false);
        assert!(relayed.get("fallbacks").is_none());
        assert!(relayed["tools"][0].get("eager_input_streaming").is_none());
        // Haiku has no fallback on Anthropic's side.
        assert!(request_body("claude-haiku-5-5", "s", &[], true).get("fallbacks").is_none());
    }

    #[test]
    fn caching_marks_the_instructions_and_the_newest_user_turn_only() {
        let messages = [
            Message::user("first"),
            Message::assistant(vec![Block::Text { text: "answer".into(), extra: Map::new() }]),
            Message::user("second"),
        ];
        let body = request_body("claude-opus-5-6", "s", &messages, true);
        assert_eq!(body["system"][0]["cache_control"], json!({ "type": "ephemeral" }));
        assert_eq!(body["messages"][2]["content"][0]["cache_control"], json!({ "type": "ephemeral" }));
        assert_eq!(body.to_string().matches("cache_control").count(), 2);
        assert_eq!(body["messages"][0]["content"], json!([{ "type": "text", "text": "first" }]));
    }

    #[test]
    fn no_field_that_current_claude_models_refuse_is_sent() {
        let body = request_body("claude-opus-5-6", "s", &[Message::user("hi")], true);
        for field in ["temperature", "top_p", "top_k", "tool_choice"] {
            assert!(body.get(field).is_none(), "{field}");
        }
        // Strict schemas don't allow the number limits Hearth's tools use.
        assert!(!body.to_string().contains("\"strict\""));
    }
}
