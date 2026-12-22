//! OpenAI Responses: the request body and the answer stream.
//! https://developers.openai.com/api/docs/guides/streaming-responses
//! https://developers.openai.com/api/docs/guides/function-calling
//!
//! Hearth asks OpenAI not to store the chat, so each request replays it. Items
//! the model wrote go back exactly as they came, reasoning included.

use crate::AssistantError;
use crate::client::Assembler;
use crate::error::classify_event;
use crate::provider::{Block, Completion, Content, Message, StopReason, StreamPiece, Usage};
use crate::tools::tools;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const MAX_ITEMS: u64 = 512;
/// Where a block keeps the item it came from.
const ITEM: &str = "item";

pub(crate) fn request_body(model: &str, system: &str, messages: &[Message]) -> Value {
    let tools: Vec<Value> = tools()
        .iter()
        .map(|tool| {
            json!({
                "type": "function",
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.schema(),
                "strict": false,
            })
        })
        .collect();
    json!({
        "model": model,
        "instructions": system,
        "input": input_items(messages),
        "tools": tools,
        "stream": true,
        "store": false,
    })
}

fn input_items(messages: &[Message]) -> Vec<Value> {
    let mut items = Vec::new();
    for message in messages {
        match &message.content {
            Content::Text(text) => items.push(json!({ "role": message.role, "content": text })),
            Content::Blocks(blocks) => items.extend(blocks.iter().filter_map(input_item)),
        }
    }
    items
}

fn input_item(block: &Block) -> Option<Value> {
    match block {
        Block::Text { text, extra } => {
            Some(extra.get(ITEM).cloned().unwrap_or_else(|| json!({ "role": "assistant", "content": text })))
        }
        Block::Thinking { extra, .. } => extra.get(ITEM).cloned(),
        Block::ToolUse { id, name, input, extra } => Some(extra.get(ITEM).cloned().unwrap_or_else(
            || json!({ "type": "function_call", "call_id": id, "name": name, "arguments": input.to_string() }),
        )),
        Block::ToolResult(result) => Some(json!({
            "type": "function_call_output",
            "call_id": result.tool_use_id,
            "output": result.as_text(),
        })),
        Block::Opaque(value) => value.get(ITEM).cloned(),
    }
}

enum End {
    Completed,
    Incomplete(StopReason),
}

#[derive(Default)]
pub(crate) struct ResponsesStream {
    items: BTreeMap<u64, Value>,
    end: Option<End>,
    usage: Usage,
    wrote_text: bool,
}

impl Assembler for ResponsesStream {
    fn push(&mut self, data: &str, emit: &mut dyn FnMut(StreamPiece)) -> Result<bool, AssistantError> {
        let value: Value = serde_json::from_str(data).map_err(|_| AssistantError::Incomplete)?;
        let response = &value["response"];
        match value["type"].as_str().unwrap_or_default() {
            "response.output_item.added" => {
                if self.wrote_text && value["item"]["type"] == "message" {
                    emit(StreamPiece::Text("\n\n".into()));
                }
            }
            "response.output_item.done" => {
                let index = value["output_index"].as_u64().filter(|index| *index < MAX_ITEMS).ok_or(AssistantError::Incomplete)?;
                self.items.insert(index, value["item"].clone());
            }
            "response.output_text.delta" | "response.refusal.delta" => {
                if let Some(text) = value["delta"].as_str().filter(|text| !text.is_empty()) {
                    self.wrote_text = true;
                    emit(StreamPiece::Text(text.into()));
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(text) = value["delta"].as_str().filter(|text| !text.is_empty()) {
                    emit(StreamPiece::Thinking(text.into()));
                }
            }
            "response.completed" => {
                self.close(response);
                self.end = Some(End::Completed);
            }
            "response.incomplete" => {
                self.close(response);
                self.end = Some(End::Incomplete(match response["incomplete_details"]["reason"].as_str() {
                    Some("content_filter") => StopReason::Refusal,
                    _ => StopReason::MaxTokens,
                }));
            }
            "response.failed" => return Err(classify_event(&response["error"])),
            "error" => return Err(classify_event(value.get("error").filter(|error| error.is_object()).unwrap_or(&value))),
            _ => {}
        }
        Ok(self.end.is_some())
    }

    fn finish(self: Box<Self>) -> Result<Completion, AssistantError> {
        let end = self.end.ok_or(AssistantError::Incomplete)?;
        let mut content = Vec::new();
        let mut invalid_inputs = Vec::new();
        for item in self.items.into_values() {
            match item["type"].as_str().unwrap_or_default() {
                "message" => {
                    let text = message_text(&item);
                    if !text.trim().is_empty() {
                        content.push(Block::Text { text, extra: keep(item) });
                    }
                }
                // Without its encrypted half, reasoning can't be sent back.
                "reasoning" if item["encrypted_content"].as_str().is_some_and(|text| !text.is_empty()) => {
                    content.push(Block::Thinking { thinking: reasoning_text(&item), extra: keep(item) });
                }
                "reasoning" => {}
                "function_call" => {
                    let arguments = item["arguments"].as_str().unwrap_or_default();
                    let input = crate::tools::parse_input(arguments).unwrap_or_else(|| {
                        invalid_inputs.push(content.len());
                        json!({})
                    });
                    content.push(Block::ToolUse {
                        id: item["call_id"].as_str().unwrap_or_default().into(),
                        name: item["name"].as_str().unwrap_or_default().into(),
                        input,
                        extra: keep(item),
                    });
                }
                _ => content.push(Block::Opaque(json!({ "type": ITEM, ITEM: item }))),
            }
        }
        let stop_reason = match end {
            End::Completed if content.iter().any(|block| matches!(block, Block::ToolUse { .. })) => StopReason::ToolCalls,
            End::Completed => StopReason::EndTurn,
            End::Incomplete(reason) => {
                // Half an answer can't be replayed item by item: reasoning
                // without what it led to is refused. Its words still can.
                invalid_inputs.clear();
                content.retain_mut(|block| match block {
                    Block::Text { extra, .. } => {
                        extra.clear();
                        true
                    }
                    _ => false,
                });
                reason
            }
        };
        Ok(Completion { content, stop_reason, usage: self.usage, invalid_inputs })
    }
}

impl ResponsesStream {
    fn close(&mut self, response: &Value) {
        let usage = &response["usage"];
        self.usage.input_tokens = usage["input_tokens"].as_u64().unwrap_or(0);
        self.usage.output_tokens = usage["output_tokens"].as_u64().unwrap_or(0);
        self.usage.cache_read_input_tokens = usage["input_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0);
        // Some services that copy this format only list items at the end.
        if self.items.is_empty()
            && let Some(output) = response["output"].as_array()
        {
            self.items = (0..MAX_ITEMS).zip(output.iter().cloned()).collect();
        }
    }
}

fn keep(item: Value) -> Map<String, Value> {
    Map::from_iter([(ITEM.to_string(), item)])
}

fn message_text(item: &Value) -> String {
    item["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str().or_else(|| part["refusal"].as_str()))
        .collect()
}

fn reasoning_text(item: &Value) -> String {
    item["summary"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}
