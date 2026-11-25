//! The tool loop. Read-only tools run immediately. Confirm tools pause the
//! loop until the app supplies a tool result for each of them.

use crate::provider::{Block, Message, Provider, StopReason, StreamPiece, ToolResult};
use crate::error::AssistantError;
use crate::schema::validate;
use crate::tools::find_tool;
use serde_json::Value;
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;

pub const MAX_TOOL_ROUNDS: u32 = 20;
pub const DECLINED: &str = "The user declined.";

pub type ToolFuture = Pin<Box<dyn Future<Output = Result<Value, String>> + Send>>;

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
    client: &dyn Provider,
    model: &str,
    system: &str,
    messages: &mut Vec<Message>,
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
        let mut completion = client.stream_turn(model, system, messages, on_event).await?;
        if completion.stop_reason == StopReason::ToolCalls {
            validate_tool_ids(&completion.content)?;
        } else {
            completion.content.retain(|block| !matches!(block, Block::ToolUse { .. }));
            if !completion.content.is_empty() {
                messages.push(Message::assistant(completion.content.clone()));
            }
        }
        match completion.stop_reason {
            StopReason::EndTurn => {
                return Ok(RunOutcome::Finished {
                    stop: StopKind::EndTurn,
                    notice: None,
                });
            }
            StopReason::Refusal => {
                return Ok(RunOutcome::Finished {
                    stop: StopKind::Refusal,
                    notice: Some("I can't help with that one.".into()),
                });
            }
            StopReason::MaxTokens => {
                return Ok(RunOutcome::Finished {
                    stop: StopKind::MaxTokens,
                    notice: Some("That answer was cut off. Ask me to continue.".into()),
                });
            }
            StopReason::Pause => {
                *tool_rounds += 1;
            }
            StopReason::ToolCalls => {
                let slots = execute_tools(&completion.content, &completion.invalid_inputs, host).await;
                messages.push(Message::assistant(completion.content));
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
        }
    }
}

fn validate_tool_ids(content: &[Block]) -> Result<(), AssistantError> {
    let mut ids = HashSet::new();
    for block in content {
        if let Block::ToolUse { id, .. } = block
            && (id.is_empty() || !ids.insert(id))
        {
            return Err(AssistantError::Incomplete);
        }
    }
    if ids.is_empty() || ids.len() > 32 {
        return Err(AssistantError::Incomplete);
    }
    Ok(())
}

pub fn declined_result(tool_use_id: impl Into<String>) -> ToolResult {
    ToolResult {
        tool_use_id: tool_use_id.into(),
        content: DECLINED.to_string(),
        is_error: false,
    }
}

pub fn tool_result_message(results: &[ToolResult]) -> Message {
    Message::tool_results(results)
}

async fn execute_tools(
    content: &[Block],
    invalid_inputs: &[usize],
    host: &(dyn Fn(String, Value) -> ToolFuture + Send + Sync),
) -> Vec<ToolSlot> {
    let mut slots = Vec::new();
    for (index, block) in content.iter().enumerate() {
        let Block::ToolUse { id, name, input, .. } = block else {
            continue;
        };
        let (id, name, input) = (id.clone(), name.clone(), input.clone());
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
        if validate(spec.schema(), &input).is_err() {
            tracing::debug!(tool = %name, "tool input rejected");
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
