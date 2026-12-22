//! Runs the assistant's tools. Tools that only look run right away. The rest
//! become a card first, and run only from what the player approved on it.

use super::chat::{Card, Item};
use super::privacy::Privacy;
use super::setup::{self, Handles, Proposal};
use super::tools;
use crate::ctx::{ActiveGame, Ctx};
use hearth_assistant::can_dispatch;
use hearth_core::ModId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// What saying yes to a card does. It's worked out before the player sees the
/// card, so nothing the model says later can change what they agreed to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    SetModEnabled {
        mod_id: ModId,
        enabled: bool,
    },
    MoveMod {
        mod_id: ModId,
        from: usize,
        to: usize,
        /// How long the list was when the player saw the positions.
        count: usize,
    },
    SortPlugins,
    HealthFix {
        issue: String,
        fix: Value,
    },
    ChooseGameFolder {
        name: String,
    },
    ChooseModFile,
    SaveSetup(Box<Proposal>),
}

/// Everything a tool may use while the model works on one answer.
#[derive(Clone)]
pub(super) struct Host {
    pub ctx: Ctx,
    /// The game that's open in Hearth, if there is one.
    pub active: Option<ActiveGame>,
    pub privacy: Arc<Privacy>,
    pub handles: Arc<Mutex<Handles>>,
    /// Where the mods this chat looks into are unpacked.
    pub samples: PathBuf,
    /// Set when the player presses Stop.
    pub cancelled: Arc<AtomicBool>,
}

impl Host {
    /// Runs a tool that only looks.
    pub async fn read(&self, name: &str, input: Value) -> Result<Value, String> {
        if !can_dispatch(name, &input, false) {
            return Err("That needs the player's approval first.".into());
        }
        let input = self.privacy.restore(input);
        let text = |key: &str| input[key].as_str().unwrap_or_default().to_owned();
        let result = match name {
            "get_setup" => tools::get_setup(self),
            "list_mods" => tools::list_mods(self, &text("name")),
            "mod_details" => tools::mod_details(self, input["mod_id"].as_i64().unwrap_or_default()).await,
            "list_plugins" => tools::list_plugins(self).await,
            "list_health" => tools::list_health(self),
            "recent_logs" => tools::recent_logs(self).await,
            "find_games" => setup::find_games(self, text("name")).await,
            "look_in_game_folder" => setup::look_in_game_folder(self, text("game"), text("folder")).await,
            "look_in_mod_file" => setup::look_in_mod_file(self, text("mod")).await,
            "read_mod_text" => setup::read_mod_text(self, text("mod"), text("file")).await,
            _ => Err("That tool isn't available.".into()),
        };
        self.hide_personal(result)
    }

    /// Checks a change the model wants, and describes it for the player.
    /// An error goes back to the model without bothering anyone.
    pub async fn prepare(&self, name: &str, input: Value) -> Result<(Card, Action), String> {
        if !can_dispatch(name, &input, true) {
            return Err("That tool isn't available.".into());
        }
        let input = self.privacy.restore(input);
        let mod_id = input["mod_id"].as_i64().unwrap_or_default();
        let text = |key: &str| input[key].as_str().unwrap_or_default();
        let prepared = match name {
            "set_mod_enabled" => tools::ask_set_enabled(self, mod_id, input["enabled"].as_bool().unwrap_or_default()),
            "move_mod_priority" => tools::ask_move(self, mod_id, input["priority"].as_u64().unwrap_or_default()),
            "sort_plugins" => tools::ask_sort(self),
            "apply_health_fix" => tools::ask_fix(self, text("issue_id")),
            "choose_game_folder" => Ok(setup::ask_for_folder(text("name"))),
            "choose_mod_file" => Ok(setup::ask_for_mod(text("why"))),
            "propose_game_setup" => setup::propose(self, input).await,
            _ => Err("That tool isn't available.".into()),
        };
        prepared.map_err(|problem| self.privacy.text(&problem))
    }

    /// Does what the player just said yes to. `picked` is the file or folder
    /// they chose for it. Can also return something to show in the chat.
    pub async fn carry_out(&self, action: Action, picked: Option<PathBuf>) -> (Result<Value, String>, Option<Item>) {
        let picked = picked.ok_or_else(|| "The player didn't choose anything.".to_owned());
        let mut show = None;
        let result = match action {
            Action::SetModEnabled { mod_id, enabled } => tools::set_enabled(self, mod_id, enabled).await,
            Action::MoveMod { mod_id, from, to, count } => tools::move_mod(self, mod_id, from, to, count).await,
            Action::SortPlugins => tools::sort(self).await,
            Action::HealthFix { issue, fix } => tools::fix(self, issue, fix).await,
            Action::ChooseGameFolder { name } => match picked {
                Ok(folder) => setup::chosen_folder(self, name, folder).await,
                Err(nothing) => Err(nothing),
            },
            Action::ChooseModFile => picked.and_then(|file| setup::chosen_mod(self, file)),
            Action::SaveSetup(proposal) => setup::save(self, *proposal).await.map(|(result, game)| {
                show = Some(game);
                result
            }),
        };
        (self.hide_personal(result), show)
    }

    fn hide_personal(&self, result: Result<Value, String>) -> Result<Value, String> {
        match result {
            Ok(value) => Ok(self.privacy.value(value)),
            Err(problem) => Err(self.privacy.text(&problem)),
        }
    }
}

/// As many items as fit in `budget` bytes of JSON, and how many didn't. The
/// model gets a complete, shorter list instead of one cut off in the middle.
pub(super) fn fit(items: impl IntoIterator<Item = Value>, budget: usize) -> (Vec<Value>, usize) {
    let (mut used, mut left_out) = (0, 0);
    let mut kept = Vec::new();
    for item in items {
        used += item.to_string().len() + 1;
        if used > budget {
            left_out += 1;
        } else {
            kept.push(item);
        }
    }
    (kept, left_out)
}

/// The start of a long text, marked as cut.
pub(super) fn shorten(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn long_lists_end_between_items() {
        let items = || (0..100).map(|number| json!({ "id": number }));
        let (kept, left_out) = fit(items(), 100);
        assert_eq!((kept.len() + left_out, kept.last()), (100, Some(&json!({ "id": kept.len() - 1 }))));
        assert!(json!(kept).to_string().len() <= 101, "{}", json!(kept));
        assert_eq!(fit(items(), 10_000).1, 0);
    }

    #[test]
    fn long_text_ends_between_characters() {
        assert_eq!(shorten("één", 3), "één");
        assert_eq!(shorten("één twee", 3), "één…");
        assert_eq!(shorten("", 3), "");
    }

    #[test]
    fn an_approved_action_is_saved_exactly() {
        for action in [
            Action::SetModEnabled { mod_id: 4, enabled: false },
            Action::MoveMod { mod_id: 4, from: 1, to: 3, count: 9 },
            Action::SortPlugins,
            Action::HealthFix { issue: "missing-master".into(), fix: json!({ "EnableMod": { "mod_id": 4 } }) },
            Action::ChooseGameFolder { name: "Example Quest".into() },
            Action::ChooseModFile,
        ] {
            let saved = serde_json::to_string(&action).unwrap();
            assert_eq!(serde_json::from_str::<Action>(&saved).unwrap(), action, "{saved}");
        }
    }
}
