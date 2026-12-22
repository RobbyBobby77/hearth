//! The tool loop. Read-only tools run right away. Tools that change something
//! pause the loop until the app has the player's answer for each of them.

use crate::error::AssistantError;
use crate::history::detach;
use crate::provider::{Block, Message, Provider, StopReason, StreamPiece, ToolResult};
use crate::schema::validate;
use crate::skills::find_skill;
use crate::tools::{find_tool, tool_label};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;

pub const MAX_TOOL_ROUNDS: u32 = 20;
pub const DECLINED: &str = "The player said no.";
const MAX_CALLS: usize = 32;
const MAX_RESULT: usize = 24_000;
const MAX_PROBLEM: usize = 4_000;

pub type ToolFuture = Pin<Box<dyn Future<Output = Result<Value, String>> + Send>>;

#[derive(Debug, Clone)]
pub struct ToolSlot {
    pub tool_use_id: String,
    pub name: String,
    pub input: Value,
    /// `None` while the player still has to answer.
    pub result: Option<ToolResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKind {
    EndTurn,
    MaxTokens,
    ContextFull,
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

impl RunOutcome {
    fn finished(stop: StopKind, notice: Option<&str>) -> Self {
        Self::Finished { stop, notice: notice.map(str::to_string) }
    }
}

/// Runs until the model is done, needs the player's answer, or has taken
/// [`MAX_TOOL_ROUNDS`] steps.
///
/// `messages` gains what the model wrote, unchanged, and one message with the
/// results of each round of tools.
pub async fn run_turn(
    client: &dyn Provider,
    model: &str,
    system: &str,
    messages: &mut Vec<Message>,
    tool_rounds: &mut u32,
    host: &(dyn Fn(String, Value) -> ToolFuture + Send + Sync),
    on_event: &mut (dyn FnMut(StreamPiece) + Send),
) -> Result<RunOutcome, AssistantError> {
    let mut may_detach = true;
    loop {
        if *tool_rounds >= MAX_TOOL_ROUNDS {
            return Ok(RunOutcome::finished(
                StopKind::Stopped,
                Some("I stopped after several steps so this doesn't run on. Ask me to continue if you want."),
            ));
        }
        let mut emitted = false;
        let mut relay = |piece: StreamPiece| {
            emitted = true;
            on_event(piece);
        };
        let mut completion = match client.stream_turn(model, system, messages, &mut relay).await {
            // The model's private notes from earlier turns can stop being
            // valid, for example after an update on the provider's side. The
            // chat itself is still good without them.
            Err(AssistantError::Rejected { status: 400 | 404 }) if may_detach && !emitted && detach(messages) => {
                may_detach = false;
                continue;
            }
            outcome => outcome?,
        };
        if completion.stop_reason == StopReason::ToolCalls {
            validate_tool_ids(&completion.content)?;
        } else {
            keep_answer(&mut completion.content, completion.stop_reason);
        }
        let said_something = completion
            .content
            .iter()
            .any(|block| matches!(block, Block::Text { text, .. } if !text.trim().is_empty()));
        if completion.stop_reason != StopReason::ToolCalls && !completion.content.is_empty() {
            messages.push(Message::assistant(completion.content.clone()));
            on_event(StreamPiece::Kept);
        }
        match completion.stop_reason {
            StopReason::EndTurn => {
                let notice = (!said_something).then_some("I didn't get an answer. Ask again, or try another model.");
                return Ok(RunOutcome::finished(StopKind::EndTurn, notice));
            }
            StopReason::Refusal => {
                return Ok(RunOutcome::finished(
                    StopKind::Refusal,
                    Some("I can't help with that one. If this keeps happening, start a new chat."),
                ));
            }
            StopReason::MaxTokens => {
                return Ok(RunOutcome::finished(StopKind::MaxTokens, Some("That answer was cut off. Ask me to continue.")));
            }
            StopReason::ContextFull => {
                return Ok(RunOutcome::finished(
                    StopKind::ContextFull,
                    Some("This chat has reached the most this model can read. Start a new chat to keep going."),
                ));
            }
            StopReason::Pause => *tool_rounds += 1,
            StopReason::ToolCalls => {
                let slots = execute_tools(&completion.content, &completion.invalid_inputs, host, on_event).await;
                messages.push(Message::assistant(completion.content));
                *tool_rounds += 1;
                if slots.iter().any(|slot| slot.result.is_none()) {
                    return Ok(RunOutcome::NeedsConfirm { slots });
                }
                let results: Vec<_> = slots.into_iter().filter_map(|slot| slot.result).collect();
                messages.push(tool_result_message(&results));
                on_event(StreamPiece::Kept);
            }
        }
    }
}

/// Drops what can't be sent back from an answer that ended without tools:
/// calls that were cut off, and thinking that led nowhere.
fn keep_answer(content: &mut Vec<Block>, stop: StopReason) {
    if stop == StopReason::Pause {
        return;
    }
    content.retain(|block| !matches!(block, Block::ToolUse { .. }));
    while matches!(content.last(), Some(Block::Thinking { .. })) {
        content.pop();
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
    if ids.is_empty() || ids.len() > MAX_CALLS {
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

/// The result the model gets for one finished tool call.
pub fn tool_result(tool_use_id: impl Into<String>, outcome: Result<Value, String>) -> ToolResult {
    let (content, is_error) = match outcome {
        Ok(value) => (clip(&value.to_string(), MAX_RESULT), false),
        Err(problem) => (clip(&problem, MAX_PROBLEM), true),
    };
    ToolResult { tool_use_id: tool_use_id.into(), content, is_error }
}

async fn execute_tools(
    content: &[Block],
    invalid_inputs: &[usize],
    host: &(dyn Fn(String, Value) -> ToolFuture + Send + Sync),
    on_event: &mut (dyn FnMut(StreamPiece) + Send),
) -> Vec<ToolSlot> {
    let mut slots = Vec::new();
    for (index, block) in content.iter().enumerate() {
        let Block::ToolUse { id, name, input, .. } = block else {
            continue;
        };
        let outcome = if invalid_inputs.contains(&index) || input.is_null() {
            Some(Err("The input wasn't complete JSON. Send the whole input again.".into()))
        } else {
            match find_tool(name) {
                None => Some(Err(format!("There's no tool called {name}."))),
                Some(spec) => match validate(spec.schema(), input) {
                    Err(problem) => {
                        tracing::debug!(tool = %name, "tool input rejected");
                        Some(Err(format!("The input doesn't fit this tool: {problem}.")))
                    }
                    Ok(()) if spec.confirm => None,
                    Ok(()) => {
                        tracing::debug!(tool = %name, "running read-only tool");
                        let skill = name == "read_skill";
                        on_event(StreamPiece::Tool { label: tool_label(name, input), skill });
                        Some(if skill { read_skill(input) } else { host(name.clone(), input.clone()).await })
                    }
                },
            }
        };
        slots.push(ToolSlot {
            tool_use_id: id.clone(),
            name: name.clone(),
            input: input.clone(),
            result: outcome.map(|outcome| tool_result(id, outcome)),
        });
    }
    slots
}

fn read_skill(input: &Value) -> Result<Value, String> {
    input["name"]
        .as_str()
        .and_then(find_skill)
        .map(|skill| json!({ "skill": skill.name, "guide": skill.body }))
        .ok_or_else(|| "There's no skill with that name.".into())
}

fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}
