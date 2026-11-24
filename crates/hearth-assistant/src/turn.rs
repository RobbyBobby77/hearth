//! The tool loop. Read-only tools run immediately. Confirm tools pause the
//! loop until the app supplies a tool result for each of them.

use crate::client::{Client, StreamPiece};
use crate::error::AssistantError;
use crate::schema::validate;
use crate::tools::find_tool;
use serde_json::{Value, json};
use std::future::Future;
use std::pin::Pin;

pub const MAX_TOOL_ROUNDS: u32 = 20;
pub const DECLINED: &str = "The user declined.";

pub type ToolFuture = Pin<Box<dyn Future<Output = Result<Value, String>> + Send>>;

#[derive(Debug, Clone)]
pub struct ToolResult {
    pub tool_use_id: String,
    pub content: String,
    pub is_error: bool,
}

#[derive(Debug, Clone)]
pub struct ToolSlot {
    pub tool_use_id: String,
    pub name: String,
    pub input: Value,
    /// `None` while a confirm tool is waiting for the user.
    pub result: Option<ToolResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKind {
    EndTurn,
    MaxTokens,
    Refusal,
    Stopped,
}

#[derive(Debug)]
pub enum RunOutcome {
    Finished {
        stop: StopKind,
        notice: Option<String>,
    },
    NeedsConfirm {
        slots: Vec<ToolSlot>,
    },
}

/// Runs until the model stops, asks for confirmation, or the round cap hits.
///
/// `messages` gains the assistant turn (content unchanged, including thinking
/// signatures) and, when tools finish, one user turn holding every tool result.
pub async fn run_turn(
    client: &Client,
    model: &str,
    system: &str,
    messages: &mut Vec<Value>,
    tool_rounds: &mut u32,
    host: &(dyn Fn(String, Value) -> ToolFuture + Send + Sync),
    on_event: &mut (dyn FnMut(StreamPiece) + Send),
) -> Result<RunOutcome, AssistantError> {
    loop {
        if *tool_rounds >= MAX_TOOL_ROUNDS {
            return Ok(RunOutcome::Finished {
                stop: StopKind::Stopped,
                notice: Some(
                    "I stopped after several steps so this doesn't run on. Ask me to continue if you want."
                        .into(),
                ),
            });
        }
        let completion = client.complete(model, system, messages, on_event).await?;
        let invalid = completion.invalid_inputs.clone();
        messages.push(json!({
            "role": "assistant",
            "content": completion.content,
        }));
        match completion.stop_reason.as_str() {
            "end_turn" => {
                return Ok(RunOutcome::Finished {
                    stop: StopKind::EndTurn,
                    notice: None,
                });
            }
            "refusal" => {
                return Ok(RunOutcome::Finished {
                    stop: StopKind::Refusal,
                    notice: Some("I can't help with that one.".into()),
                });
            }
            "max_tokens" => {
                return Ok(RunOutcome::Finished {
                    stop: StopKind::MaxTokens,
                    notice: Some("That answer was cut off. Ask me to continue.".into()),
                });
            }
            "pause_turn" => {
                *tool_rounds += 1;
            }
            "tool_use" => {
                let slots = execute_tools(&completion.content, &invalid, host).await;
                if slots.is_empty() {
                    return Ok(RunOutcome::Finished {
                        stop: StopKind::EndTurn,
                        notice: None,
                    });
                }
                *tool_rounds += 1;
                if slots.iter().any(|slot| slot.result.is_none()) {
                    return Ok(RunOutcome::NeedsConfirm { slots });
                }
                let results = slots
                    .into_iter()
                    .filter_map(|slot| slot.result)
                    .collect::<Vec<_>>();
                messages.push(tool_result_message(&results));
                if *tool_rounds >= MAX_TOOL_ROUNDS {
                    return Ok(RunOutcome::Finished {
                        stop: StopKind::Stopped,
                        notice: Some(
                            "I stopped after several steps so this doesn't run on. Ask me to continue if you want."
                                .into(),
                        ),
                    });
                }
            }
            _ => {
                return Ok(RunOutcome::Finished {
                    stop: StopKind::EndTurn,
                    notice: None,
                });
            }
        }
    }
}

pub fn declined_result(tool_use_id: impl Into<String>) -> ToolResult {
    ToolResult {
        tool_use_id: tool_use_id.into(),
        content: DECLINED.to_string(),
        is_error: false,
    }
}

pub fn tool_result_message(results: &[ToolResult]) -> Value {
    json!({
        "role": "user",
        "content": results.iter().map(|result| json!({
            "type": "tool_result",
            "tool_use_id": result.tool_use_id,
            "content": result.content,
            "is_error": result.is_error,
        })).collect::<Vec<_>>(),
    })
}

async fn execute_tools(
    content: &[Value],
    invalid_inputs: &[usize],
    host: &(dyn Fn(String, Value) -> ToolFuture + Send + Sync),
) -> Vec<ToolSlot> {
    let mut slots = Vec::new();
    for (index, block) in content.iter().enumerate() {
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let id = block
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let name = block
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let input = block.get("input").cloned().unwrap_or(Value::Null);
        if invalid_inputs.contains(&index) || input.is_null() {
            slots.push(done(
                id,
                name,
                input,
                "That tool input was incomplete.",
                true,
            ));
            continue;
        }
        let Some(spec) = find_tool(&name) else {
            slots.push(done(id, name, input, "That tool is not available.", true));
            continue;
        };
        if let Err(problem) = validate(spec.schema(), &input) {
            tracing::debug!(tool = %name, %problem, "tool input rejected");
            slots.push(done(
                id,
                name,
                input,
                "That tool input didn't match what Hearth expected.",
                true,
            ));
            continue;
        }
        if spec.confirm {
            slots.push(ToolSlot {
                tool_use_id: id,
                name,
                input,
                result: None,
            });
            continue;
        }
        tracing::debug!(tool = %name, "running read-only tool");
        let outcome = host(name.clone(), input.clone()).await;
        match outcome {
            Ok(value) => slots.push(done(
                id,
                name,
                input,
                &clip(
                    &serde_json::to_string(&value).unwrap_or_else(|_| "{}".into()),
                    24_000,
                ),
                false,
            )),
            Err(message) => slots.push(done(id, name, input, &clip(&message, 4_000), true)),
        }
    }
    slots
}

fn done(
    tool_use_id: String,
    name: String,
    input: Value,
    content: &str,
    is_error: bool,
) -> ToolSlot {
    ToolSlot {
        tool_use_id: tool_use_id.clone(),
        name,
        input,
        result: Some(ToolResult {
            tool_use_id,
            content: content.to_string(),
            is_error,
        }),
    }
}

fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}
