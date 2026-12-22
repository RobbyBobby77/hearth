//! What may leave this PC. Everything a tool returns and everything the
//! player types goes through here before an AI service gets it.

use crate::ctx::lock;
use crate::redact::{Identity, redact, redact_names};
use hearth_assistant::redact_paths;
use regex::{Captures, Regex};
use serde_json::Value;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

pub(super) struct Privacy {
    identity: Identity,
    /// Folders to hide wherever they turn up.
    folders: Mutex<Vec<String>>,
}

impl Privacy {
    pub fn new(identity: Identity) -> Self {
        let home = ["USERPROFILE", "HOME"].into_iter().filter_map(|name| std::env::var(name).ok()).collect();
        Self { identity, folders: Mutex::new(home) }
    }

    /// Hides a folder from now on, such as the one a game is in.
    pub fn hide(&self, folder: &Path) {
        let folder = folder.display().to_string();
        let mut folders = lock(&self.folders);
        // A drive on its own says nothing about anyone.
        if folder.len() > 3 && !folders.contains(&folder) {
            folders.push(folder);
        }
    }

    /// Free text: what the player typed, log lines, a mod's own notes.
    pub fn text(&self, text: &str) -> String {
        let text = redact_paths(&nexus_links(text), &lock(&self.folders));
        redact(&text, &self.identity)
    }

    fn names(&self, text: &str) -> String {
        redact_names(&redact_paths(text, &lock(&self.folders)), &self.identity)
    }

    /// Everything a tool returns. Free text inside it needs [`Self::text`]
    /// first: this only hides what's personal in names.
    pub fn value(&self, value: Value) -> Value {
        map_text(value, &|text| self.names(text))
    }

    /// Puts back the names that were hidden from the model. A game folder can
    /// be called the same as the account, and its path has to work.
    pub fn restore(&self, value: Value) -> Value {
        let hidden = [("<user>", self.identity.user_name.trim()), ("<pc>", self.identity.computer_name.trim())];
        map_text(value, &|text| {
            hidden
                .iter()
                .filter(|(_, name)| !name.is_empty())
                .fold(text.to_owned(), |text, (hidden, name)| text.replace(hidden, name))
        })
    }
}

fn map_text(value: Value, change: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(text) => Value::String(change(&text)),
        Value::Array(items) => items.into_iter().map(|item| map_text(item, change)).collect(),
        Value::Object(map) => map.into_iter().map(|(key, item)| (key, map_text(item, change))).collect(),
        other => other,
    }
}

/// A link to a game or a mod on Nexus Mods says which game it's about. The
/// other rules would hide that along with the rest of the address.
fn nexus_links(text: &str) -> String {
    static LINK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\bhttps?://(?:www\.|next\.)?nexusmods\.com/(games/)?([a-z0-9]+)(/mods/\d+)?(?:[/?#][^\s<>"']*)?"#)
            .unwrap()
    });
    LINK.replace_all(text, |found: &Captures<'_>| {
        let part = |index| found.get(index).map_or("", |part| part.as_str());
        if part(1).is_empty() && part(3).is_empty() {
            // Not about a game. It could be the player's own profile.
            return found[0].to_owned();
        }
        format!("nexusmods.com/games/{}{}", part(2), part(3))
    })
    .into_owned()
}

#[cfg(test)]
pub(super) fn casey() -> Identity {
    Identity {
        user_name: "Casey Quinn".into(),
        profile_path: r"C:\Users\Casey Quinn".into(),
        personal_paths: Vec::new(),
        computer_name: "RYZEN-BOX".into(),
        secrets: vec!["sk-fixture-0123456789".into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn free_text_loses_everything_personal() {
        let privacy = Privacy::new(casey());
        privacy.hide(Path::new(r"D:\Games\Example Quest"));
        let text = privacy.text(
            "It crashes on RYZEN-BOX, log in C:\\Users\\Casey Quinn\\log.txt and D:/Games/Example Quest/Data. \
             Mail casey@example.com, key sk-fixture-0123456789, see https://example.com/private/path",
        );
        for gone in ["RYZEN", "Casey", "casey", "Example Quest", "sk-fixture", "private/path"] {
            assert!(!text.contains(gone), "{gone}: {text}");
        }
        assert!(text.contains("<user>/Data"), "{text}");
    }

    #[test]
    fn nexus_links_keep_the_game_and_the_mod() {
        let privacy = Privacy::new(casey());
        assert_eq!(
            privacy.text("Help with https://www.nexusmods.com/examplequest/mods/12?tab=files&key=abc please"),
            "Help with nexusmods.com/games/examplequest/mods/12 please"
        );
        assert_eq!(privacy.text("(https://www.nexusmods.com/games/examplequest)."), "(nexusmods.com/games/examplequest).");
        // A player's own page isn't about a game.
        assert!(!privacy.text("https://www.nexusmods.com/users/1234567").contains("1234567"));
        assert!(!privacy.text("https://www.nexusmods.com/profile/somebody").contains("somebody"));
    }

    #[test]
    fn ordinary_names_survive_and_personal_ones_do_not() {
        let privacy = Privacy::new(casey());
        let long = "zzz_BetterLanterns_HighResolution_Textures_4K_P.pak";
        let value = privacy.value(json!({
            "mods": [{ "id": 4, "name": "Torch Bearer Overhaul" }, { "name": long }],
            "path": r"C:\Users\Casey Quinn\Desktop\mod.zip",
            "folder": "Saves/Casey Quinn",
        }));
        assert_eq!(value["mods"][0], json!({ "id": 4, "name": "Torch Bearer Overhaul" }));
        assert_eq!(value["mods"][1]["name"], long);
        assert!(!value.to_string().contains("Casey"), "{value}");
    }

    #[test]
    fn a_game_folder_named_like_the_account_still_works() {
        let mut identity = casey();
        identity.user_name = "Game".into();
        let privacy = Privacy::new(identity);
        let sent = privacy.value(json!({ "folder": "Game/Content/Paks" }));
        assert_eq!(sent, json!({ "folder": "<user>/Content/Paks" }));
        assert_eq!(
            privacy.restore(json!({ "mods_folder": "<user>/Content/Paks/~mods" })),
            json!({ "mods_folder": "Game/Content/Paks/~mods" })
        );
    }
}
