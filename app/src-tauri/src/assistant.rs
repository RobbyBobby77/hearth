//! Ask Hearth: key storage, the tool host, and saved chats.
//!
//! The HTTP loop lives in `hearth-assistant`. This module runs tools against
//! the open game and never writes the API key to the database, logs, or UI.

use crate::ctx::{AppCtx, Ctx, blocking, lock};
use crate::error::{CmdError, CmdResult};
use hearth_assistant::{
    AssistantError, Block, ChatClient, Client, Content, DEFAULT_MODEL, MODELS, Message, Preset, Provider, Role,
    RunOutcome, StreamPiece, ToolFuture, ToolResult,
    compatible_base, declined_result, plausible_api_key, redact_paths, run_turn, system_prompt,
    tool_label, tool_result_message,
};
use hearth_core::{ConflictWinner, GameFamily, GameStore, ModId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::future::Future;
use std::path::{Path, PathBuf};
use tauri::{Manager, State};

const PROVIDER_KEY: &str = "assistant.provider";
const SCOPE_KEY: &str = "assistant.scope";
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
    stop: tokio::sync::Notify,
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
    provider: Preset,
    custom_base: String,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<Preset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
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
    #[serde(default)]
    decision_id: Option<String>,
    #[serde(default)]
    card: Option<ConfirmCard>,
    tool_use_id: String,
    name: String,
    input: Value,
    #[serde(default)]
    result: Option<SavedResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ConfirmCard {
    title: String,
    button: String,
    health_fix: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Scope {
    profile: hearth_core::ProfileId,
    root: PathBuf,
    #[serde(default)]
    revision: Option<uuid::Uuid>,
}

impl Scope {
    fn capture(ctx: &AppCtx, active: &crate::ctx::ActiveGame) -> CmdResult<Self> {
        let store = ctx.store();
        let selected = store.get_setting::<hearth_core::GameId>("active_game")?;
        let install = store.install(&active.def.id)?;
        if selected.as_ref() != Some(&active.def.id) || !install.is_some_and(|install|
            install.active_profile == Some(active.profile) && install.path == active.install.path)
        {
            return Err(CmdError::user("The active game or profile changed."));
        }
        Ok(Self {
            profile: active.profile,
            root: active.install.path.clone(),
            revision: store.get_setting(SCOPE_KEY)?,
        })
    }
}

pub(crate) fn expire_approvals(store: &hearth_core::store::Store) -> CmdResult<()> {
    store.set_setting(SCOPE_KEY, &uuid::Uuid::new_v4())?;
    Ok(())
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Selection {
    provider: Preset,
    revision: Option<uuid::Uuid>,
    custom_base: String,
}

fn selection(ctx: &AppCtx) -> Selection {
    ctx.store().get_setting(PROVIDER_KEY).ok().flatten().unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ChatFile {
    #[serde(default)]
    revision: Option<uuid::Uuid>,
    #[serde(default)]
    pending_model: Option<String>,
    #[serde(default)]
    messages: Vec<Message>,
    #[serde(default)]
    transcript: Vec<TranscriptItem>,
    #[serde(default)]
    tool_rounds: u32,
    #[serde(default)]
    context_sent: bool,
    #[serde(default)]
    pending: Option<Vec<SavedSlot>>,
    #[serde(default)]
    pending_scope: Option<Scope>,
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
    let selected = selection(ctx);
    AssistantStatus {
        provider: selected.provider,
        custom_base: selected.custom_base,
        has_key: saved_key(selected.provider).is_some(),
        model: model_id(ctx, selected.provider),
        models: if selected.provider == Preset::Anthropic {
            MODELS.iter().map(|model| ModelOption {
                id: model.id.into(), blurb: model.blurb.into(),
            }).collect()
        } else {
            Vec::new()
        },
    }
}

pub(crate) fn saved_keys() -> impl Iterator<Item = String> {
    Preset::ALL.into_iter().filter_map(saved_key)
}

fn saved_key(provider: Preset) -> Option<String> {
    if provider.local() {
        return None;
    }
    keyring_entry(provider).and_then(|entry| entry.get_password()).ok()
        .filter(|key| !key.trim().is_empty())
}

fn keyring_entry(provider: Preset) -> Result<keyring::Entry, keyring::Error> {
    keyring::Entry::new(&crate::nexus::credential_service(), &format!("{}-api-key", provider.id()))
}

fn model_setting(provider: Preset) -> String {
    if provider == Preset::Anthropic {
        "assistant.model".into()
    } else {
        format!("assistant.model.{}", provider.id())
    }
}

fn model_id(ctx: &AppCtx, provider: Preset) -> String {
    ctx.store().get_setting::<String>(&model_setting(provider)).ok().flatten().unwrap_or_else(|| {
        if provider == Preset::Anthropic { DEFAULT_MODEL.into() } else { String::new() }
    })
}

fn anthropic_client(key: &str) -> Result<Client, AssistantError> {
    #[cfg(debug_assertions)]
    if let Some(base) = mock_base("HEARTH_ANTHROPIC_API_BASE") {
        return Client::with_base(key, &base);
    }
    Client::new(key)
}

#[cfg(debug_assertions)]
fn mock_base(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|base| compatible_base(base).is_ok_and(|url|
        matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))))
}

fn compatible_client(selected: &Selection, key: Option<&str>) -> Result<ChatClient, AssistantError> {
    #[cfg(debug_assertions)]
    if let Some(base) = mock_base("HEARTH_CHAT_COMPLETIONS_API_BASE") {
        return ChatClient::new(selected.provider, &base, key);
    }
    let base = selected.provider.base().unwrap_or(&selected.custom_base);
    ChatClient::new(selected.provider, base, key)
}

fn credential(provider: Preset) -> CmdResult<Option<String>> {
    let key = saved_key(provider);
    if key.is_none() && provider.requires_key() {
        return Err(CmdError::user(format!("Add your {} API key in Settings to use Ask Hearth.",
            if provider == Preset::Anthropic { "Anthropic" } else { provider.label() })));
    }
    Ok(key)
}

fn turn_client(selected: &Selection) -> CmdResult<Box<dyn Provider>> {
    let key = credential(selected.provider)?;
    let result: Result<Box<dyn Provider>, _> = if selected.provider == Preset::Anthropic {
        anthropic_client(key.as_deref().unwrap_or_default()).map(|client| Box::new(client) as _)
    } else {
        compatible_client(selected, key.as_deref()).map(|client| Box::new(client) as _)
    };
    result.map_err(|error| CmdError::user(selected.provider.message(&error)))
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

fn load_chat(path: &Path, selected: &Selection) -> ChatFile {
    const MAX_CHAT_FILE: u64 = 32 * 1024 * 1024;
    let Ok(file) = std::fs::File::open(path) else { return ChatFile::default() };
    let mut bytes = Vec::new();
    if file.take(MAX_CHAT_FILE + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 > MAX_CHAT_FILE {
        return ChatFile::default();
    }
    let mut chat = serde_json::from_slice::<ChatFile>(&bytes).unwrap_or_default();
    if chat.revision != selected.revision {
        return ChatFile::default();
    }
    if chat.pending_scope.is_none() {
        expire_pending(&mut chat);
    } else if chat.pending.as_ref().is_some_and(|slots| slots.iter().all(|slot| slot.result.is_some()))
        && let Some(slots) = chat.pending.take()
    {
        chat.messages.push(tool_result_message(&saved_results(&slots)));
    }
    chat
}

fn save_chat(path: &Path, chat: &ChatFile) -> CmdResult<()> {
    let dir = path.parent().ok_or_else(|| CmdError::user("Couldn't save the chat."))?;
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(tmp.as_file_mut(), chat)
        .map_err(|_| CmdError::user("Couldn't save the chat."))?;
    tmp.as_file_mut().flush()?;
    tmp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn saved_results(slots: &[SavedSlot]) -> Vec<ToolResult> {
    slots.iter().map(|slot| match &slot.result {
        Some(result) => ToolResult {
            tool_use_id: slot.tool_use_id.clone(),
            content: result.content.clone(),
            is_error: result.is_error,
        },
        None => declined_result(slot.tool_use_id.clone()),
    }).collect()
}

fn expire_pending(chat: &mut ChatFile) {
    if let Some(slots) = chat.pending.take() {
        for slot in &slots {
            if slot.result.is_none() {
                let id = slot.decision_id.as_deref().unwrap_or(&slot.tool_use_id);
                set_decision(&mut chat.transcript, id, "declined");
            }
        }
        chat.messages.push(tool_result_message(&saved_results(&slots)));
        chat.transcript.push(plain("notice", "The earlier confirmation expired. Ask again to review the action."));
    }
    chat.pending_scope = None;
    chat.pending_model = None;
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
        provider: None,
        model: None,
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

fn redact_with(prefixes: &[String], identity: &crate::redact::Identity, value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(crate::redact::redact(&redact_paths(&text, prefixes), identity)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| redact_with(prefixes, identity, item))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, item)| (key, redact_with(prefixes, identity, item)))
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

#[tauri::command]
pub fn assistant_set_provider(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    provider: Preset,
    custom_base: Option<String>,
) -> CmdResult<AssistantStatus> {
    let _guard = try_lock(&gate)?;
    let mut selected = selection(&ctx);
    let mut changed = provider != selected.provider;
    if provider == Preset::Custom && let Some(base) = custom_base {
        let base = compatible_base(&base)
            .map_err(|error| CmdError::user(provider.message(&error)))?;
        let base = base.as_str().trim_end_matches('/');
        if base != selected.custom_base {
            // A credential given to one server must never be forwarded to another.
            remove_key(provider)?;
            selected.custom_base = base.to_owned();
            changed = true;
        }
    }
    if changed {
        selected.provider = provider;
        selected.revision = Some(uuid::Uuid::new_v4());
        ctx.store().set_setting(PROVIDER_KEY, &selected)?;
    }
    Ok(status_of(&ctx))
}

/// The clipboard is read only when the user clicks Paste & save.
#[tauri::command]
pub fn assistant_save_key(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    typed: Option<String>,
    provider: Option<Preset>,
) -> CmdResult<AssistantStatus> {
    let _guard = try_lock(&gate)?;
    let selected = selection(&ctx);
    let provider = checked_provider(&selected, provider)?;
    if provider.local() || (provider == Preset::Custom && selected.custom_base.is_empty()) {
        return Err(CmdError::user("Choose a provider that accepts an API key and save its endpoint first."));
    }
    let typed = typed.unwrap_or_default();
    let typed = typed.trim();
    let plausible = |key: &str| {
        if provider == Preset::Anthropic {
            plausible_api_key(key)
        } else {
            let prefix = match provider {
                Preset::OpenAi => "sk-",
                Preset::OpenRouter => "sk-or-",
                Preset::Gemini => "AIza",
                _ => "",
            };
            key.starts_with(prefix)
                && !(provider == Preset::OpenAi && (key.starts_with("sk-ant-") || key.starts_with("sk-or-")))
                && key.len() >= if prefix.is_empty() { 8 } else { 20 }
                && key.len() <= 1024 && key.bytes().all(|byte| byte.is_ascii_graphic())
                && !key.contains("://")
        }
    };
    let key = if !typed.is_empty() {
        typed.to_owned()
    } else {
        clipboard_text().ok_or_else(|| CmdError::user("The clipboard is empty."))?
    };
    if !plausible(&key) {
        let label = if provider == Preset::Anthropic { "Anthropic" } else { provider.label() };
        let message = if provider == Preset::Anthropic {
            "That doesn't look like an Anthropic API key.".into()
        } else {
            format!("That doesn't look like an API key for {label}.")
        };
        return Err(CmdError::user(message));
    }
    keyring_entry(provider)
        .and_then(|entry| entry.set_password(&key))
        .map_err(|_| CmdError::user("Couldn't save the key securely."))?;
    Ok(status_of(&ctx))
}

fn checked_provider(selected: &Selection, provider: Option<Preset>) -> CmdResult<Preset> {
    if provider.is_some_and(|provider| provider != selected.provider) {
        return Err(CmdError::user("The Ask Hearth provider changed."));
    }
    Ok(selected.provider)
}

fn clipboard_text() -> Option<String> {
    let text = arboard::Clipboard::new()
        .and_then(|mut board| board.get_text())
        .ok()?;
    let text = text.trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn remove_key(provider: Preset) -> CmdResult<()> {
    if provider.local() {
        return Ok(());
    }
    match keyring_entry(provider).and_then(|entry| entry.delete_credential()) {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(CmdError::user("Couldn't remove the key from Windows Credential Manager.")),
    }
}

#[tauri::command]
pub fn assistant_remove_key(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    provider: Option<Preset>,
) -> CmdResult<AssistantStatus> {
    let _guard = try_lock(&gate)?;
    remove_key(checked_provider(&selection(&ctx), provider)?)?;
    Ok(status_of(&ctx))
}

#[tauri::command]
pub fn assistant_set_model(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    model: String,
    provider: Option<Preset>,
) -> CmdResult<AssistantStatus> {
    let _guard = try_lock(&gate)?;
    let provider = checked_provider(&selection(&ctx), provider)?;
    let id = model.trim();
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return Err(CmdError::user("Enter a valid model ID."));
    }
    ctx.store().set_setting(&model_setting(provider), &id.to_owned())?;
    Ok(status_of(&ctx))
}

#[tauri::command]
pub async fn assistant_models(
    ctx: State<'_, Ctx>, gate: State<'_, AssistantGate>, provider: Preset,
) -> CmdResult<Vec<ModelOption>> {
    let _guard = try_lock(&gate)?;
    let selected = selection(&ctx);
    checked_provider(&selected, Some(provider))?;
    let key = credential(provider)?;
    let result = if provider == Preset::Anthropic {
        match anthropic_client(key.as_deref().unwrap_or_default()) {
            Ok(client) => client.models().await,
            Err(error) => Err(error),
        }
    } else {
        match compatible_client(&selected, key.as_deref()) {
            Ok(client) => client.models().await,
            Err(error) => Err(error),
        }
    };
    let ids = result.map_err(|error| CmdError::user(provider.message(&error)))?;
    Ok(ids.into_iter().map(|id| {
        let blurb = MODELS.iter().find(|model| model.id == id).map_or("", |model| model.blurb);
        ModelOption { id, blurb: blurb.into() }
    }).collect())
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
    chat_view(&load_chat(&path, &selection(&ctx)))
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
pub fn assistant_stop(gate: State<'_, AssistantGate>) {
    gate.stop.notify_waiters();
}

#[tauri::command]
pub async fn assistant_send(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    text: String,
) -> CmdResult<ChatView> {
    let _guard = try_lock(&gate)?;
    let stop = gate.stop.notified();
    tokio::pin!(stop);
    stop.as_mut().enable();
    let ctx = ctx.inner().clone();
    let selected = selection(&ctx);
    let model = model_id(&ctx, selected.provider);
    if model.is_empty() {
        return Err(CmdError::user("Choose an Ask Hearth model first."));
    }
    let client = turn_client(&selected)?;
    let active = ctx.active()?;
    let path = chat_path(&ctx, active.def.id.as_str())?;
    let mut chat = load_chat(&path, &selected);
    chat.revision = selected.revision;
    let scope = Scope::capture(&ctx, &active)?;
    if chat.pending_scope.as_ref().is_some_and(|pending| pending != &scope) {
        expire_pending(&mut chat);
    }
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
    let identity = crate::redact::Identity::with_credentials();
    let text = shorten(&crate::redact::redact(text, &identity), 8_000);
    let api_text = if chat.context_sent {
        text.clone()
    } else {
        chat.context_sent = true;
        format!("{}\n\n{text}", crate::redact::redact(&context_note(&ctx, &active), &identity))
    };
    chat.messages
        .push(Message::user(api_text));
    chat.transcript.push(plain("user", text));
    chat.tool_rounds = 0;
    chat.pending = None;
    let start = chat.messages.len();
    let completed = finish_turn(&ctx, &active, client.as_ref(), (selected.provider, &model), &mut chat, scope, stop).await;
    if !completed && chat.messages.len() == start {
        chat.messages.pop();
        chat.context_sent = !chat.messages.is_empty();
    }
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
    let stop = gate.stop.notified();
    tokio::pin!(stop);
    stop.as_mut().enable();
    let ctx = ctx.inner().clone();
    let active = ctx.active()?;
    let path = chat_path(&ctx, active.def.id.as_str())?;
    let selected = selection(&ctx);
    let mut chat = load_chat(&path, &selected);
    let scope = Scope::capture(&ctx, &active)?;
    if chat.pending_scope.as_ref() != Some(&scope) {
        expire_pending(&mut chat);
        save_chat(&path, &chat)?;
        return Ok(chat_view(&chat));
    }
    let mut slots = chat.pending.take()
        .ok_or_else(|| CmdError::user("Nothing is waiting for confirmation."))?;
    let index = slots.iter()
        .position(|slot| slot.decision_id.as_deref() == Some(&tool_use_id) && slot.result.is_none())
        .ok_or_else(|| CmdError::user("That step was already answered."))?;
    let slot = &mut slots[index];
    if approve {
        let name = slot.name.clone();
        let input = slot.input.clone();
        let card = slot.card.clone().filter(|_| hearth_assistant::valid_confirmation(&name, &input))
            .ok_or_else(|| CmdError::user("That confirmation expired. Ask again to review the action."))?;
        // Consume the approval on disk before running it. A crash during
        // execution leaves an uncertain result instead of a second approval.
        slot.result = Some(SavedResult {
            content: "Hearth was interrupted and could not verify whether the action completed.".into(),
            is_error: true,
        });
        set_decision(&mut chat.transcript, &tool_use_id, "approved");
        chat.pending = Some(slots.clone());
        save_chat(&path, &chat)?;
        chat.pending = None;
        let outcome = if Scope::capture(&ctx, &active).is_ok_and(|current| current == scope) {
            dispatch(&ctx, &active, &name, input, Some(&card)).await
        } else {
            set_decision(&mut chat.transcript, &tool_use_id, "declined");
            Err("The earlier confirmation expired. Ask again to review the action.".into())
        };
        slots[index].result = Some(match outcome {
            Ok(value) => SavedResult {
                content: shorten(&value.to_string(), 24_000),
                is_error: false,
            },
            Err(message) => SavedResult {
                content: shorten(&message, 4_000),
                is_error: true,
            },
        });
    } else {
        slot.result = Some(SavedResult {
            content: declined_result(slot.tool_use_id.clone()).content,
            is_error: false,
        });
        set_decision(&mut chat.transcript, &tool_use_id, "declined");
    }
    if slots.iter().any(|slot| slot.result.is_none()) {
        chat.pending = Some(slots);
        save_chat(&path, &chat)?;
        return Ok(chat_view(&chat));
    }
    chat.pending_scope = None;
    chat.messages.push(tool_result_message(&saved_results(&slots)));
    save_chat(&path, &chat)?;
    let client = match turn_client(&selected) {
        Ok(client) => client,
        Err(error) => {
            chat.transcript.push(plain("notice", error.to_string()));
            save_chat(&path, &chat)?;
            return Ok(chat_view(&chat));
        }
    };
    let model = chat.pending_model.take().unwrap_or_else(|| model_id(&ctx, selected.provider));
    finish_turn(&ctx, &active, client.as_ref(), (selected.provider, &model), &mut chat, scope, stop).await;
    save_chat(&path, &chat)?;
    Ok(chat_view(&chat))
}

async fn finish_turn(
    ctx: &Ctx,
    active: &crate::ctx::ActiveGame,
    client: &dyn Provider,
    source: (Preset, &str),
    chat: &mut ChatFile,
    scope: Scope,
    stop: impl Future<Output = ()>,
) -> bool {
    let (provider, model) = source;
    let system = system_prompt(&active.def.name);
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
    let active_game = active.clone();
    let host = move |name: String, input: Value| -> ToolFuture {
        let host_ctx = host_ctx.clone();
        let active = active_game.clone();
        Box::pin(async move {
            host_ctx.emit(
                "assistant-delta",
                Delta {
                    kind: "tool",
                    text: tool_label(&name).to_string(),
                    name: Some(name.clone()),
                },
            );
            dispatch(&host_ctx, &active, &name, input, None).await
        })
    };
    let outcome = tokio::select! {
        biased;
        () = stop => {
            absorb(chat, start, &[], source);
            chat.transcript.push(plain("notice", "Stopped the response."));
            return false;
        }
        result = run_turn(client, model, &system, &mut chat.messages, &mut chat.tool_rounds, &host, &mut on_event) => result,
    };
    match outcome {
        Ok(RunOutcome::Finished { notice, .. }) => {
            absorb(chat, start, &[], source);
            if let Some(notice) = notice {
                chat.transcript.push(plain("notice", notice));
            }
            chat.pending = None;
        }
        Ok(RunOutcome::NeedsConfirm { slots }) => {
            let mut saved = Vec::with_capacity(slots.len());
            for slot in slots {
                let mut result = slot.result.map(|result| SavedResult {
                    content: result.content,
                    is_error: result.is_error,
                });
                let mut card = None;
                if result.is_none() {
                    match confirm_card(ctx, active, &slot.name, &slot.input).await {
                        Ok(confirmed) => card = Some(confirmed),
                        Err(content) => result = Some(SavedResult { content, is_error: true }),
                    }
                }
                saved.push(SavedSlot {
                    decision_id: card.as_ref().map(|_| uuid::Uuid::new_v4().to_string()),
                    card,
                    tool_use_id: slot.tool_use_id,
                    name: slot.name,
                    input: slot.input,
                    result,
                });
            }
            absorb(chat, start, &saved, source);
            if saved.iter().any(|slot| slot.result.is_none()) {
                chat.pending_scope = Some(scope);
                chat.pending_model = Some(model.to_owned());
                chat.pending = Some(saved);
            } else {
                chat.messages.push(tool_result_message(&saved_results(&saved)));
                chat.transcript.push(plain("notice", "The proposed action could not be verified. Ask again for a revised suggestion."));
            }
        }
        Err(error) => {
            tracing::warn!(provider = provider.id(), "assistant request failed");
            absorb(chat, start, &[], source);
            chat.transcript.push(plain("notice", provider.message(&error)));
            chat.pending = None;
            return false;
        }
    }
    true
}

fn absorb(chat: &mut ChatFile, start: usize, pending: &[SavedSlot], (provider, model): (Preset, &str)) {
    let waiting: HashMap<_, _> = pending.iter()
        .filter(|slot| slot.result.is_none()).filter_map(|slot| {
            Some((slot.tool_use_id.as_str(), (slot.decision_id.as_ref()?, slot.card.as_ref()?)))
        }).collect();
    let mut extra = Vec::new();
    for message in chat.messages.iter().skip(start) {
        if message.role != Role::Assistant {
            continue;
        }
        let Content::Blocks(content) = &message.content else {
            continue;
        };
        for block in content {
            match block {
                Block::Text { text, .. } if !text.trim().is_empty() => {
                    extra.push(TranscriptItem {
                        provider: Some(provider), model: Some(model.to_owned()),
                        ..plain("text", text.trim())
                    });
                }
                Block::Thinking { thinking, .. } if !thinking.trim().is_empty() => {
                    extra.push(plain("thinking", thinking.trim()));
                }
                Block::ToolUse { id, name, .. } => {
                    if name.is_empty() {
                        continue;
                    }
                    if let Some((decision_id, card)) = waiting.get(id.as_str()) {
                        extra.push(TranscriptItem {
                            kind: "confirm".into(),
                            text: card.title.clone(),
                            name: Some(name.to_string()),
                            tool_use_id: Some((*decision_id).clone()),
                            button: Some(card.button.clone()),
                            decision: Some("pending".into()),
                            provider: None,
                            model: None,
                        });
                    } else {
                        extra.push(TranscriptItem {
                            kind: "tool".into(),
                            text: tool_label(name).to_string(),
                            name: Some(name.to_string()),
                            tool_use_id: Some(id.to_string()),
                            button: None,
                            decision: None,
                            provider: None,
                            model: None,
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

async fn confirm_card(
    ctx: &AppCtx,
    active: &crate::ctx::ActiveGame,
    name: &str,
    input: &Value,
) -> Result<ConfirmCard, String> {
    let mut health_fix = None;
    let id = input["mod_id"].as_i64().unwrap_or_default();
    let (title, button) = match name {
        "install_nexus_file" => {
            let file_id = input["file_id"].as_u64().unwrap_or_default();
            let client = ctx.app.state::<crate::nexus::NexusState>().client()
                .map_err(|error| error.to_string())?;
            let domain = &active.def.nexus_domain;
            let (info, files) = tokio::try_join!(
                client.mod_info(domain, id as u64),
                client.mod_files(domain, id as u64),
            ).map_err(|error| crate::nexus::friendly(error).to_string())?;
            let file = files.into_iter().find(|file| file.file_id == file_id)
                .ok_or_else(|| "Nexus Mods couldn't verify that file.".to_string())?;
            (install_title(&info.name, &file.name, file.version.as_deref().or(file.mod_version.as_deref())), "Install")
        }
        "set_mod_enabled" => {
            let verb = if input["enabled"].as_bool() == Some(true) { "Enable" } else { "Disable" };
            (format!("{verb} {}?", mod_label(ctx, id)), verb)
        }
        "move_mod_priority" => {
            let priority = input["priority"].as_u64().unwrap_or_default();
            (format!("Move {} to priority {priority}? 0 is the bottom. Higher positions win file conflicts.", mod_label(ctx, id)), "Move")
        }
        "sort_plugins" => ("Sort the plugin load order with LOOT?".into(), "Sort"),
        "apply_health_fix" => {
            let id = input["issue_id"].as_str().unwrap_or_default();
            let (title, label, fix) = crate::health::current_fix(ctx, id)
                .ok_or_else(|| "That health fix is unavailable.".to_string())?;
            health_fix = Some(serde_json::to_value(fix).map_err(|_| "That health fix is unavailable.")?);
            (format!("{label} to address \"{title}\"?"), "Apply")
        }
        _ => return Err("That confirmation is unavailable.".into()),
    };
    let identity = crate::redact::Identity::with_credentials();
    Ok(ConfirmCard { title: crate::redact::redact(&title, &identity), button: button.into(), health_fix })
}

/// The install card's text, built only from what Nexus Mods says about the
/// exact file that will be downloaded (never from the model's wording).
fn install_title(mod_name: &str, file_name: &str, version: Option<&str>) -> String {
    let mut label = mod_name.trim().to_string();
    let file = file_name.trim();
    if !file.is_empty() && !file.eq_ignore_ascii_case(&label) {
        label = format!("{label}: {file}");
    }
    if let Some(version) = version.map(str::trim).filter(|v| !v.is_empty()) {
        label = format!("{label} {version}");
    }
    format!("Install {label} from Nexus Mods?")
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
        GameFamily::EldenRing => "Elden Ring mod order (config_eldenring.toml, first mod wins)",
        GameFamily::HogwartsLegacy => "Hogwarts Legacy pak order (~mods prefixes, last mod wins) and UE4SS Mods.txt",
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

async fn dispatch(
    ctx: &Ctx, active: &crate::ctx::ActiveGame, name: &str, input: Value, approval: Option<&ConfirmCard>,
) -> Result<Value, String> {
    tracing::debug!(tool = %name, "assistant tool");
    if !hearth_assistant::can_dispatch(name, &input, approval.is_some()) {
        return Err("That action requires confirmation.".into());
    }
    let identity = crate::redact::Identity::with_credentials();
    let value = match name {
        "get_setup" => get_setup(ctx, active),
        "list_mods" => list_mods(ctx, active).await,
        "mod_details" => mod_details(ctx, active, &input).await,
        "list_plugins" => list_plugins(ctx, active).await,
        "list_health" => Ok(list_health(ctx)),
        "recent_logs" => recent_logs(ctx, active, &identity).await,
        "nexus_search" => nexus_search(ctx, active, &input).await,
        "nexus_mod" => nexus_mod(ctx, active, &input).await,
        "install_nexus_file" => install_nexus_file(ctx, active, &input).await,
        "set_mod_enabled" => set_mod_enabled(ctx, active, &input).await,
        "move_mod_priority" => move_mod_priority(ctx, active, &input).await,
        "sort_plugins" => sort_plugins(ctx, active).await,
        "apply_health_fix" => apply_health_fix(ctx, active, &input, approval.and_then(|card| card.health_fix.as_ref())).await,
        _ => Err("That tool is not available.".into()),
    };
    match value {
        Ok(value) => Ok(redact_with(&prefixes(ctx, active), &identity, value)),
        Err(message) => Err(crate::redact::redact(&redact_paths(&message, &prefixes(ctx, active)), &identity)),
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

async fn conflict_list(ctx: &Ctx, active: &crate::ctx::ActiveGame) -> Vec<ConflictWinner> {
    let ctx = ctx.clone();
    let active = active.clone();
    blocking(move || crate::deploy::planned_conflicts(&ctx, &active))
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
    let winners = conflict_list(ctx, active).await;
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
    let winners = conflict_list(ctx, active).await;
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

async fn list_plugins(ctx: &Ctx, active: &crate::ctx::ActiveGame) -> Result<Value, String> {
    match crate::plugins::load_for(ctx.clone(), active.clone()).await {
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

async fn recent_logs(ctx: &Ctx, active: &crate::ctx::ActiveGame, identity: &crate::redact::Identity) -> Result<Value, String> {
    let dir = ctx.paths.logs();
    let prefixes = prefixes(ctx, active);
    let lines = blocking(move || Ok(read_log_lines(&dir)))
        .await
        .map_err(|error| error.to_string())?;
    let lines: Vec<String> = lines
        .into_iter()
        .map(|line| crate::redact::redact(&redact_paths(&line, &prefixes), identity))
        .map(|line| shorten(&line, 500))
        .collect();
    Ok(json!({ "lines": lines }))
}

fn read_log_lines(dir: &Path) -> Vec<String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file())
            && crate::report::is_hearth_log(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, entry.path()))
        })
        .collect();
    files.sort_by_key(|(modified, _)| *modified);
    let Some((_, path)) = files.last() else {
        return Vec::new();
    };
    let Ok(text) = crate::report::read_capped(path, LOG_TAIL as u64) else {
        return Vec::new();
    };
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
        crate::downloads::DownloadPurpose::InstallFor(active.def.id.clone(), active.profile),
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
    crate::deploy::run_if_active(ctx, active)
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
        let dest = usize::try_from(priority).ok().filter(|dest| *dest <= order.len())
            .ok_or_else(|| "That priority is outside the current mod list.".to_string())?;
        order.insert(dest, mod_id);
        store
            .reorder_profile(active.profile, &order)
            .map_err(|error| error.to_string())?;
    }
    ctx.emit("mods-changed", ());
    crate::deploy::run_if_active(ctx, active)
        .await
        .map_err(|error| error.to_string())?;
    Ok(json!({ "name": name, "priority": priority, "deployed": true }))
}

async fn sort_plugins(ctx: &Ctx, active: &crate::ctx::ActiveGame) -> Result<Value, String> {
    let sorted = crate::plugins::sort_for(ctx.clone(), active.clone())
        .await
        .map_err(|error| error.to_string())?;
    ctx.emit("plugins-changed", ());
    Ok(json!({ "sorted": true, "plugins": sorted.len() }))
}

async fn apply_health_fix(ctx: &Ctx, active: &crate::ctx::ActiveGame, input: &Value, approved: Option<&Value>) -> Result<Value, String> {
    let id = input
        .get("issue_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if id.is_empty() {
        return Err("That tool input didn't match what Hearth expected.".into());
    }
    let (_, _, fix) = crate::health::current_fix(ctx, &id)
        .filter(|(_, _, fix)| serde_json::to_value(fix).ok().as_ref() == approved)
        .ok_or_else(|| "That health fix changed. Ask for a new confirmation.".to_string())?;
    crate::health::run_fix(ctx, active, fix)
        .await
        .map_err(|error| error.to_string())?;
    Ok(json!({ "applied": true, "issue_id": id }))
}

#[cfg(test)]
mod confirm_tests {
    use super::install_title;
    use serde_json::json;

    #[test]
    fn install_card_names_the_verified_nexus_file() {
        assert_eq!(install_title("Better Armor", "Better Armor", Some("1.0")), "Install Better Armor 1.0 from Nexus Mods?");
        assert_eq!(
            install_title("SkyUI", "SkyUI_5_2_SE", Some("5.2")),
            "Install SkyUI: SkyUI_5_2_SE 5.2 from Nexus Mods?"
        );
        assert_eq!(install_title("Mod", "", None), "Install Mod from Nexus Mods?");
    }

    #[test]
    fn changes_only_run_with_an_approval_and_reads_never_need_one() {
        let install = json!({ "mod_id": 1234, "file_id": 11 });
        assert!(!hearth_assistant::can_dispatch("install_nexus_file", &install, false), "a change must not run unconfirmed");
        assert!(hearth_assistant::can_dispatch("install_nexus_file", &install, true));
        assert!(!hearth_assistant::can_dispatch("list_mods", &json!({}), true), "an approval can't be spent on a read");
        assert!(hearth_assistant::can_dispatch("list_mods", &json!({}), false));
        assert!(!hearth_assistant::can_dispatch("install_nexus_file", &json!({ "mod_id": "x" }), true), "bad input is refused");
        assert!(!hearth_assistant::can_dispatch("delete_everything", &json!({}), true), "unknown tools are refused");
    }
}
