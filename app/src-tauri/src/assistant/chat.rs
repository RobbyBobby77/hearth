//! A saved chat: what the player sees, what the model gets back next time,
//! and the cards that wait for an answer.

use super::SCOPE_KEY;
use super::host::Action;
use super::setup::Handles;
use crate::error::{CmdError, CmdResult};
use hearth_assistant::{
    Block, Content, Message, Role, ToolResult, declined_result, find_tool, tool_label, tool_result, tool_result_message,
};
use hearth_core::store::Store;
use hearth_core::{AppPaths, GameId, ProfileId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MAX_FILE: u64 = 32 * 1024 * 1024;
/// The chat for when no game is open. No game's id starts with "_".
const NO_GAME: &str = "_no-game";

// ---- what the player sees --------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(super) enum Item {
    User {
        text: String,
    },
    Thinking {
        text: String,
    },
    Notice {
        text: String,
    },
    Assistant {
        text: String,
        /// The model that wrote it.
        by: Option<String>,
    },
    Tool {
        text: String,
        #[serde(default)]
        skill: bool,
    },
    Card {
        card: Card,
    },
    /// A game that was just set up, ready to open.
    Game {
        id: String,
        name: String,
        path: String,
    },
}

/// A question only the player can answer. Hearth fills it in from what it
/// checked itself; only `why` is the model's own text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Card {
    pub id: String,
    pub title: String,
    pub details: Vec<Detail>,
    pub warning: Option<String>,
    pub why: Option<String>,
    pub button: String,
    /// What the player has to choose before the button does anything.
    pub pick: Option<Pick>,
    pub state: CardState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Detail {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Pick {
    Folder,
    Archive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum CardState {
    Pending,
    Approved,
    Declined,
    Expired,
}

impl Card {
    pub fn new(title: impl Into<String>, button: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            title: title.into(),
            details: Vec::new(),
            warning: None,
            why: None,
            button: button.into(),
            pick: None,
            state: CardState::Pending,
        }
    }

    pub fn detail(mut self, label: &str, value: impl Into<String>) -> Self {
        self.details.push(Detail { label: label.into(), value: value.into() });
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatView {
    items: Vec<Item>,
    /// A card is waiting for the player.
    pending: bool,
}

// ---- approvals -------------------------------------------------------------

/// What an approval is for. When any of this changes, it no longer counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Scope {
    game: Option<GameId>,
    profile: Option<ProfileId>,
    folder: Option<PathBuf>,
    revision: Option<String>,
}

impl Scope {
    pub fn capture(store: &Store) -> CmdResult<Self> {
        let install = match store.get_setting::<GameId>("active_game")? {
            Some(id) => store.install(&id)?,
            None => None,
        };
        Ok(Self {
            game: install.as_ref().map(|install| install.game.clone()),
            profile: install.as_ref().and_then(|install| install.active_profile),
            folder: install.map(|install| install.path),
            revision: store.get_setting(SCOPE_KEY)?,
        })
    }

    /// The same game, folder and profile, whatever happened in between.
    pub fn same_place(&self, other: &Self) -> bool {
        (&self.game, self.profile, &self.folder) == (&other.game, other.profile, &other.folder)
    }
}

/// The calls of one answer, at least one of which waits for the player.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Pending {
    pub scope: Scope,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Step {
    pub tool_use_id: String,
    pub asks: Option<Asks>,
    pub result: Option<ToolResult>,
}

/// A card, and what saying yes to it does.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Asks {
    pub card: String,
    pub action: Action,
}

impl Step {
    fn is(&self, card: &str) -> bool {
        self.asks.as_ref().is_some_and(|asks| asks.card == card)
    }
}

// ---- the chat --------------------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Chat {
    /// A random name for this chat. Also names its temporary folder.
    pub session: String,
    pub items: Vec<Item>,
    pub messages: Vec<Message>,
    pub tool_rounds: u32,
    /// The model, instructions and tools the newest answer came from.
    pub written_by: String,
    /// The newest question went to a model on this PC.
    pub on_this_pc: bool,
    /// The game and profile the newest snapshot described.
    pub about: String,
    pub pending: Option<Pending>,
    pub handles: Handles,
}

impl Chat {
    pub fn start() -> Self {
        Self { session: Uuid::new_v4().to_string(), on_this_pc: true, ..Self::default() }
    }

    /// Opens a saved chat. Cards from before the game or profile changed have
    /// expired. A chat that can't be read becomes a new one.
    pub fn open(path: &Path, scope: &Scope) -> Self {
        let mut chat = Self::read(path).unwrap_or_else(Self::start);
        if chat.pending.as_ref().is_some_and(|pending| &pending.scope != scope) {
            chat.expire();
        }
        // Hearth closed after the last answer, before the model heard it.
        chat.settle();
        chat
    }

    fn read(path: &Path) -> Option<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path).ok()?.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > MAX_FILE {
            return None;
        }
        // Chats from Hearth 0.2.13 have no session, and another shape.
        serde_json::from_slice::<Self>(&bytes).ok().filter(|chat| Uuid::parse_str(&chat.session).is_ok())
    }

    pub fn write(&self, path: &Path) -> CmdResult<()> {
        let failed = || CmdError::user("Firefellow couldn't save this chat. Check that there's space left on the drive.");
        let folder = path.parent().ok_or_else(failed)?;
        std::fs::create_dir_all(folder)?;
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(file.as_file_mut(), self).map_err(|_| failed())?;
        file.as_file_mut().flush()?;
        file.persist(path).map_err(|error| error.error)?;
        Ok(())
    }

    pub fn view(&self) -> ChatView {
        let models: HashSet<&str> = self
            .items
            .iter()
            .filter_map(|item| if let Item::Assistant { by, .. } = item { by.as_deref() } else { None })
            .collect();
        let several = models.len() > 1;
        let items = self
            .items
            .iter()
            .cloned()
            .map(|item| match item {
                // Who wrote it only matters once there's more than one.
                Item::Assistant { text, .. } if !several => Item::Assistant { text, by: None },
                item => item,
            })
            .collect();
        ChatView { items, pending: self.waiting() }
    }

    /// Whether what was said may have been meant for this PC only, while the
    /// next answer would come from somewhere else.
    pub fn must_stay_here(&self, next_on_this_pc: bool) -> bool {
        self.on_this_pc && !next_on_this_pc && !self.messages.is_empty()
    }

    /// Starts over for the model. The player still sees everything.
    pub fn keep_here(&mut self, next: &str) {
        self.messages.clear();
        self.notice(format!("What you wrote to the model on this PC stays on this PC. {next} sees the chat from here on."));
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        self.items.push(Item::Notice { text: text.into() });
    }

    // ---- cards -------------------------------------------------------------

    pub fn waiting(&self) -> bool {
        self.pending.as_ref().is_some_and(|pending| pending.steps.iter().any(|step| step.result.is_none()))
    }

    /// What saying yes to a card does, while the card still waits.
    pub fn action(&self, card: &str) -> Option<&Action> {
        let step = self.pending.as_ref()?.steps.iter().find(|step| step.is(card) && step.result.is_none())?;
        step.asks.as_ref().map(|asks| &asks.action)
    }

    /// Records a no.
    pub fn decline(&mut self, card: &str) {
        self.set_result(card, declined_result);
        self.mark(&[card.to_owned()], CardState::Declined);
    }

    /// Records a yes, and what came of it.
    pub fn approve(&mut self, card: &str, outcome: Result<Value, String>) {
        self.set_result(card, |id| tool_result(id, outcome));
        self.mark(&[card.to_owned()], CardState::Approved);
    }

    fn set_result(&mut self, card: &str, result: impl FnOnce(String) -> ToolResult) {
        let mut steps = self.pending.iter_mut().flat_map(|pending| &mut pending.steps);
        if let Some(step) = steps.find(|step| step.is(card)) {
            step.result = Some(result(step.tool_use_id.clone()));
        }
    }

    fn mark(&mut self, cards: &[String], state: CardState) {
        for item in &mut self.items {
            if let Item::Card { card } = item
                && cards.contains(&card.id)
            {
                card.state = state;
            }
        }
    }

    /// Hands the results to the model once every card has its answer.
    pub fn settle(&mut self) {
        if self.waiting() {
            return;
        }
        if let Some(pending) = self.pending.take() {
            let results: Vec<_> = pending.steps.into_iter().filter_map(|step| step.result).collect();
            self.messages.push(tool_result_message(&results));
        }
    }

    /// Ends every card that still waits. Returns whether there were any.
    fn close(&mut self, state: CardState, result: impl Fn(&str) -> ToolResult) -> bool {
        let mut open = Vec::new();
        for step in self.pending.iter_mut().flat_map(|pending| &mut pending.steps) {
            if step.result.is_none() {
                step.result = Some(result(&step.tool_use_id));
                open.extend(step.asks.as_ref().map(|asks| asks.card.clone()));
            }
        }
        self.mark(&open, state);
        self.settle();
        !open.is_empty()
    }

    /// Says no to every open card. Asking something else is an answer too.
    pub fn decline_open(&mut self) {
        self.close(CardState::Declined, |id| declined_result(id));
    }

    fn expire(&mut self) {
        let expired = self.close(CardState::Expired, |id| {
            tool_result(id, Err("The game or profile changed before the player answered, so nothing was done.".into()))
        });
        if expired {
            self.notice("The game or profile changed, so the suggestion above no longer counts. Ask again if you still want it.");
        }
    }

    // ---- what the model wrote ----------------------------------------------

    /// How many messages came after the player's last question. Dropping a
    /// model's private notes can shorten the chat before it, but not this.
    pub fn since_question(&self) -> usize {
        self.messages
            .iter()
            .rposition(|message| message.role == Role::User && matches!(message.content, Content::Text(_)))
            .map_or(self.messages.len(), |question| self.messages.len() - question - 1)
    }

    /// Shows what the model wrote after the first `shown` messages since the
    /// question. `instead` holds what to show for a call in place of its
    /// usual line. Returns how many messages are on screen now.
    pub fn absorb(&mut self, shown: usize, by: &str, mut instead: HashMap<String, Item>) -> usize {
        let since = self.since_question();
        let from = self.messages.len() - since + shown.min(since);
        let mut items = Vec::new();
        for message in &self.messages[from..] {
            let (Role::Assistant, Content::Blocks(blocks)) = (message.role, &message.content) else {
                continue;
            };
            for block in blocks {
                match block {
                    Block::Text { text, .. } if !text.trim().is_empty() => {
                        items.push(Item::Assistant { text: text.trim().into(), by: Some(by.into()) });
                    }
                    Block::Thinking { thinking, .. } if !thinking.trim().is_empty() => {
                        items.push(Item::Thinking { text: thinking.trim().into() });
                    }
                    Block::ToolUse { id, name, input, .. } => {
                        if let Some(item) = instead.remove(id) {
                            items.push(item);
                        } else if find_tool(name).is_some_and(|tool| !tool.confirm) {
                            items.push(Item::Tool { text: tool_label(name, input).into(), skill: name == "read_skill" });
                        }
                    }
                    _ => {}
                }
            }
        }
        self.items.extend(items);
        since
    }
}

// ---- files -----------------------------------------------------------------

/// Every game has its own chat.
pub(super) fn path(paths: &AppPaths, game: Option<&GameId>) -> CmdResult<PathBuf> {
    let name = game.map_or(NO_GAME, GameId::as_str);
    let safe = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    if name.is_empty() || !name.bytes().all(safe) {
        return Err(CmdError::user("That game isn't available."));
    }
    Ok(paths.root.join("assistant").join(format!("{name}.json")))
}

/// Deletes a chat, and what Hearth unpacked for it.
pub(super) fn delete(paths: &AppPaths, path: &Path) -> std::io::Result<()> {
    let gone = |result: std::io::Result<()>| match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    };
    // `read` only accepts a session it could have made, so this can't name
    // any other folder.
    if let Some(chat) = Chat::read(path)
        && let Err(error) = gone(std::fs::remove_dir_all(samples(paths, &chat.session)))
    {
        tracing::warn!(%error, "couldn't remove the mods unpacked for a chat");
    }
    gone(std::fs::remove_file(path))
}

/// Where the mods this chat looks into are unpacked.
pub(super) fn samples(paths: &AppPaths, session: &str) -> PathBuf {
    paths.temp().join("assistant").join(session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::GameStore;
    use hearth_core::store::GameInstall;
    use serde_json::{Map, json};

    fn text(text: &str) -> Block {
        Block::Text { text: text.into(), extra: Map::new() }
    }

    fn call(id: &str, name: &str) -> Block {
        Block::ToolUse { id: id.into(), name: name.into(), input: json!({}), extra: Map::new() }
    }

    fn scope(profile: ProfileId) -> Scope {
        Scope {
            game: Some(GameId::new("skyrimse")),
            profile: Some(profile),
            folder: Some("D:/Games/Example".into()),
            revision: None,
        }
    }

    /// A chat that waits on one card, next to a call that already ran.
    fn waiting() -> (Chat, String) {
        let mut chat = Chat::start();
        chat.messages.push(Message::user("Sort my plugins"));
        chat.items.push(Item::User { text: "Sort my plugins".into() });
        chat.messages
            .push(Message::assistant(vec![text("LOOT can do that."), call("a", "list_plugins"), call("b", "sort_plugins")]));
        let card = Card::new("Sort your load order with LOOT?", "Sort");
        let id = card.id.clone();
        assert_eq!(chat.absorb(0, "Example", HashMap::from([("b".to_string(), Item::Card { card })])), 1);
        chat.pending = Some(Pending {
            scope: scope(1),
            steps: vec![
                Step { tool_use_id: "a".into(), asks: None, result: Some(tool_result("a", Ok(json!({ "plugins": [] })))) },
                Step {
                    tool_use_id: "b".into(),
                    asks: Some(Asks { card: id.clone(), action: Action::SortPlugins }),
                    result: None,
                },
            ],
        });
        (chat, id)
    }

    fn card_state(chat: &Chat) -> CardState {
        chat.items.iter().find_map(|item| if let Item::Card { card } = item { Some(card.state) } else { None }).unwrap()
    }

    /// The results the model gets, as `(call, text)`.
    fn results(message: &Message) -> Vec<(String, String)> {
        let Content::Blocks(blocks) = &message.content else { panic!("not results") };
        blocks
            .iter()
            .map(|block| match block {
                Block::ToolResult(result) => (result.tool_use_id.clone(), result.content.clone()),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_chat_survives_a_restart_with_its_card() {
        let data = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(data.path().to_path_buf());
        let file = path(&paths, Some(&GameId::new("skyrimse"))).unwrap();
        let (chat, card) = waiting();
        chat.write(&file).unwrap();

        let chat = Chat::open(&file, &scope(1));
        assert_eq!(chat.action(&card), Some(&Action::SortPlugins));
        let view = serde_json::to_value(chat.view()).unwrap();
        assert_eq!(view["pending"], true);
        let kinds: Vec<_> = view["items"].as_array().unwrap().iter().map(|item| item["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["user", "assistant", "tool", "card"]);
        assert_eq!(view["items"][3]["card"]["state"], "pending");
        assert_eq!(view["items"][3]["card"]["pick"], Value::Null);
    }

    #[test]
    fn an_approval_from_another_profile_never_counts() {
        let data = tempfile::tempdir().unwrap();
        let file = data.path().join("chat.json");
        let (chat, card) = waiting();
        chat.write(&file).unwrap();

        let chat = Chat::open(&file, &scope(2));
        assert_eq!(chat.action(&card), None);
        assert_eq!(card_state(&chat), CardState::Expired);
        assert!(matches!(chat.items.last(), Some(Item::Notice { text }) if text.contains("no longer counts")));
        // The model hears that it didn't happen.
        let told = results(chat.messages.last().unwrap());
        assert!(told[1].1.contains("nothing was done"), "{told:?}");
        // The same after Hearth marked the approvals stale on purpose.
        let revised = Scope { revision: Some("later".into()), ..scope(1) };
        assert_eq!(Chat::open(&file, &revised).action(&card), None);
    }

    #[test]
    fn asking_something_else_says_no() {
        let (mut chat, card) = waiting();
        chat.decline_open();
        assert_eq!((card_state(&chat), chat.action(&card)), (CardState::Declined, None));
        assert_eq!(results(chat.messages.last().unwrap())[1], ("b".into(), "The player said no.".into()));
        assert!(chat.pending.is_none());
        // Nothing is open now, so nothing more is said.
        let messages = chat.messages.len();
        chat.decline_open();
        assert_eq!(chat.messages.len(), messages);
    }

    #[test]
    fn a_yes_that_was_cut_off_by_a_crash_is_not_run_again() {
        let data = tempfile::tempdir().unwrap();
        let file = data.path().join("chat.json");
        let (mut chat, card) = waiting();
        chat.approve(&card, Err("Firefellow closed before this finished.".into()));
        chat.write(&file).unwrap();

        let chat = Chat::open(&file, &scope(1));
        assert_eq!((card_state(&chat), chat.action(&card)), (CardState::Approved, None));
        assert!(results(chat.messages.last().unwrap())[1].1.contains("closed before"));
    }

    #[test]
    fn only_new_messages_are_shown_even_after_notes_are_dropped() {
        let mut chat = Chat::start();
        chat.messages = vec![
            Message::user("First"),
            // Dropping a model's private notes removes this one.
            Message::assistant(vec![Block::Thinking { thinking: "Hm.".into(), extra: Map::new() }]),
            Message::user("Second"),
            Message::assistant(vec![text("One.")]),
        ];
        let shown = chat.absorb(0, "Example", HashMap::new());
        assert!(hearth_assistant::detach(&mut chat.messages));
        chat.messages.push(Message::assistant(vec![text("Two."), call("x", "sort_plugins"), call("y", "nonsense")]));
        chat.absorb(shown, "Example", HashMap::new());
        let said: Vec<_> = chat
            .items
            .iter()
            .map(|item| if let Item::Assistant { text, .. } = item { text.as_str() } else { panic!("{item:?}") })
            .collect();
        // A change that never became a card isn't shown as if it happened.
        assert_eq!(said, ["One.", "Two."]);
    }

    #[test]
    fn who_wrote_it_shows_once_there_is_more_than_one() {
        let mut chat = Chat::start();
        let by = |chat: &Chat, index: usize| serde_json::to_value(chat.view()).unwrap()["items"][index]["by"].clone();
        chat.items.push(Item::Assistant { text: "Hi".into(), by: Some("Claude Opus 5.6".into()) });
        assert_eq!(by(&chat, 0), Value::Null);
        chat.items.push(Item::Assistant { text: "Hello".into(), by: Some("qwen3.5:9b".into()) });
        assert_eq!((by(&chat, 0), by(&chat, 1)), (json!("Claude Opus 5.6"), json!("qwen3.5:9b")));
    }

    #[test]
    fn words_for_a_model_on_this_pc_are_not_sent_elsewhere() {
        let mut chat = Chat::start();
        assert!(!chat.must_stay_here(false), "there's nothing to keep yet");
        chat.messages.push(Message::user("Something private"));
        chat.items.push(Item::User { text: "Something private".into() });
        assert!(!chat.must_stay_here(true));
        assert!(chat.must_stay_here(false));

        chat.keep_here("Claude Opus 5.6");
        assert!(chat.messages.is_empty() && chat.items.len() == 2);
        assert!(matches!(&chat.items[1], Item::Notice { text } if text.contains("Claude Opus 5.6 sees the chat from here on")));

        // A chat with a service elsewhere can move to another one.
        chat.messages.push(Message::user("Hi"));
        chat.on_this_pc = false;
        assert!(!chat.must_stay_here(false));
    }

    #[test]
    fn old_broken_and_missing_chats_start_over() {
        let data = tempfile::tempdir().unwrap();
        let file = data.path().join("chat.json");
        let is_new = || {
            let chat = Chat::open(&file, &scope(1));
            chat.items.is_empty() && chat.messages.is_empty() && Uuid::parse_str(&chat.session).is_ok()
        };
        assert!(is_new());
        for old in [
            r#"{"messages":[{"role":"user","content":"Hi"}],"transcript":[]}"#,
            r#"{"session":"../..","messages":[{"role":"user","content":"Hi"}]}"#,
            "{",
            "",
        ] {
            std::fs::write(&file, old).unwrap();
            assert!(is_new(), "{old}");
        }
    }

    #[test]
    fn chats_stay_in_their_own_folder_and_can_be_deleted() {
        let data = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(data.path().to_path_buf());
        for bad in ["", "..", "../settings", "a/b", "a\\b", "C:x"] {
            assert!(path(&paths, Some(&GameId::new(bad))).is_err(), "{bad}");
        }
        let file = path(&paths, None).unwrap();
        assert_eq!(file, data.path().join("assistant").join("_no-game.json"));
        let chat = Chat::start();
        chat.write(&file).unwrap();
        let sample = samples(&paths, &chat.session).join("mod-1");
        std::fs::create_dir_all(&sample).unwrap();
        delete(&paths, &file).unwrap();
        assert!(!file.exists() && !sample.exists());
        // Deleting what isn't there is fine.
        delete(&paths, &file).unwrap();
    }

    #[test]
    fn a_scope_follows_the_open_game() {
        let store = Store::open_in_memory().unwrap();
        let nothing = Scope::capture(&store).unwrap();
        assert_eq!(nothing.game, None);
        let id = GameId::new("skyrimse");
        store.set_setting("active_game", &id).unwrap();
        // Selected, but not added yet.
        assert_eq!(Scope::capture(&store).unwrap(), nothing);

        let profile = store.create_profile(&id, "Default").unwrap().id;
        store
            .upsert_install(&GameInstall {
                game: id,
                path: "D:/Games/Example".into(),
                store: GameStore::Steam,
                staging_dir: None,
                active_profile: Some(profile),
            })
            .unwrap();
        let open = Scope::capture(&store).unwrap();
        assert!(!open.same_place(&nothing));
        super::super::expire_approvals(&store).unwrap();
        let later = Scope::capture(&store).unwrap();
        assert!(later != open && later.same_place(&open));
    }
}
