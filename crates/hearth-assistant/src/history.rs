//! Moving a saved chat to another model.
//!
//! Providers hand back private notes with an answer: signatures, encrypted
//! reasoning, their own item ids. They only make sense to the model that wrote
//! them, sent back with the same instructions and tools. Anything else can
//! get the request refused, so a chat that changes any of those drops the
//! notes and keeps what was said and done.

use crate::provider::{Block, Content, Message};
use std::collections::HashMap;

/// Drops everything only the model that wrote it can read. Returns whether
/// that changed anything.
pub fn detach(messages: &mut Vec<Message>) -> bool {
    let mut changed = false;
    let mut ids = HashMap::new();
    // Every provider accepts these, but not each other's.
    let mut plain_id = |old: &str| {
        let next = ids.len() + 1;
        ids.entry(old.to_string()).or_insert_with(|| format!("call_{next}")).clone()
    };
    for message in messages.iter_mut() {
        let Content::Blocks(blocks) = &mut message.content else { continue };
        let before = blocks.len();
        blocks.retain(|block| match block {
            Block::Thinking { .. } | Block::Opaque(_) => false,
            Block::Text { text, .. } => !text.trim().is_empty(),
            Block::ToolUse { .. } | Block::ToolResult(_) => true,
        });
        changed |= blocks.len() != before;
        for block in blocks {
            let id = match block {
                Block::Text { extra, .. } => {
                    changed |= !extra.is_empty();
                    extra.clear();
                    continue;
                }
                Block::ToolUse { id, extra, .. } => {
                    changed |= !extra.is_empty();
                    extra.clear();
                    id
                }
                Block::ToolResult(result) => &mut result.tool_use_id,
                Block::Thinking { .. } | Block::Opaque(_) => continue,
            };
            let plain = plain_id(id);
            changed |= *id != plain;
            *id = plain;
        }
    }
    messages.retain(|message| !matches!(&message.content, Content::Blocks(blocks) if blocks.is_empty()));
    changed
}

/// A short, stable name for everything a chat's private notes depend on.
/// FNV-1a: this only has to notice a change, not resist an attacker.
pub(crate) fn fingerprint(parts: &[&str]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for part in parts {
        for byte in part.bytes().chain([0]) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Role, ToolResult};
    use serde_json::{Map, Value, json};

    fn extra(key: &str) -> Map<String, Value> {
        Map::from_iter([(key.to_string(), json!("private"))])
    }

    #[test]
    fn a_chat_moves_to_another_model_without_the_first_ones_notes() {
        let mut messages = vec![
            Message::user("Why does it crash?"),
            Message::assistant(vec![
                Block::Thinking { thinking: "Look first.".into(), extra: extra("signature") },
                Block::Text { text: "Let me look.".into(), extra: extra("item") },
                Block::ToolUse {
                    id: "functions.list_mods:0".into(),
                    name: "list_mods".into(),
                    input: json!({}),
                    extra: extra("extra_content"),
                },
                Block::Opaque(json!({ "type": "fallback" })),
            ]),
            Message::tool_results(&[ToolResult {
                tool_use_id: "functions.list_mods:0".into(),
                content: "{}".into(),
                is_error: false,
            }]),
            Message::assistant(vec![Block::Thinking { thinking: "Done.".into(), extra: Map::new() }]),
        ];
        assert!(detach(&mut messages));
        assert!(!serde_json::to_string(&messages).unwrap().contains("private"));
        // The message that only held thinking is gone, not left empty.
        assert_eq!(messages.len(), 3);
        let Content::Blocks(blocks) = &messages[1].content else { panic!("blocks") };
        assert!(matches!(&blocks[0], Block::Text { text, .. } if text == "Let me look."));
        assert!(matches!(&blocks[1], Block::ToolUse { id, .. } if id == "call_1"));
        let Content::Blocks(results) = &messages[2].content else { panic!("blocks") };
        assert!(matches!(&results[0], Block::ToolResult(result) if result.tool_use_id == "call_1"));
        assert_eq!(messages[2].role, Role::User);
        assert!(!detach(&mut messages), "a second pass has nothing left to do");
    }

    #[test]
    fn a_plain_chat_is_left_alone() {
        let mut messages = vec![Message::user("Hi"), Message::assistant(vec![Block::Text { text: "Hello.".into(), extra: Map::new() }])];
        let before = serde_json::to_value(&messages).unwrap();
        assert!(!detach(&mut messages));
        assert_eq!(serde_json::to_value(&messages).unwrap(), before);
    }

    #[test]
    fn a_fingerprint_changes_with_any_part_and_with_where_parts_split() {
        let base = fingerprint(&["anthropic", "claude-opus-5-6", "system"]);
        assert_eq!(base, fingerprint(&["anthropic", "claude-opus-5-6", "system"]));
        assert_ne!(base, fingerprint(&["anthropic", "claude-sonnet-5-6", "system"]));
        assert_ne!(fingerprint(&["ab", "c"]), fingerprint(&["a", "bc"]));
        assert_eq!(base.len(), 16);
    }
}
