//! Ask Hearth. The player connects an AI service with their own key. The model
//! can look at the setup by itself; whatever changes something waits on a card
//! until the player says yes.
//!
//! `hearth-assistant` talks to the services and knows the tools' names. This
//! module runs those tools and decides what leaves the PC.

mod chat;
pub mod connection;
mod host;
mod privacy;
mod setup;
mod tools;

pub(crate) use connection::saved_keys;

use crate::ctx::{ActiveGame, AppCtx, Ctx, blocking, lock};
use crate::error::{CmdError, CmdResult};
use crate::redact::Identity;
use chat::{Asks, Chat, ChatView, Item, Pending, Scope, Step};
use connection::Service;
use hearth_assistant::{
    AssistantError, Block, Message, ModelOption, Preset, RunOutcome, StreamPiece, ToolFuture, ToolSlot, detach, run_turn, system_prompt,
    tool_result,
};
use hearth_core::store::Store;
use hearth_core::{AppPaths, GameId};
use host::{Action, Host, shorten};
use privacy::Privacy;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tauri::State;

/// Changes whenever open cards should stop counting.
const SCOPE_KEY: &str = "assistant.scope";
const MAX_QUESTION: usize = 8_000;

#[derive(Default)]
pub struct AssistantGate {
    /// Held while something is being answered or changed.
    turn: tokio::sync::Mutex<()>,
    stop: tokio::sync::Notify,
    /// Model lists that loaded since Hearth started.
    lists: Mutex<HashMap<Preset, Vec<ModelOption>>>,
}

impl AssistantGate {
    fn begin(&self) -> CmdResult<tokio::sync::MutexGuard<'_, ()>> {
        self.turn.try_lock().map_err(|_| CmdError::user("Ask Firefellow is still answering."))
    }
}

/// Open cards were about the game, folder or profile that's changing now.
pub(crate) fn expire_approvals(store: &Store) -> CmdResult<()> {
    Ok(store.set_setting(SCOPE_KEY, &uuid::Uuid::new_v4().to_string())?)
}

/// Deletes the chat about a game Hearth is forgetting.
pub(crate) fn forget_chat(paths: &AppPaths, game: &GameId) {
    let deleted = chat::path(paths, Some(game)).map(|path| chat::delete(paths, &path));
    if let Ok(Err(error)) = deleted {
        tracing::warn!(%error, "couldn't delete a removed game's chat");
    }
}

/// The game that's open, or `None` before the first one was added.
fn open_game(ctx: &AppCtx) -> CmdResult<Option<ActiveGame>> {
    let Some(id) = ctx.active_game_id()? else { return Ok(None) };
    let added = ctx.store().install(&id)?.is_some();
    if added { ctx.active_for(&id).map(Some) } else { Ok(None) }
}

// ---- one round with the model ----------------------------------------------

/// Sent as `assistant-delta` while an answer comes in.
#[derive(Clone, Serialize)]
struct Delta {
    kind: &'static str,
    text: String,
    skill: bool,
}

impl Delta {
    fn tool(text: &str, skill: bool) -> Self {
        Self { kind: "tool", text: text.into(), skill }
    }
}

struct Turn {
    path: PathBuf,
    scope: Scope,
    chat: Chat,
    host: Host,
    /// How much of what came after the last question is on screen.
    shown: usize,
}

impl Turn {
    /// Opens the chat for the game that's open now.
    async fn begin(ctx: &Ctx) -> CmdResult<Self> {
        let ctx = ctx.clone();
        blocking(move || {
            let active = open_game(&ctx)?;
            let scope = Scope::capture(&ctx.store())?;
            let path = chat::path(&ctx.paths, active.as_ref().map(|active| &active.def.id))?;
            let chat = Chat::open(&path, &scope);
            let privacy = Privacy::new(Identity::with_credentials());
            privacy.hide(&ctx.paths.root);
            if let Some(active) = &active {
                privacy.hide(&active.install.path);
                privacy.hide(&active.staging_root);
            }
            chat.handles.folders().for_each(|folder| privacy.hide(folder));
            let host = Host {
                samples: chat::samples(&ctx.paths, &chat.session),
                handles: Arc::new(Mutex::new(chat.handles.clone())),
                privacy: Arc::new(privacy),
                cancelled: Arc::default(),
                active,
                ctx,
            };
            Ok(Self { shown: chat.since_question(), path, scope, chat, host })
        })
        .await
    }

    fn save(&mut self) -> CmdResult<()> {
        self.chat.handles = lock(&self.host.handles).clone();
        self.chat.write(&self.path)
    }

    /// Adds the player's question. The first one about a game or profile
    /// brings a few facts along.
    fn ask(&mut self, question: &str) {
        let question = shorten(&self.host.privacy.text(question), MAX_QUESTION);
        let about = self.host.active.as_ref().map_or_else(String::new, |active| format!("{}/{}", active.def.id, active.profile));
        let message = if self.chat.messages.is_empty() || self.chat.about != about {
            self.chat.about = about;
            format!("{}\n\n{question}", self.host.privacy.text(&tools::snapshot(&self.host)))
        } else {
            question.clone()
        };
        self.chat.messages.push(Message::user(message));
        self.chat.items.push(Item::User { text: question });
        self.chat.tool_rounds = 0;
        self.shown = 0;
    }

    /// Lets the model work until it's done, stopped, or waits for the player.
    /// An error means that nothing came of it.
    async fn answer(&mut self, service: &Service, stop: Pin<&mut impl Future<Output = ()>>) -> Result<(), String> {
        let system = system_prompt(self.host.active.as_ref().map(|active| active.def.name.as_str()));
        self.chat.on_this_pc = service.on_this_pc;
        let writer = service.client.fingerprint(&service.model.id, &system);
        if self.chat.written_by != writer {
            detach(&mut self.chat.messages);
            self.chat.written_by = writer;
        }
        let unsaved = Arc::new(Mutex::new(String::new()));
        let before = self.chat.items.len();
        let ended = tokio::select! {
            biased;
            () = stop => None,
            result = self.work(service, &system, &unsaved) => Some(result),
        };
        let trouble = match ended {
            Some(Ok(())) => return Ok(()),
            Some(Err(error)) => {
                tracing::warn!(service = service.preset.id(), %error, "Ask Hearth got no answer");
                error.user_message(service.preset)
            }
            None => {
                self.host.cancelled.store(true, Ordering::Relaxed);
                "Stopped.".into()
            }
        };
        // Half an answer is still worth reading, and the model should know
        // what it already said.
        let partial = lock(&unsaved).trim().to_owned();
        if !partial.is_empty() {
            self.chat.messages.push(Message::assistant(vec![Block::Text { text: partial, extra: Map::new() }]));
        }
        self.absorb(service, HashMap::new());
        if self.chat.items.len() == before && !self.host.cancelled.load(Ordering::Relaxed) {
            return Err(trouble);
        }
        self.chat.notice(trouble);
        Ok(())
    }

    async fn work(&mut self, service: &Service, system: &str, unsaved: &Arc<Mutex<String>>) -> Result<(), AssistantError> {
        loop {
            let host = self.host.clone();
            let look = move |name: String, input: Value| -> ToolFuture {
                let host = host.clone();
                Box::pin(async move { host.read(&name, input).await })
            };
            let ctx = self.host.ctx.clone();
            let heard = unsaved.clone();
            let mut show = move |piece: StreamPiece| {
                let delta = match piece {
                    StreamPiece::Text(text) => {
                        lock(&heard).push_str(&text);
                        Delta { kind: "text", text, skill: false }
                    }
                    StreamPiece::Thinking(text) => Delta { kind: "thinking", text, skill: false },
                    StreamPiece::Tool { label, skill } => Delta::tool(label, skill),
                    StreamPiece::Kept => {
                        lock(&heard).clear();
                        return;
                    }
                };
                if !delta.text.is_empty() {
                    ctx.emit("assistant-delta", delta);
                }
            };
            let (messages, rounds) = (&mut self.chat.messages, &mut self.chat.tool_rounds);
            let slots = match run_turn(&service.client, &service.model.id, system, messages, rounds, &look, &mut show).await? {
                RunOutcome::NeedsConfirm { slots } => slots,
                RunOutcome::Finished { notice, .. } => {
                    self.absorb(service, HashMap::new());
                    self.chat.items.extend(notice.map(|text| Item::Notice { text }));
                    return Ok(());
                }
            };
            // Stopping while Hearth checks these must not leave calls without
            // results in the chat, so the message waits outside until then.
            let asked = self.chat.messages.pop();
            let (steps, cards) = self.check(slots).await;
            self.chat.messages.extend(asked);
            lock(unsaved).clear();
            self.absorb(service, cards);
            self.chat.pending = Some(Pending { scope: self.scope.clone(), steps });
            if self.chat.waiting() {
                return Ok(());
            }
            // Nothing was worth a card. The model hears why and goes on.
            self.chat.settle();
        }
    }

    /// Turns each change the model wants into a card, or into the reason why
    /// it can't be done.
    async fn check(&self, slots: Vec<ToolSlot>) -> (Vec<Step>, HashMap<String, Item>) {
        let mut steps = Vec::new();
        let mut shown = HashMap::new();
        for ToolSlot { tool_use_id, name, input, result } in slots {
            if result.is_some() {
                steps.push(Step { tool_use_id, asks: None, result });
                continue;
            }
            let label = if name == "propose_game_setup" { "Tried out a setup" } else { "Checked if that works" };
            self.host.ctx.emit("assistant-delta", Delta::tool(label, false));
            let step = match self.host.prepare(&name, input).await {
                Ok((card, action)) => {
                    let asks = Some(Asks { card: card.id.clone(), action });
                    shown.insert(tool_use_id.clone(), Item::Card { card });
                    Step { tool_use_id, asks, result: None }
                }
                Err(problem) => {
                    shown.insert(tool_use_id.clone(), Item::Tool { text: label.into(), skill: false });
                    let result = Some(tool_result(tool_use_id.clone(), Err(problem)));
                    Step { tool_use_id, asks: None, result }
                }
            };
            steps.push(step);
        }
        (steps, shown)
    }

    fn absorb(&mut self, service: &Service, instead: HashMap<String, Item>) {
        self.shown = self.chat.absorb(self.shown, &service.model.name, instead);
    }

    /// Does what the player said yes to. The answer is on disk before
    /// anything happens, so a crash can never lead to doing it twice.
    async fn carry_out(&mut self, card: &str, action: Action, picked: Option<PathBuf>, stop: Pin<&mut impl Future<Output = ()>>) -> CmdResult<bool> {
        self.chat.approve(card, Err("Firefellow closed before this finished, so it may or may not have happened. Check before trying again.".into()));
        self.save()?;
        let setup = matches!(action, Action::SaveSetup(_));
        let host = self.host.clone();
        let mut work = std::pin::pin!(host.carry_out(action, picked));
        // A change that started always finishes. Stopping only means that the
        // model doesn't go on afterwards.
        let (stopped, (result, shown)) = tokio::select! {
            biased;
            done = work.as_mut() => (false, done),
            () = stop => {
                self.host.cancelled.store(true, Ordering::Relaxed);
                (true, work.await)
            }
        };
        if let Err(problem) = &result {
            tracing::info!(%problem, "an approved step didn't work out");
        }
        self.chat.approve(card, result);
        self.chat.items.extend(shown);
        if setup {
            self.catch_up()?;
        }
        Ok(stopped)
    }

    /// A new setup can change the open game itself. Its next cards belong to
    /// the game as it is now, as long as it's still the open one.
    fn catch_up(&mut self) -> CmdResult<()> {
        let now = Scope::capture(&self.host.ctx.store())?;
        if now.same_place(&self.scope) {
            self.scope = now;
            self.host.active = open_game(&self.host.ctx)?;
        }
        Ok(())
    }

    /// The chat about setting up a game goes on in that game's own chat.
    fn carry_over(&self) -> CmdResult<()> {
        let new = self.chat.items.iter().rev().find_map(|item| if let Item::Game { id, .. } = item { Some(GameId::new(id)) } else { None });
        if let Some(id) = new {
            let path = chat::path(&self.host.ctx.paths, Some(&id))?;
            if path != self.path && !path.exists() {
                self.chat.write(&path)?;
            }
        }
        Ok(())
    }
}

// ---- commands --------------------------------------------------------------

#[tauri::command]
pub async fn assistant_load(ctx: State<'_, Ctx>) -> CmdResult<ChatView> {
    let ctx = ctx.inner().clone();
    blocking(move || {
        let game = open_game(&ctx)?;
        let scope = Scope::capture(&ctx.store())?;
        let path = chat::path(&ctx.paths, game.as_ref().map(|game| &game.def.id))?;
        Ok(Chat::open(&path, &scope).view())
    })
    .await
}

#[tauri::command]
pub async fn assistant_new_chat(ctx: State<'_, Ctx>, gate: State<'_, AssistantGate>) -> CmdResult<ChatView> {
    let _busy = gate.begin()?;
    let ctx = ctx.inner().clone();
    blocking(move || {
        let game = open_game(&ctx)?;
        let path = chat::path(&ctx.paths, game.as_ref().map(|game| &game.def.id))?;
        chat::delete(&ctx.paths, &path).map_err(|error| {
            tracing::warn!(%error, "couldn't delete a chat");
            CmdError::user("Firefellow couldn't delete the old chat. Close other programs that may be using it, then try again.")
        })?;
        Ok(Chat::start().view())
    })
    .await
}

#[tauri::command]
pub async fn assistant_send(ctx: State<'_, Ctx>, gate: State<'_, AssistantGate>, text: String) -> CmdResult<ChatView> {
    let _busy = gate.begin()?;
    // Listening from here on, so a quick Stop isn't missed.
    let mut stop = std::pin::pin!(gate.stop.notified());
    stop.as_mut().enable();
    let text = text.trim();
    if text.is_empty() {
        return Err(CmdError::user("Type a question first."));
    }
    let mut turn = Turn::begin(&ctx).await?;
    let service = connection::service(&ctx, &turn.chat.session).await?;
    turn.chat.decline_open();
    if turn.chat.must_stay_here(service.on_this_pc) {
        turn.chat.keep_here(&service.model.name);
    }
    turn.ask(text);
    // Without an answer the question goes back to the player, not in the chat.
    turn.answer(&service, stop).await.map_err(CmdError::user)?;
    turn.save()?;
    Ok(turn.chat.view())
}

#[tauri::command]
pub async fn assistant_decide(
    ctx: State<'_, Ctx>,
    gate: State<'_, AssistantGate>,
    id: String,
    approve: bool,
    path: Option<String>,
) -> CmdResult<ChatView> {
    let _busy = gate.begin()?;
    let mut stop = std::pin::pin!(gate.stop.notified());
    stop.as_mut().enable();
    let mut turn = Turn::begin(&ctx).await?;
    let Some(action) = turn.chat.action(&id).cloned() else {
        // It expired, or was answered already. Show what's true now.
        turn.save()?;
        return Ok(turn.chat.view());
    };
    let stopped = if approve {
        turn.carry_out(&id, action, path.map(PathBuf::from), stop.as_mut()).await?
    } else {
        turn.chat.decline(&id);
        false
    };
    turn.save()?;
    if turn.chat.waiting() {
        return Ok(turn.chat.view());
    }
    turn.chat.settle();
    let told = if stopped {
        Err("Stopped.".into())
    } else {
        match connection::service(&ctx, &turn.chat.session).await {
            Ok(service) if turn.chat.must_stay_here(service.on_this_pc) => {
                Err(format!("This chat was with a model on this PC. Ask {} to go on with it.", service.model.name))
            }
            Ok(service) => turn.answer(&service, stop).await,
            Err(error) => Err(error.to_string()),
        }
    };
    if let Err(message) = told {
        // What the player decided stands, even if the model can't comment.
        turn.chat.notice(message);
    }
    turn.save()?;
    turn.carry_over()?;
    Ok(turn.chat.view())
}

#[tauri::command]
pub fn assistant_stop(gate: State<'_, AssistantGate>) {
    gate.stop.notify_waiters();
}
