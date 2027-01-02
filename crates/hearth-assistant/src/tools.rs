//! What the assistant can do. The list is sorted by name and holds nothing
//! about the player, so it stays byte-stable from one request to the next.

use crate::skills::{self, skills};
use serde_json::{Value, json};
use std::sync::LazyLock;

pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    /// When true, Hearth asks the player before the tool runs.
    pub confirm: bool,
    schema: Value,
}

impl ToolSpec {
    pub fn schema(&self) -> &Value {
        &self.schema
    }
}

pub fn tools() -> &'static [ToolSpec] {
    TOOLS.as_slice()
}

pub fn find_tool(name: &str) -> Option<&'static ToolSpec> {
    tools().iter().find(|tool| tool.name == name)
}

/// What a tool did, in a few words for the chat.
pub fn tool_label(name: &str, input: &Value) -> &'static str {
    match name {
        "apply_health_fix" => "Applied a health fix",
        "choose_game_folder" => "Asked for the game folder",
        "choose_mod_file" => "Asked for a mod file",
        "find_games" => "Looked for the game",
        "get_setup" => "Checked the game",
        "list_health" => "Checked health",
        "list_mods" => "Looked at your mods",
        "list_plugins" => "Checked the load order",
        "look_in_game_folder" => "Looked in the game folder",
        "look_in_mod_file" => "Looked inside the mod",
        "mod_details" => "Opened a mod",
        "move_mod_priority" => "Moved a mod",
        "propose_game_setup" => "Suggested a game setup",
        "read_mod_text" => "Read the mod's instructions",
        "read_skill" => input["name"].as_str().and_then(skills::find_skill).map_or("Read a guide", |skill| skill.label),
        "recent_logs" => "Read recent warnings",
        "set_mod_enabled" => "Enabled or disabled a mod",
        "sort_plugins" => "Sorted plugins",
        _ => "Used a tool",
    }
}

/// Reads the arguments a model wrote. `None` when they aren't usable JSON.
pub(crate) fn parse_input(arguments: &str) -> Option<Value> {
    if arguments.trim().is_empty() {
        return Some(json!({}));
    }
    match serde_json::from_str(arguments).ok()? {
        // Small models sometimes send null, or wrap the object in a string.
        Value::Null => Some(json!({})),
        Value::String(inner) => serde_json::from_str(&inner).ok(),
        value => Some(value),
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn nothing() -> Value {
    object(json!({}), &[])
}

fn text(max: u32, description: &str) -> Value {
    json!({ "type": "string", "minLength": 1, "maxLength": max, "description": description })
}

fn mod_id() -> Value {
    json!({ "type": "integer", "minimum": 1, "description": "The mod's id from list_mods." })
}

fn read(name: &'static str, description: &'static str, schema: Value) -> ToolSpec {
    ToolSpec { name, description, confirm: false, schema }
}

fn ask_first(name: &'static str, description: &'static str, schema: Value) -> ToolSpec {
    ToolSpec { name, description, confirm: true, schema }
}

static TOOLS: LazyLock<Vec<ToolSpec>> = LazyLock::new(|| {
    let skill_names: Vec<&str> = skills().iter().map(|skill| skill.name).collect();
    let mut tools = vec![
        read(
            "read_skill",
            "Open one of Firefellow's guides. Do this before helping with anything a guide covers, then follow it.",
            object(json!({ "name": { "type": "string", "enum": skill_names } }), &["name"]),
        ),
        // The game open in Hearth.
        read(
            "get_setup",
            "Read which game and profile are open in Firefellow, the store it came from, its script extender, \
             and how many mods and health warnings there are.",
            nothing(),
        ),
        read(
            "list_mods",
            "List the installed mods for the open profile: id, name, version, enabled, priority, how many files \
             each one overwrites, and the mods it conflicts with. A higher priority wins a file conflict. \
             A long list is cut short, so pass name to look for one mod.",
            object(json!({ "name": text(120, "Only mods with this in their name.") }), &[]),
        ),
        read(
            "mod_details",
            "Read one installed mod: its files (capped) and the mods it conflicts with.",
            object(json!({ "mod_id": mod_id() }), &["mod_id"]),
        ),
        read(
            "list_plugins",
            "List the plugin load order: name, active, masters, missing masters, and load index. \
             Empty when the game has no plugin list.",
            nothing(),
        ),
        read(
            "list_health",
            "List current health warnings: id, severity, title, detail, the related mod or plugin, \
             and whether Firefellow has a fix for it.",
            nothing(),
        ),
        read(
            "recent_logs",
            "Read Firefellow's newest warnings and errors. Personal folders are already hidden.",
            nothing(),
        ),
        ask_first(
            "set_mod_enabled",
            "Turn one installed mod on or off in the open profile, then redeploy. This doesn't delete the mod.",
            object(json!({ "mod_id": mod_id(), "enabled": { "type": "boolean" } }), &["mod_id", "enabled"]),
        ),
        ask_first(
            "move_mod_priority",
            "Move one installed mod to a new place in the priority order, then redeploy. 0 is the lowest \
             (it loses file conflicts). The last index is the highest and wins.",
            object(
                json!({ "mod_id": mod_id(), "priority": { "type": "integer", "minimum": 0 } }),
                &["mod_id", "priority"],
            ),
        ),
        ask_first(
            "sort_plugins",
            "Sort the plugin load order with LOOT. Doesn't remove plugins or mods.",
            nothing(),
        ),
        ask_first(
            "apply_health_fix",
            "Apply the fix Firefellow already offers for a health warning. Does nothing if that warning has no fix.",
            object(json!({ "issue_id": text(400, "The warning's id from list_health.") }), &["issue_id"]),
        ),
        // Games Hearth doesn't know yet.
        read(
            "find_games",
            "Look for an installed game by name in Steam, GOG, Epic Games and Xbox. Returns a game handle for \
             the other tools, and whether Firefellow already supports the game.",
            object(json!({ "name": text(120, "The game's name, or part of it.") }), &["name"]),
        ),
        ask_first(
            "choose_game_folder",
            "Ask the player to point to a game's folder. Use this when find_games doesn't list the game. \
             Returns a game handle.",
            object(json!({ "name": text(80, "The game's name.") }), &["name"]),
        ),
        read(
            "look_in_game_folder",
            "List one folder of a game. Leave out folder to get the top folder plus what Firefellow recognized: \
             the engine, programs, mod loaders, folders that already hold mods, and anti-cheat.",
            object(
                json!({
                    "game": text(40, "A game handle such as game-1, or \"open\" for the game open in Firefellow."),
                    "folder": text(400, "A folder inside the game, such as Game/Content/Paks."),
                }),
                &["game"],
            ),
        ),
        ask_first(
            "choose_mod_file",
            "Ask the player to pick a mod they've already downloaded (zip, 7z or rar). Nothing gets installed. \
             Returns a mod handle.",
            object(json!({ "why": text(200, "One short sentence for the player on which file to pick.") }), &["why"]),
        ),
        read(
            "look_in_mod_file",
            "List what's inside a mod the player picked: its files (capped), its text files, and what Firefellow \
             recognized in it.",
            object(json!({ "mod": text(40, "A mod handle such as mod-1.") }), &["mod"]),
        ),
        read(
            "read_mod_text",
            "Read one text file inside a mod the player picked, such as its README. Capped.",
            object(
                json!({
                    "mod": text(40, "A mod handle such as mod-1."),
                    "file": text(400, "The file's path from look_in_mod_file."),
                }),
                &["mod", "file"],
            ),
        ),
        ask_first(
            "propose_game_setup",
            "Suggest how Firefellow should install mods for a game it doesn't support. Firefellow checks the suggestion \
             first and tells you what's wrong with it. If it passes, the player sees it and decides. \
             Read the game-setup skill before using this.",
            object(
                json!({
                    "game": text(40, "A game handle such as game-1."),
                    "name": text(80, "The game's full name, as the player would write it."),
                    "program": text(400, "The game's main .exe, as a path inside the game folder."),
                    "layout": {
                        "type": "string",
                        "enum": ["mods_folder", "game_folders", "bepinex", "melonloader", "unreal_pak"],
                        "description": "Where this game's mods go. The game-setup skill explains each one.",
                    },
                    "mods_folder": text(400, "For mods_folder and unreal_pak: the folder mods go in, inside the game folder."),
                    "folders": {
                        "type": "array",
                        "maxItems": 20,
                        "items": { "type": "string", "minLength": 1, "maxLength": 120 },
                        "description": "For game_folders: names of the game's top folders that mods add files to.",
                    },
                    "nexus_domain": text(80, "The game's name in its Nexus Mods address, such as skyrimspecialedition. Leave it out if you aren't sure."),
                    "mod": text(40, "A mod handle to try the setup on."),
                    "why": text(300, "One or two plain sentences for the player on what you saw that led to this."),
                }),
                &["game", "name", "program", "layout", "why"],
            ),
        ),
    ];
    tools.sort_by_key(|tool| tool.name);
    tools
});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::validate;

    #[test]
    fn the_list_is_sorted_and_every_tool_has_a_label() {
        let names: Vec<_> = tools().iter().map(|tool| tool.name).collect();
        assert!(names.is_sorted(), "{names:?}");
        for tool in tools() {
            assert_ne!(tool_label(tool.name, &json!({})), "Used a tool", "{}", tool.name);
            assert!(tool.description.ends_with('.'), "{}", tool.name);
        }
        assert_eq!(tool_label("read_skill", &json!({ "name": "game-setup" })), "Read the game setup guide");
        assert_eq!(tool_label("something_new", &json!({})), "Used a tool");
    }

    #[test]
    fn everything_that_changes_something_asks_first() {
        let asking: Vec<_> = tools().iter().filter(|tool| tool.confirm).map(|tool| tool.name).collect();
        assert_eq!(
            asking,
            [
                "apply_health_fix",
                "choose_game_folder",
                "choose_mod_file",
                "move_mod_priority",
                "propose_game_setup",
                "set_mod_enabled",
                "sort_plugins",
            ]
        );
    }

    #[test]
    fn no_tool_can_run_a_program_touch_saves_or_delete_things() {
        for tool in tools() {
            for word in ["run_", "execute", "delete", "remove", "write", "save", "shell", "command"] {
                assert!(!tool.name.contains(word), "{}", tool.name);
            }
        }
    }

    #[test]
    fn a_setup_suggestion_is_checked_against_its_shape() {
        let schema = find_tool("propose_game_setup").unwrap().schema();
        let good = json!({ "game": "game-1", "name": "Example Quest", "program": "Example.exe", "layout": "bepinex", "why": "It has BepInEx." });
        assert_eq!(validate(schema, &good), Ok(()));
        let mut bad = good.clone();
        bad["layout"] = json!("wherever");
        assert!(validate(schema, &bad).unwrap_err().contains("bepinex"));
        let mut bad = good.clone();
        bad["command"] = json!("format");
        assert!(validate(schema, &bad).is_err());
        let mut bad = good;
        bad["folders"] = json!(["Mods", 4]);
        assert!(validate(schema, &bad).is_err());
    }

    #[test]
    fn arguments_from_small_models_are_read_generously() {
        assert_eq!(parse_input(""), Some(json!({})));
        assert_eq!(parse_input(" null "), Some(json!({})));
        assert_eq!(parse_input(r#""{\"mod_id\":4}""#), Some(json!({ "mod_id": 4 })));
        assert_eq!(parse_input(r#"{"mod_id":4}"#), Some(json!({ "mod_id": 4 })));
        assert_eq!(parse_input(r#"{"mod_id":"#), None);
    }
}
