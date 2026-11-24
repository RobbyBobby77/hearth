//! Tool definitions sent to Claude. The list is sorted by name and contains
//! no per-user data, so it stays byte-stable across turns.

use serde_json::{Value, json};
use std::sync::LazyLock;

pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    /// When true, Hearth asks the user before the tool runs.
    pub confirm: bool,
    schema: Value,
}

impl ToolSpec {
    pub fn schema(&self) -> &Value {
        &self.schema
    }

    pub fn to_api(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "input_schema": self.schema,
            "strict": true,
            "eager_input_streaming": true,
        })
    }
}

pub fn tools() -> &'static [ToolSpec] {
    TOOLS.as_slice()
}

pub fn find_tool(name: &str) -> Option<&'static ToolSpec> {
    tools().iter().find(|tool| tool.name == name)
}

/// Short past-tense label for a chip in the chat.
pub fn tool_label(name: &str) -> &'static str {
    match name {
        "apply_health_fix" => "Applied a health fix",
        "get_setup" => "Checked the game",
        "install_nexus_file" => "Started a Nexus install",
        "list_health" => "Checked health",
        "list_mods" => "Looked at your mods",
        "list_plugins" => "Checked the load order",
        "mod_details" => "Opened a mod",
        "move_mod_priority" => "Moved a mod",
        "nexus_mod" => "Looked up a Nexus mod",
        "nexus_search" => "Searched Nexus Mods",
        "recent_logs" => "Read recent warnings",
        "set_mod_enabled" => "Enabled or disabled a mod",
        "sort_plugins" => "Sorted plugins",
        _ => "Used a tool",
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

fn empty() -> Value {
    object(json!({}), &[])
}

static TOOLS: LazyLock<Vec<ToolSpec>> = LazyLock::new(|| {
    let mut tools = vec![
        ToolSpec {
            name: "apply_health_fix",
            confirm: true,
            description: "Apply the one-click fix Hearth already offers for a health issue. \
                Pass the issue id from list_health. The user must confirm. \
                Does nothing if that issue has no fix.",
            schema: object(
                json!({ "issue_id": { "type": "string", "minLength": 1 } }),
                &["issue_id"],
            ),
        },
        ToolSpec {
            name: "get_setup",
            confirm: false,
            description: "Read the active game, profile, install store, script extender, \
                and how many mods and health issues are open. No file paths.",
            schema: empty(),
        },
        ToolSpec {
            name: "install_nexus_file",
            confirm: true,
            description: "Download one Nexus Mods file and install it through Hearth, \
                including the installer wizard when the mod has one. \
                mod_id and file_id must come from nexus_search or nexus_mod. \
                name and version are shown on the confirmation card. \
                version may be an empty string. The user must confirm.",
            schema: object(
                json!({
                    "mod_id": { "type": "integer", "minimum": 1 },
                    "file_id": { "type": "integer", "minimum": 1 },
                    "name": { "type": "string", "minLength": 1 },
                    "version": { "type": "string" }
                }),
                &["mod_id", "file_id", "name", "version"],
            ),
        },
        ToolSpec {
            name: "list_health",
            confirm: false,
            description: "List current health issues: id, severity, title, detail, \
                the related mod id, plugin name, and whether a fix is available.",
            schema: empty(),
        },
        ToolSpec {
            name: "list_mods",
            confirm: false,
            description: "List installed mods for the active profile: id, name, version, \
                enabled, priority, overwrite counts, and the names of mods they conflict with. \
                Higher priority wins a file conflict.",
            schema: empty(),
        },
        ToolSpec {
            name: "list_plugins",
            confirm: false,
            description: "List the plugin load order: name, active, masters, missing masters, \
                and load index. Empty when this game has no plugin list.",
            schema: empty(),
        },
        ToolSpec {
            name: "mod_details",
            confirm: false,
            description: "Read one installed mod by its Hearth id, including a capped file list \
                and the mods it conflicts with.",
            schema: object(
                json!({ "mod_id": { "type": "integer", "minimum": 1 } }),
                &["mod_id"],
            ),
        },
        ToolSpec {
            name: "move_mod_priority",
            confirm: true,
            description: "Move one installed mod to a new priority index. \
                0 is the lowest priority (loses file conflicts). \
                The last index is the highest and wins. The user must confirm. Redeploys.",
            schema: object(
                json!({
                    "mod_id": { "type": "integer", "minimum": 1 },
                    "priority": { "type": "integer", "minimum": 0 }
                }),
                &["mod_id", "priority"],
            ),
        },
        ToolSpec {
            name: "nexus_mod",
            confirm: false,
            description: "Read a Nexus Mods page for the active game: summary, version, author, \
                and a capped file list with file ids. Use a file id with install_nexus_file. \
                Requires the user's Nexus connection.",
            schema: object(
                json!({ "mod_id": { "type": "integer", "minimum": 1 } }),
                &["mod_id"],
            ),
        },
        ToolSpec {
            name: "nexus_search",
            confirm: false,
            description: "Search Nexus Mods for the active game. Returns mod id, name, author, \
                version, and a short summary. limit is from 1 to 15. \
                Requires the user's Nexus connection.",
            schema: object(
                json!({
                    "query": { "type": "string", "minLength": 1 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 15 }
                }),
                &["query", "limit"],
            ),
        },
        ToolSpec {
            name: "recent_logs",
            confirm: false,
            description: "Read the newest Hearth warnings and errors. Personal folders are \
                already replaced. Capped. There is nothing older than the current log file.",
            schema: empty(),
        },
        ToolSpec {
            name: "set_mod_enabled",
            confirm: true,
            description: "Enable or disable one installed mod in the active profile, then redeploy. \
                The user must confirm. This does not delete the mod.",
            schema: object(
                json!({
                    "mod_id": { "type": "integer", "minimum": 1 },
                    "enabled": { "type": "boolean" }
                }),
                &["mod_id", "enabled"],
            ),
        },
        ToolSpec {
            name: "sort_plugins",
            confirm: true,
            description: "Sort the plugin load order with LOOT, using a masterlist when one is \
                available. The user must confirm. Does not delete plugins or mods.",
            schema: empty(),
        },
    ];
    tools.sort_by(|a, b| a.name.cmp(b.name));
    tools
});
