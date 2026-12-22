//! Ask Hearth: provider adapters, the instructions and skills the model gets,
//! and a tool loop that waits for the player before anything changes.
//!
//! This crate knows nothing about Hearth's own data. The desktop app runs the
//! tools and decides what a model gets to see.

mod chat_completions;
mod client;
mod error;
mod history;
mod messages;
mod models;
mod preset;
mod prompt;
mod provider;
mod responses;
mod schema;
mod skills;
mod sse;
mod tools;
mod turn;

pub use client::Client;
pub use error::AssistantError;
pub use history::detach;
pub use models::{ModelOption, suggested_models};
pub use preset::{KeyProblem, Preset, Wire, compatible_base};
pub use prompt::system_prompt;
pub use provider::{Block, Completion, Content, Message, Provider, ProviderTurn, Role, StopReason, StreamPiece, ToolResult, Usage};
pub use skills::{Skill, find_skill, skills};
pub use tools::{ToolSpec, find_tool, tool_label, tools};
pub use turn::{
    DECLINED, MAX_TOOL_ROUNDS, RunOutcome, StopKind, ToolFuture, ToolSlot,
    declined_result, run_turn, tool_result, tool_result_message,
};

/// Whether a tool may run now. `confirmed` has to match what the tool needs,
/// so nothing that changes the setup can run as if it only read it.
pub fn can_dispatch(name: &str, input: &serde_json::Value, confirmed: bool) -> bool {
    find_tool(name).is_some_and(|tool| tool.confirm == confirmed && schema::validate(tool.schema(), input).is_ok())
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
