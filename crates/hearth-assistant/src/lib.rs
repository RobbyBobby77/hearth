//! Ask Hearth's provider adapters and confirmation-gated tool loop.

mod client;
mod chat_completions;
mod error;
mod prompt;
mod schema;
mod provider;
mod sse;
mod tools;
mod turn;

pub use client::{Client, messages_url};
pub use provider::{Block, Completion, Content, Message, Provider, ProviderTurn, Role, StopReason, StreamPiece, ToolResult, Usage};
pub use error::AssistantError;
pub use chat_completions::{ChatClient, Preset, compatible_base};
pub use prompt::system_prompt;
pub use tools::{ToolSpec, find_tool, tool_label, tools};
pub use turn::{
    DECLINED, MAX_TOOL_ROUNDS, RunOutcome, StopKind, ToolFuture, ToolSlot,
    declined_result, run_turn, tool_result_message,
};

pub fn can_dispatch(name: &str, input: &serde_json::Value, confirmed: bool) -> bool {
    find_tool(name).is_some_and(|tool| tool.confirm == confirmed && schema::validate(tool.schema(), input).is_ok())
}

pub fn valid_confirmation(name: &str, input: &serde_json::Value) -> bool {
    can_dispatch(name, input, true)
}

pub const DEFAULT_MODEL: &str = "claude-opus-5-5";

pub struct ModelChoice {
    pub id: &'static str,
    pub blurb: &'static str,
}

pub const MODELS: &[ModelChoice] = &[
    ModelChoice {
        id: "claude-opus-5-5",
        blurb: "most capable",
    },
    ModelChoice {
        id: "claude-sonnet-5-5",
        blurb: "faster, cheaper",
    },
    ModelChoice {
        id: "claude-haiku-5-5",
        blurb: "fastest, cheapest",
    },
];

pub fn known_model(id: &str) -> Option<&'static str> {
    MODELS
        .iter()
        .find(|model| model.id == id)
        .map(|model| model.id)
}

/// A plausible Anthropic key. Checked before the key is sent anywhere.
pub fn plausible_api_key(key: &str) -> bool {
    let key = key.trim();
    (20..=1024).contains(&key.len())
        && key.starts_with("sk-ant-")
        && !key.chars().any(char::is_whitespace)
        && !key.contains("://")
}

/// Replaces known personal folder prefixes with `<user>`.
///
/// Matching is ASCII case-insensitive. A prefix is also tried with slashes flipped.
pub fn redact_paths(input: &str, prefixes: &[String]) -> String {
    let mut ordered: Vec<&str> = prefixes
        .iter()
        .map(String::as_str)
        .filter(|prefix| prefix.len() >= 3)
        .collect();
    ordered.sort_by_key(|prefix| std::cmp::Reverse(prefix.len()));
    ordered.dedup();
    let mut out = input.to_string();
    for prefix in ordered {
        out = replace_ascii_ci(&out, prefix, "<user>");
        let flipped = flip_slashes(prefix);
        if flipped != prefix {
            out = replace_ascii_ci(&out, &flipped, "<user>");
        }
    }
    out
}

fn flip_slashes(prefix: &str) -> String {
    if prefix.contains('\\') {
        prefix.replace('\\', "/")
    } else {
        prefix.replace('/', "\\")
    }
}

fn replace_ascii_ci(hay: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return hay.to_string();
    }
    let needle_bytes = needle.as_bytes();
    let hay_bytes = hay.as_bytes();
    let mut out = String::with_capacity(hay.len());
    let mut index = 0;
    while index < hay_bytes.len() {
        let fits = index + needle_bytes.len() <= hay_bytes.len()
            && hay.is_char_boundary(index)
            && hay.is_char_boundary(index + needle_bytes.len())
            && eq_ascii_ci(&hay_bytes[index..index + needle_bytes.len()], needle_bytes);
        if fits {
            out.push_str(replacement);
            index += needle_bytes.len();
        } else {
            let ch = hay[index..].chars().next().unwrap_or('\u{FFFD}');
            out.push(ch);
            index += ch.len_utf8();
        }
    }
    out
}

fn eq_ascii_ci(left: &[u8], right: &[u8]) -> bool {
    left.eq_ignore_ascii_case(right)
}

#[cfg(test)]
mod tests;

async fn model_ids(response: reqwest::Response) -> Result<Vec<String>, AssistantError> {
    let bytes = chat_completions::read_bounded(response, client::MAX_STREAM_BYTES).await?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| AssistantError::Incomplete)?;
    let models = value["data"].as_array().ok_or(AssistantError::Incomplete)?;
    let mut ids: Vec<_> = models.iter()
        .filter_map(|item| item["id"].as_str().map(str::to_owned)).collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

#[cfg(test)]
mod chat_completions_tests;
