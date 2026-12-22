use crate::AssistantError;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{future::Future, pin::Pin};

pub type ProviderTurn<'a> = Pin<Box<dyn Future<Output = Result<Completion, AssistantError>> + Send + 'a>>;

pub trait Provider: Send + Sync {
    fn stream_turn<'a>(
        &'a self,
        model: &'a str,
        system: &'a str,
        messages: &'a [Message],
        on_event: &'a mut (dyn FnMut(StreamPiece) + Send),
    ) -> ProviderTurn<'a>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Content,
}

impl Message {
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: Role::User, content: Content::Text(text.into()) }
    }

    pub fn assistant(blocks: Vec<Block>) -> Self {
        Self { role: Role::Assistant, content: Content::Blocks(blocks) }
    }

    pub fn tool_results(results: &[ToolResult]) -> Self {
        Self {
            role: Role::User,
            content: Content::Blocks(results.iter().cloned().map(Block::ToolResult).collect()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Content {
    Text(String),
    Blocks(Vec<Block>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text {
        #[serde(default)]
        text: String,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    ToolUse {
        #[serde(default)]
        id: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        input: Value,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    ToolResult(ToolResult),
    #[serde(untagged)]
    Opaque(Value),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub tool_use_id: String,
    pub content: String,
    pub is_error: bool,
}

impl ToolResult {
    /// For formats that have no way to mark a result as an error.
    pub(crate) fn as_text(&self) -> String {
        if self.is_error {
            json!({ "is_error": true, "error": self.content }).to_string()
        } else {
            self.content.clone()
        }
    }
}

#[derive(Debug, Clone)]
pub enum StreamPiece {
    Text(String),
    Thinking(String),
    /// A read-only tool is about to run. `skill` means it reads a guide.
    Tool { label: &'static str, skill: bool },
    /// Everything so far is now part of the messages. What comes in after
    /// this is lost if the turn gets cancelled.
    Kept,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    ToolCalls,
    MaxTokens,
    /// The whole chat no longer fits, so going on needs a new one.
    ContextFull,
    Refusal,
    Pause,
}

#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub content: Vec<Block>,
    pub stop_reason: StopReason,
    pub usage: Usage,
    /// Tool inputs that did not parse, by content block index.
    pub invalid_inputs: Vec<usize>,
}
