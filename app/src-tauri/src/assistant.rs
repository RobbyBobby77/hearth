//! Ask Hearth: key storage, the tool host, and saved chats.
//!
//! The HTTP loop lives in `hearth-assistant`. This module runs tools against
//! the open game and never writes the API key to the database, logs, or UI.

use crate::ctx::{AppCtx, Ctx, blocking, lock};
use crate::error::{CmdError, CmdResult};
use hearth_assistant::{
    AssistantError, Client, DEFAULT_MODEL, MODELS, RunOutcome, StreamPiece, ToolFuture, ToolResult,
    declined_result, known_model, plausible_api_key, redact_paths, run_turn, system_prompt,
    tool_label, tool_result_message,
};
use hearth_core::{ConflictWinner, GameFamily, GameStore, ModId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tauri::{Manager, State};

const KEY_USER: &str = "anthropic-api-key";
const MODEL_KEY: &str = "assistant.model";
const FILE_CAP: usize = 200;
const WALK_CAP: usize = 8_000;
const NAME_CAP: usize = 12;
const PATH_CAP: usize = 8;
const MOD_CAP: usize = 400;
const PLUGIN_CAP: usize = 300;
const LOG_CAP: usize = 80;
const LOG_TAIL: usize = 256 * 1024;
const NEXUS_FILE_CAP: usize = 25;

#[derive(Default)]
pub struct AssistantGate {
    turn: tokio::sync::Mutex<()>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelOption {
    id: String,
    blurb: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AssistantStatus {
    has_key: bool,
    model: String,
    models: Vec<ModelOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TranscriptItem {
    kind: String,
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tool_use_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    button: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decision: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedResult {
    content: String,
    is_error: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedSlot {
    tool_use_id: String,
    name: String,
    input: Value,
    #[serde(default)]
    result: Option<SavedResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ChatFile {
    #[serde(default)]
    messages: Vec<Value>,
    #[serde(default)]
    transcript: Vec<TranscriptItem>,
    #[serde(default)]
    tool_rounds: u32,
    #[serde(default)]
    context_sent: bool,
    #[serde(default)]
    pending: Option<Vec<SavedSlot>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatView {
    transcript: Vec<TranscriptItem>,
    pending: bool,
}

#[derive(Clone, Serialize)]
struct Delta {
    kind: &'static str,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

fn status_of(ctx: &AppCtx) -> AssistantStatus {
    AssistantStatus {
        has_key: has_key(),
        model: model_id(ctx),
        models: MODELS
            .iter()
            .map(|model| ModelOption {
                id: model.id.to_string(),
                blurb: model.blurb.to_string(),
            })
            .collect(),
    }
}

fn has_key() -> bool {
    keyring_entry()
        .and_then(|entry| entry.get_password())
        .is_ok_and(|key| !key.trim().is_empty())
}

fn load_key() -> CmdResult<String> {
    let key = keyring_entry()
        .and_then(|entry| entry.get_password())
        .map_err(|_| CmdError::user("Add your Anthropic API key in Settings to use Ask Hearth."))?;
    if key.trim().is_empty() {
        return Err(CmdError::user(
            "Add your Anthropic API key in Settings to use Ask Hearth.",
        ));
    }
    Ok(key)
}

fn keyring_entry() -> Result<keyring::Entry, keyring::Error> {
    keyring::Entry::new(&crate::nexus::credential_service(), KEY_USER)
}

fn model_id(ctx: &AppCtx) -> String {
    ctx.store()
        .get_setting::<String>(MODEL_KEY)
        .ok()
        .flatten()
        .filter(|id| known_model(id).is_some())
        .unwrap_or_else(|| DEFAULT_MODEL.to_string())
}

fn anthropic_client(key: String) -> Result<Client, AssistantError> {
    match std::env::var("HEARTH_ANTHROPIC_API_BASE") {
        Ok(base) if !base.trim().is_empty() => Client::with_base(key, base.trim()),
        _ => Client::new(key),
    }
}

fn chat_path(ctx: &AppCtx, game_id: &str) -> CmdResult<PathBuf> {
    if game_id.is_empty() || game_id.contains(['/', '\\']) || game_id.contains("..") {
        return Err(CmdError::user("That game isn't available."));
    }
    Ok(ctx
        .paths
        .root
        .join("assistant")
        .join(format!("{game_id}.json")))
}

fn load_chat(path: &Path) -> ChatFile {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_chat(path: &Path, chat: &ChatFile) -> CmdResult<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|_| CmdError::user("Couldn't save the chat."))?;
    }
    let body =
        serde_json::to_vec_pretty(chat).map_err(|_| CmdError::user("Couldn't save the chat."))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body).map_err(|_| CmdError::user("Couldn't save the chat."))?;
    if path.exists() {
        std::fs::remove_file(path).map_err(|_| CmdError::user("Couldn't save the chat."))?;
    }
    std::fs::rename(&tmp, path).map_err(|_| CmdError::user("Couldn't save the chat."))?;
    Ok(())
}

fn chat_view(chat: &ChatFile) -> ChatView {
    ChatView {
        transcript: chat.transcript.clone(),
        pending: chat
            .pending
            .as_ref()
            .is_some_and(|slots| slots.iter().any(|slot| slot.result.is_none())),
    }
}

fn plain(kind: &str, text: impl Into<String>) -> TranscriptItem {
    TranscriptItem {
        kind: kind.to_string(),
        text: text.into(),
        name: None,
        tool_use_id: None,
        button: None,
        decision: None,
    }
}

fn clip_text(text: Option<String>, max_chars: usize) -> Option<String> {
    text.map(|text| shorten(&text, max_chars))
}

fn shorten(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut end = 0;
    for (index, ch) in text.char_indices().take(max_chars) {
        end = index + ch.len_utf8();
    }
    let mut out = text[..end].to_string();
    out.push('…');
    out
}

fn prefixes(ctx: &AppCtx, active: &crate::ctx::ActiveGame) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["USERPROFILE", "HOME"] {
        if let Some(value) = std::env::var_os(key) {
            let text = value.to_string_lossy().into_owned();
            if text.len() >= 3 {
                out.push(text);
            }
        }
    }
    out.push(active.install.path.display().to_string());
    out.push(active.staging_root.display().to_string());
    out.push(ctx.paths.root.display().to_string());
    out
}

fn redact_text(ctx: &AppCtx, active: &crate::ctx::ActiveGame, text: &str) -> String {
    redact_paths(text, &prefixes(ctx, active))
}

fn redact_value(ctx: &AppCtx, active: &crate::ctx::ActiveGame, value: Value) -> Value {
    let prefixes = prefixes(ctx, active);
    redact_with(&prefixes, value)
}

fn redact_with(prefixes: &[String], value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_paths(&text, prefixes)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| redact_with(prefixes, item))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, item)| (key, redact_with(prefixes, item)))
                .collect(),
        ),
        other => other,
    }
}

fn try_lock(gate: &AssistantGate) -> CmdResult<tokio::sync::MutexGuard<'_, ()>> {
    gate.turn
        .try_lock()
        .map_err(|_| CmdError::user("Ask Hearth is still answering."))
}

#[tauri::command]
pub fn assistant_status(ctx: State<'_, Ctx>) -> AssistantStatus {
    status_of(ctx.inner())
}

/// Saves a key from the clipboard, or from the field when the clipboard isn't a key.
/// The clipboard is read only because the user clicked Paste & save.
#[tauri::command]
pub fn assistant_save_key(
    ctx: State<'_, Ctx>,
    typed: Option<String>,
) -> CmdResult<AssistantStatus> {
    let typed = typed.unwrap_or_default();
    let typed = typed.trim();
    let clip = clipboard_text();
    let key = if clip.as_deref().is_some_and(plausible_api_key) {
        clip.unwrap_or_default()
    } else if plausible_api_key(typed) {
        typed.to_string()
    } else if clip.is_none() && typed.is_empty() {
        return Err(CmdError::user("The clipboard is empty."));
    } else {
        return Err(CmdError::user(
            "That doesn't look like an Anthropic API key.",
        ));
    };
    let entry =
        keyring_entry().map_err(|_| CmdError::user("Couldn't open Windows Credential Manager."))?;
    entry
        .set_password(&key)
        .map_err(|_| CmdError::user("Couldn't save the key securely."))?;
    tracing::debug!("saved anthropic api key");
    Ok(status_of(ctx.inner()))
}

fn clipboard_text() -> Option<String> {
    let text = arboard::Clipboard::new()
        .and_then(|mut board| board.get_text())
        .ok()?;
    let text = text.trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

#[tauri::command]
pub fn assistant_remove_key(ctx: State<'_, Ctx>) -> CmdResult<AssistantStatus> {
    if let Ok(entry) = keyring_entry() {
        let _ = entry.delete_credential();
    }
    tracing::debug!("removed anthropic api key");
    Ok(status_of(ctx.inner()))
}

#[tauri::command]
pub fn assistant_set_model(ctx: State<'_, Ctx>, model: String) -> CmdResult<AssistantStatus> {
    let id =
        known_model(model.trim()).ok_or_else(|| CmdError::user("That model isn't available."))?;
    ctx.store().set_setting(MODEL_KEY, &id.to_string())?;
    Ok(status_of(ctx.inner()))
}

#[tauri::command]
pub fn assistant_load(ctx: State<'_, Ctx>) -> ChatView {
    let Ok(active) = ctx.active() else {
        return ChatView {
            transcript: Vec::new(),
            pending: false,
        };
    };
    let Ok(path) = chat_path(ctx.inner(), active.def.id.as_str()) else {
        return ChatView {
            transcript: Vec::new(),
            pending: false,
        };
    };
    chat_view(&load_chat(&path))
}

#[tauri::command]
pub async fn assistant_new_chat(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
) -> CmdResult<ChatView> {
    let _guard = try_lock(&gate)?;
    let active = ctx.active()?;
    let path = chat_path(ctx.inner(), active.def.id.as_str())?;
    if path.exists() {
        std::fs::remove_file(&path).map_err(|_| CmdError::user("Couldn't start a new chat."))?;
    }
    Ok(chat_view(&ChatFile::default()))
}

#[tauri::command]
pub async fn assistant_send(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    text: String,
) -> CmdResult<ChatView> {
    let _guard = try_lock(&gate)?;
    let ctx = ctx.inner().clone();
    let key = load_key()?;
    let client = anthropic_client(key).map_err(|error| CmdError::user(error.user_message()))?;
    let active = ctx.active()?;
    let path = chat_path(&ctx, active.def.id.as_str())?;
    let mut chat = load_chat(&path);
    if chat
        .pending
        .as_ref()
        .is_some_and(|slots| slots.iter().any(|slot| slot.result.is_none()))
    {
        return Err(CmdError::user(
            "Confirm or cancel the step in the chat first.",
        ));
    }
    let text = text.trim();
    if text.is_empty() {
        return Err(CmdError::user("Type a question first."));
    }
    let text = shorten(text, 8_000);
    let api_text = if chat.context_sent {
        text.clone()
    } else {
        chat.context_sent = true;
        format!("{}\n\n{text}", context_note(&ctx, &active))
    };
    chat.messages
        .push(json!({ "role": "user", "content": api_text }));
    chat.transcript.push(plain("user", text));
    chat.tool_rounds = 0;
    chat.pending = None;
    let model = model_id(&ctx);
    let system = system_prompt(&active.def.name);
    finish_turn(&ctx, &client, &model, &system, &mut chat, None).await;
    save_chat(&path, &chat)?;
    Ok(chat_view(&chat))
}

#[tauri::command]
pub async fn assistant_decide(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    tool_use_id: String,
    approve: bool,
) -> CmdResult<ChatView> {
    let _guard = try_lock(&gate)?;
    let ctx = ctx.inner().clone();
    let active = ctx.active()?;
    let path = chat_path(&ctx, active.def.id.as_str())?;
    let mut chat = load_chat(&path);
    let mut slots = chat
        .pending
        .take()
        .ok_or_else(|| CmdError::user("Nothing is waiting for confirmation."))?;
    let slot = slots
        .iter_mut()
        .find(|slot| slot.tool_use_id == tool_use_id && slot.result.is_none())
        .ok_or_else(|| CmdError::user("That step was already answered."))?;
    if approve {
        let name = slot.name.clone();
        let input = slot.input.clone();
        match dispatch(&ctx, &name, input).await {
            Ok(value) => {
                let content = serde_json::to_string(&value).unwrap_or_else(|_| "{}".into());
                slot.result = Some(SavedResult {
                    content: shorten(&content, 24_000),
                    is_error: false,
                });
            }
            Err(message) => {
                slot.result = Some(SavedResult {
                    content: shorten(&message, 4_000),
                    is_error: true,
                })
            }
        }
        set_decision(&mut chat.transcript, &tool_use_id, "approved");
    } else {
        let declined = declined_result(tool_use_id.clone());
        slot.result = Some(SavedResult {
            content: declined.content,
            is_error: false,
        });
        set_decision(&mut chat.transcript, &tool_use_id, "declined");
    }
    if slots.iter().any(|slot| slot.result.is_none()) {
        chat.pending = Some(slots);
        save_chat(&path, &chat)?;
        return Ok(chat_view(&chat));
    }
    let mut results = Vec::with_capacity(slots.len());
    for slot in &slots {
        let Some(result) = &slot.result else {
            return Err(CmdError::user("That step was already answered."));
        };
        results.push(ToolResult {
            tool_use_id: slot.tool_use_id.clone(),
            content: result.content.clone(),
            is_error: result.is_error,
        });
    }
    let key = match load_key() {
        Ok(key) => key,
        Err(error) => {
            chat.messages.push(tool_result_message(&results));
            chat.transcript.push(plain("notice", error.to_string()));
            save_chat(&path, &chat)?;
            return Ok(chat_view(&chat));
        }
    };
    let client = match anthropic_client(key) {
        Ok(client) => client,
        Err(error) => {
            chat.messages.push(tool_result_message(&results));
            chat.transcript.push(plain("notice", error.user_message()));
            save_chat(&path, &chat)?;
            return Ok(chat_view(&chat));
        }
    };
    let model = model_id(&ctx);
    let system = system_prompt(&active.def.name);
    finish_turn(&ctx, &client, &model, &system, &mut chat, Some(results)).await;
    save_chat(&path, &chat)?;
    Ok(chat_view(&chat))
}

async fn finish_turn(
    ctx: &Ctx,
    client: &Client,
    model: &str,
    system: &str,
    chat: &mut ChatFile,
    resume: Option<Vec<ToolResult>>,
) {
    let start = chat.messages.len();
    let emit_ctx = ctx.clone();
    let mut on_event = move |piece: StreamPiece| {
        let (kind, text) = match piece {
            StreamPiece::Text(text) => ("text", text),
            StreamPiece::Thinking(text) => ("thinking", text),
        };
        if text.is_empty() {
            return;
        }
        emit_ctx.emit(
            "assistant-delta",
            Delta {
                kind,
                text,
                name: None,
            },
        );
    };
    let host_ctx = ctx.clone();
    let host = move |name: String, input: Value| -> ToolFuture {
        let host_ctx = host_ctx.clone();
        Box::pin(async move {
            host_ctx.emit(
                "assistant-delta",
                Delta {
                    kind: "tool",
                    text: tool_label(&name).to_string(),
                    name: Some(name.clone()),
                },
            );
            dispatch(&host_ctx, &name, input).await
        })
    };
    if let Some(results) = resume {
        chat.messages.push(tool_result_message(&results));
    }
    let outcome = run_turn(
        client,
        model,
        system,
        &mut chat.messages,
        &mut chat.tool_rounds,
        &host,
        &mut on_event,
    )
    .await;
    match outcome {
        Ok(RunOutcome::Finished { notice, .. }) => {
            absorb(ctx, chat, start, &[]);
            if let Some(notice) = notice {
                chat.transcript.push(plain("notice", notice));
            }
            chat.pending = None;
        }
        Ok(RunOutcome::NeedsConfirm { slots }) => {
            let saved = slots
                .into_iter()
                .map(|slot| SavedSlot {
                    tool_use_id: slot.tool_use_id,
                    name: slot.name,
                    input: slot.input,
                    result: slot.result.map(|result| SavedResult {
                        content: result.content,
                        is_error: result.is_error,
                    }),
                })
                .collect::<Vec<_>>();
            absorb(ctx, chat, start, &saved);
            chat.pending = Some(saved);
        }
        Err(error) => {
            tracing::warn!(error = %error, "assistant request failed");
            absorb(ctx, chat, start, &[]);
            chat.transcript.push(plain("notice", error.user_message()));
            chat.pending = None;
        }
    }
}

fn absorb(ctx: &AppCtx, chat: &mut ChatFile, start: usize, pending: &[SavedSlot]) {
    let waiting: std::collections::HashSet<&str> = pending
        .iter()
        .filter(|slot| slot.result.is_none())
        .map(|slot| slot.tool_use_id.as_str())
        .collect();
    let mut extra = Vec::new();
    for message in chat.messages.iter().skip(start) {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(content) = message.get("content").and_then(Value::as_array) else {
            continue;
        };
        for block in content {
            match block.get("type").and_then(Value::as_str).unwrap_or("") {
                "text" => {
                    let text = block
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if !text.is_empty() {
                        extra.push(plain("text", text));
                    }
                }
                "thinking" => {
                    let text = block
                        .get("thinking")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if !text.is_empty() {
                        extra.push(plain("thinking", text));
                    }
                }
                "tool_use" => {
                    let id = block.get("id").and_then(Value::as_str).unwrap_or("");
                    let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                    if name.is_empty() {
                        continue;
                    }
                    if waiting.contains(id) {
                        let input = block.get("input").cloned().unwrap_or(Value::Null);
                        let (title, button) = confirm_card(ctx, name, &input);
                        extra.push(TranscriptItem {
                            kind: "confirm".into(),
                            text: title,
                            name: Some(name.to_string()),
                            tool_use_id: Some(id.to_string()),
                            button: Some(button),
                            decision: Some("pending".into()),
                        });
                    } else {
                        extra.push(TranscriptItem {
                            kind: "tool".into(),
                            text: tool_label(name).to_string(),
                            name: Some(name.to_string()),
                            tool_use_id: Some(id.to_string()),
                            button: None,
                            decision: None,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    chat.transcript.extend(extra);
}

fn set_decision(transcript: &mut [TranscriptItem], id: &str, decision: &str) {
    if let Some(item) = transcript
        .iter_mut()
        .rev()
        .find(|item| item.kind == "confirm" && item.tool_use_id.as_deref() == Some(id))
    {
        item.decision = Some(decision.to_string());
    }
}

fn confirm_card(ctx: &AppCtx, name: &str, input: &Value) -> (String, String) {
    match name {
        "install_nexus_file" => {
            let label = input
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("this mod");
            let version = input.get("version").and_then(Value::as_str).unwrap_or("");
            let title = if version.is_empty() {
                format!("Install {label} from Nexus?")
            } else {
                format!("Install {label} {version} from Nexus?")
            };
            (title, "Install".into())
        }
        "set_mod_enabled" => {
            let enabled = input
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let id = input.get("mod_id").and_then(Value::as_i64).unwrap_or(0);
            let label = mod_label(ctx, id);
            if enabled {
                (format!("Enable {label}?"), "Enable".into())
            } else {
                (format!("Disable {label}?"), "Disable".into())
            }
        }
        "move_mod_priority" => {
            let id = input.get("mod_id").and_then(Value::as_i64).unwrap_or(0);
            let priority = input.get("priority").and_then(Value::as_i64).unwrap_or(0);
            let label = mod_label(ctx, id);
            (
                format!(
                    "Move {label} to priority {priority}? 0 is the bottom. Higher positions win file conflicts."
                ),
                "Move".into(),
            )
        }
        "sort_plugins" => (
            "Sort the plugin load order with LOOT?".into(),
            "Sort".into(),
        ),
        "apply_health_fix" => {
            let id = input.get("issue_id").and_then(Value::as_str).unwrap_or("");
            let title =
                crate::health::issue_title(ctx, id).unwrap_or_else(|| "this health issue".into());
            (format!("Apply the fix for \"{title}\"?"), "Apply".into())
        }
        _ => (format!("Run {name}?"), "Run".into()),
    }
}

fn mod_label(ctx: &AppCtx, id: ModId) -> String {
    ctx.store()
        .mod_by_id(id)
        .ok()
        .flatten()
        .map(|record| record.name)
        .unwrap_or_else(|| "this mod".into())
}

fn context_note(ctx: &AppCtx, active: &crate::ctx::ActiveGame) -> String {
    let (mods, enabled, profile) = {
        let store = ctx.store();
        let mods = store
            .mods_for_game(&active.def.id)
            .map(|rows| rows.len())
            .unwrap_or(0);
        let enabled = store
            .profile_mods(active.profile)
            .map(|rows| rows.iter().filter(|row| row.enabled).count())
            .unwrap_or(0);
        let profile = store
            .profiles(&active.def.id)
            .ok()
            .and_then(|list| {
                list.into_iter()
                    .find(|profile| profile.id == active.profile)
                    .map(|profile| profile.name)
            })
            .unwrap_or_else(|| "Default".into());
        (mods, enabled, profile)
    };
    let issues = crate::health::open_issues(ctx).len();
    format!(
        "(Snapshot when this chat started, not a question. It goes stale. Use tools for anything current.)\nGame: {}\nProfile: {profile}\nMods: {mods} ({enabled} enabled)\nOpen health issues: {issues}",
        active.def.name
    )
}

fn family_note(family: GameFamily) -> &'static str {
    match family {
        GameFamily::Bethesda => "Bethesda plugins (esp, esm, esl)",
        GameFamily::OblivionRemastered => "Oblivion Remastered plugins (esp, esm) and Unreal mods",
        GameFamily::BaldursGate3 => "Baldur's Gate 3 pak load order",
        GameFamily::RedEngine => "Cyberpunk archive load order",
        GameFamily::Sims4 => "packages and scripts, no plugin list",
        GameFamily::KingdomCome => "Kingdom Come mod order (mod_order.txt, last line wins)",
        GameFamily::ReEngine => "Monster Hunter Wilds files (natives, REFramework, pak mods), no plugin list",
        GameFamily::Generic => "a mod folder, no plugin list",
    }
}

fn store_name(store: GameStore) -> &'static str {
    match store {
        GameStore::Steam => "Steam",
        GameStore::Gog => "GOG",
        GameStore::Epic => "Epic",
        GameStore::Xbox => "Xbox",
        GameStore::Manual => "a folder you picked",
    }
}

async fn dispatch(ctx: &Ctx, name: &str, input: Value) -> Result<Value, String> {
    tracing::debug!(tool = %name, "assistant tool");
    let active = ctx.active().map_err(|error| error.to_string())?;
    let value = match name {
        "get_setup" => get_setup(ctx, &active),
        "list_mods" => list_mods(ctx, &active).await,
        "mod_details" => mod_details(ctx, &active, &input).await,
        "list_plugins" => list_plugins(ctx).await,
        "list_health" => Ok(list_health(ctx)),
        "recent_logs" => recent_logs(ctx, &active).await,
        "nexus_search" => nexus_search(ctx, &active, &input).await,
        "nexus_mod" => nexus_mod(ctx, &active, &input).await,
        "install_nexus_file" => install_nexus_file(ctx, &active, &input).await,
        "set_mod_enabled" => set_mod_enabled(ctx, &active, &input).await,
        "move_mod_priority" => move_mod_priority(ctx, &active, &input).await,
        "sort_plugins" => sort_plugins(ctx).await,
        "apply_health_fix" => apply_health_fix(ctx, &input).await,
        _ => Err("That tool is not available.".into()),
    };
    match value {
        Ok(value) => Ok(redact_value(ctx, &active, value)),
        Err(message) => Err(redact_text(ctx, &active, &message)),
    }
}

fn get_setup(ctx: &AppCtx, active: &crate::ctx::ActiveGame) -> Result<Value, String> {
    let (mods, enabled, profile) = {
        let store = ctx.store();
        let mods = store
            .mods_for_game(&active.def.id)
            .map_err(|error| error.to_string())?
            .len();
        let enabled = store
            .profile_mods(active.profile)
            .map_err(|error| error.to_string())?
            .iter()
            .filter(|row| row.enabled)
            .count();
        let profile = store
            .profiles(&active.def.id)
            .map_err(|error| error.to_string())?
            .into_iter()
            .find(|profile| profile.id == active.profile)
            .map(|profile| profile.name)
            .unwrap_or_else(|| "Default".into());
        (mods, enabled, profile)
    };
    Ok(json!({
        "game": active.def.name,
        "game_id": active.def.id.as_str(),
        "profile": profile,
        "store": store_name(active.install.store),
        "family": family_note(active.def.family),
        "script_extender": active.def.script_extender,
        "mod_count": mods,
        "enabled_count": enabled,
        "health_issues": crate::health::open_issues(ctx).len(),
    }))
}

async fn conflict_list(ctx: &Ctx) -> Vec<ConflictWinner> {
    let ctx = ctx.clone();
    blocking(move || {
        let active = ctx.active()?;
        crate::deploy::planned_conflicts(&ctx, &active)
    })
    .await
    .unwrap_or_default()
}

fn conflict_names(
    id: ModId,
    winners: &[ConflictWinner],
    names: &HashMap<ModId, String>,
) -> Vec<String> {
    let mut out = Vec::new();
    for conflict in winners {
        if conflict.winner != id && !conflict.losers.contains(&id) {
            continue;
        }
        let mut ids = vec![conflict.winner];
        ids.extend(conflict.losers.iter().copied());
        for other in ids {
            if other == id {
                continue;
            }
            let Some(name) = names.get(&other) else {
                continue;
            };
            if out.iter().any(|existing: &String| existing == name) {
                continue;
            }
            out.push(name.clone());
            if out.len() == NAME_CAP {
                return out;
            }
        }
    }
    out
}

async fn list_mods(ctx: &Ctx, active: &crate::ctx::ActiveGame) -> Result<Value, String> {
    let mods = ctx
        .store()
        .mods_for_game(&active.def.id)
        .map_err(|error| error.to_string())?;
    let mut rows = ctx
        .store()
        .profile_mods(active.profile)
        .map_err(|error| error.to_string())?;
    rows.sort_by_key(|row| row.priority);
    let names: HashMap<ModId, String> = mods
        .iter()
        .map(|record| (record.id, record.name.clone()))
        .collect();
    let by_id: HashMap<ModId, _> = mods.iter().map(|record| (record.id, record)).collect();
    let winners = conflict_list(ctx).await;
    let counts = lock(&ctx.conflicts);
    let total = rows.len();
    let items: Vec<Value> = rows
        .iter()
        .take(MOD_CAP)
        .enumerate()
        .filter_map(|(index, row)| {
            let record = by_id.get(&row.mod_id)?;
            let count = counts.get(&record.id).copied().unwrap_or_default();
            Some(json!({
                "id": record.id,
                "name": record.name,
                "version": record.version,
                "enabled": row.enabled,
                "priority": index,
                "overwrites": count.overwrites,
                "overwritten_by": count.overwritten_by,
                "conflicts_with": conflict_names(record.id, &winners, &names),
            }))
        })
        .collect();
    Ok(json!({ "mods": items, "count": total, "truncated": total > MOD_CAP }))
}

async fn mod_details(
    ctx: &Ctx,
    active: &crate::ctx::ActiveGame,
    input: &Value,
) -> Result<Value, String> {
    let id = input
        .get("mod_id")
        .and_then(Value::as_i64)
        .ok_or_else(|| "That tool input didn't match what Hearth expected.".to_string())?;
    let record = ctx
        .store()
        .mod_by_id(id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Mod not found.".to_string())?;
    if record.game != active.def.id {
        return Err("That mod belongs to another game.".into());
    }
    let mut rows = ctx
        .store()
        .profile_mods(active.profile)
        .map_err(|error| error.to_string())?;
    rows.sort_by_key(|row| row.priority);
    let priority = rows
        .iter()
        .position(|row| row.mod_id == id)
        .ok_or_else(|| "That mod isn't in this profile.".to_string())?;
    let row = &rows[priority];
    let dir = record.staging_dir.clone();
    let (files, files_truncated) = blocking(move || Ok(capped_files(&dir)))
        .await
        .map_err(|error| error.to_string())?;
    let mods = ctx
        .store()
        .mods_for_game(&active.def.id)
        .map_err(|error| error.to_string())?;
    let names: HashMap<ModId, String> = mods
        .iter()
        .map(|record| (record.id, record.name.clone()))
        .collect();
    let winners = conflict_list(ctx).await;
    let mut conflict_paths = Vec::new();
    for conflict in &winners {
        if conflict.winner != id && !conflict.losers.contains(&id) {
            continue;
        }
        conflict_paths.push(json!({
            "path": conflict.path,
            "winner": names.get(&conflict.winner).cloned().unwrap_or_else(|| "another mod".into()),
            "losers": conflict.losers.iter().filter_map(|loser| names.get(loser).cloned()).take(4).collect::<Vec<_>>(),
        }));
        if conflict_paths.len() == PATH_CAP {
            break;
        }
    }
    let count = lock(&ctx.conflicts).get(&id).copied().unwrap_or_default();
    Ok(json!({
        "id": record.id,
        "name": record.name,
        "version": record.version,
        "author": record.author,
        "enabled": row.enabled,
        "priority": priority,
        "overwrites": count.overwrites,
        "overwritten_by": count.overwritten_by,
        "conflicts_with": conflict_names(id, &winners, &names),
        "conflict_files": conflict_paths,
        "files": files,
        "files_truncated": files_truncated,
    }))
}

fn capped_files(dir: &Path) -> (Vec<String>, bool) {
    let mut files = Vec::new();
    let mut walked = 0usize;
    let mut truncated = false;
    for entry in walkdir::WalkDir::new(dir)
        .follow_links(false)
        .max_depth(12)
        .into_iter()
        .flatten()
    {
        walked += 1;
        if walked > WALK_CAP {
            truncated = true;
            break;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(dir) {
            files.push(rel.to_string_lossy().replace('\\', "/"));
        }
        if files.len() >= FILE_CAP {
            truncated = true;
            break;
        }
    }
    (files, truncated)
}

async fn list_plugins(ctx: &Ctx) -> Result<Value, String> {
    match crate::plugins::load(ctx.clone()).await {
        Ok(list) => {
            let total = list.len();
            let plugins: Vec<Value> = list
                .into_iter()
                .take(PLUGIN_CAP)
                .map(|plugin| {
                    json!({
                        "name": plugin.name,
                        "active": plugin.active,
                        "load_index": plugin.load_index,
                        "masters": plugin.masters.into_iter().take(12).collect::<Vec<_>>(),
                        "missing_masters": plugin.missing_masters,
                        "locked": plugin.locked,
                    })
                })
                .collect();
            Ok(json!({ "plugins": plugins, "count": total, "truncated": total > PLUGIN_CAP }))
        }
        Err(error) => {
            let message = error.to_string();
            if message.contains("doesn't use a plugin") {
                Ok(json!({ "plugins": [], "note": message }))
            } else {
                Err(message)
            }
        }
    }
}

fn list_health(ctx: &AppCtx) -> Value {
    let issues: Vec<Value> = crate::health::open_issues(ctx)
        .into_iter()
        .take(80)
        .map(|issue| {
            json!({
                "id": issue.id,
                "severity": issue.severity,
                "title": shorten(&issue.title, 200),
                "detail": shorten(&issue.detail, 500),
                "mod_id": issue.mod_id,
                "plugin": issue.plugin,
                "fix_label": issue.fix_label,
            })
        })
        .collect();
    json!({ "issues": issues })
}

async fn recent_logs(ctx: &Ctx, active: &crate::ctx::ActiveGame) -> Result<Value, String> {
    let dir = ctx.paths.logs();
    let prefixes = prefixes(ctx, active);
    let lines = blocking(move || Ok(read_log_lines(&dir)))
        .await
        .map_err(|error| error.to_string())?;
    let lines: Vec<String> = lines
        .into_iter()
        .map(|line| redact_paths(&line, &prefixes))
        .map(|line| shorten(&line, 500))
        .collect();
    Ok(json!({ "lines": lines }))
}

fn read_log_lines(dir: &Path) -> Vec<String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("hearth.log")
        })
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, entry.path()))
        })
        .collect();
    files.sort_by_key(|(modified, _)| *modified);
    let Some((_, path)) = files.last() else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let start = bytes.len().saturating_sub(LOG_TAIL);
    let slice = &bytes[start..];
    let slice = if start > 0 {
        slice
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|index| &slice[index + 1..])
            .unwrap_or(slice)
    } else {
        slice
    };
    let text = String::from_utf8_lossy(slice);
    let mut lines: Vec<String> = text
        .lines()
        .filter(|line| is_warning_or_error(line))
        .map(ToString::to_string)
        .collect();
    if lines.len() > LOG_CAP {
        lines = lines.split_off(lines.len() - LOG_CAP);
    }
    lines
}

fn is_warning_or_error(line: &str) -> bool {
    let head: String = line.chars().take(80).collect();
    head.contains(" WARN ") || head.contains(" ERROR ")
}

async fn nexus_search(
    ctx: &Ctx,
    active: &crate::ctx::ActiveGame,
    input: &Value,
) -> Result<Value, String> {
    let query = input
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let limit = input
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(8)
        .clamp(1, 15) as usize;
    let client = ctx
        .app
        .state::<crate::nexus::NexusState>()
        .client()
        .map_err(|error| error.to_string())?;
    let hits = client
        .search_mods(&active.def.nexus_domain, &query)
        .await
        .map_err(|error| crate::nexus::friendly(error).to_string())?;
    let mods: Vec<Value> = hits
        .into_iter()
        .take(limit)
        .map(|hit| {
            json!({
                "mod_id": hit.mod_id,
                "name": hit.name,
                "author": hit.author,
                "version": hit.version,
                "summary": clip_text(hit.summary, 400),
            })
        })
        .collect();
    Ok(json!({ "mods": mods }))
}

async fn nexus_mod(
    ctx: &Ctx,
    active: &crate::ctx::ActiveGame,
    input: &Value,
) -> Result<Value, String> {
    let mod_id = input
        .get("mod_id")
        .and_then(Value::as_i64)
        .ok_or_else(|| "That tool input didn't match what Hearth expected.".to_string())?;
    if mod_id < 1 {
        return Err("That tool input didn't match what Hearth expected.".into());
    }
    let client = ctx
        .app
        .state::<crate::nexus::NexusState>()
        .client()
        .map_err(|error| error.to_string())?;
    let info = client
        .mod_info(&active.def.nexus_domain, mod_id as u64)
        .await
        .map_err(|error| crate::nexus::friendly(error).to_string())?;
    let files = client
        .mod_files(&active.def.nexus_domain, mod_id as u64)
        .await
        .map_err(|error| crate::nexus::friendly(error).to_string())?;
    let total = files.len();
    let files: Vec<Value> = files
        .into_iter()
        .take(NEXUS_FILE_CAP)
        .map(|file| {
            json!({
                "file_id": file.file_id,
                "name": file.name,
                "version": file.version,
                "category": file.category_name,
                "is_primary": file.is_primary,
            })
        })
        .collect();
    Ok(json!({
        "mod_id": info.mod_id,
        "name": info.name,
        "author": info.author,
        "version": info.version,
        "summary": clip_text(info.summary, 600),
        "files": files,
        "files_truncated": total > NEXUS_FILE_CAP,
    }))
}

async fn install_nexus_file(
    ctx: &Ctx,
    active: &crate::ctx::ActiveGame,
    input: &Value,
) -> Result<Value, String> {
    let mod_id = input.get("mod_id").and_then(Value::as_i64).unwrap_or(0);
    let file_id = input.get("file_id").and_then(Value::as_i64).unwrap_or(0);
    if mod_id < 1 || file_id < 1 {
        return Err("That tool input didn't match what Hearth expected.".into());
    }
    let id = crate::downloads::start_nexus_file(
        ctx,
        &active.def.nexus_domain,
        mod_id as u64,
        file_id as u64,
        None,
        crate::downloads::DownloadPurpose::Install,
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok(json!({
        "started": true,
        "download_id": id,
        "note": "Download started. If the mod has an installer, Hearth shows it when the file arrives.",
    }))
}

async fn set_mod_enabled(
    ctx: &Ctx,
    active: &crate::ctx::ActiveGame,
    input: &Value,
) -> Result<Value, String> {
    let mod_id = input.get("mod_id").and_then(Value::as_i64).unwrap_or(0);
    let enabled = input
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| "That tool input didn't match what Hearth expected.".to_string())?;
    let record = ctx
        .store()
        .mod_by_id(mod_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Mod not found.".to_string())?;
    if record.game != active.def.id {
        return Err("That mod belongs to another game.".into());
    }
    let name = record.name.clone();
    {
        let store = ctx.store();
        let mut row = store
            .profile_mods(active.profile)
            .map_err(|error| error.to_string())?
            .into_iter()
            .find(|row| row.mod_id == mod_id)
            .ok_or_else(|| "That mod isn't in this profile.".to_string())?;
        row.enabled = enabled;
        store
            .set_profile_mod(&row)
            .map_err(|error| error.to_string())?;
    }
    ctx.emit("mods-changed", ());
    crate::deploy::run(ctx.clone())
        .await
        .map_err(|error| error.to_string())?;
    Ok(json!({ "name": name, "enabled": enabled, "deployed": true }))
}

async fn move_mod_priority(
    ctx: &Ctx,
    active: &crate::ctx::ActiveGame,
    input: &Value,
) -> Result<Value, String> {
    let mod_id = input.get("mod_id").and_then(Value::as_i64).unwrap_or(0);
    let priority = input.get("priority").and_then(Value::as_i64).unwrap_or(0);
    if priority < 0 {
        return Err("That tool input didn't match what Hearth expected.".into());
    }
    let record = ctx
        .store()
        .mod_by_id(mod_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Mod not found.".to_string())?;
    if record.game != active.def.id {
        return Err("That mod belongs to another game.".into());
    }
    let name = record.name.clone();
    {
        let mut store = ctx.store();
        let mut rows = store
            .profile_mods(active.profile)
            .map_err(|error| error.to_string())?;
        rows.sort_by_key(|row| row.priority);
        let mut order: Vec<ModId> = rows.iter().map(|row| row.mod_id).collect();
        let Some(from) = order.iter().position(|id| *id == mod_id) else {
            return Err("That mod isn't in this profile.".into());
        };
        order.remove(from);
        let dest = (priority as usize).min(order.len());
        order.insert(dest, mod_id);
        store
            .reorder_profile(active.profile, &order)
            .map_err(|error| error.to_string())?;
    }
    ctx.emit("mods-changed", ());
    crate::deploy::run(ctx.clone())
        .await
        .map_err(|error| error.to_string())?;
    Ok(json!({ "name": name, "priority": priority, "deployed": true }))
}

async fn sort_plugins(ctx: &Ctx) -> Result<Value, String> {
    let sorted = crate::plugins::sort(ctx.clone())
        .await
        .map_err(|error| error.to_string())?;
    ctx.emit("plugins-changed", ());
    Ok(json!({ "sorted": true, "plugins": sorted.len() }))
}

async fn apply_health_fix(ctx: &Ctx, input: &Value) -> Result<Value, String> {
    let id = input
        .get("issue_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if id.is_empty() {
        return Err("That tool input didn't match what Hearth expected.".into());
    }
    crate::health::apply_fix(ctx, &id)
        .await
        .map_err(|error| error.to_string())?;
    Ok(json!({ "applied": true, "issue_id": id }))
}
