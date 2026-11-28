//! Hogwarts Legacy pak folder prefixes and UE4SS `Mods.txt`.
//!
//! Unreal loads `Phoenix/Content/Paks/~mods` by folder name. Vortex makes a
//! later mod win by prefixing each folder (`AAA-`, `AAB-`, …). The game does
//! not read a Hearth order file for paks. Lua mods are a different list:
//! `Phoenix/Binaries/Win64/Mods/Mods.txt`, where `Keybinds` stays last.
//!
//! Prefix algorithm: Vortex `MakePrefixFromIndex` in
//! <https://github.com/Nexus-Mods/game-hogwartslegacy/blob/main/src/modtypes/hogwarts-PAK-modtype.ts>
//! (tree `04534a37`). Index 0 is `AAA`, 1 is `AAB`, 25 is `ABA`.

use std::collections::HashSet;

/// Path segment the installer uses when the archive has no folder name.
/// The app replaces it with the mod's name before staging.
pub const MOD_PLACEHOLDER: &str = "__hearth_mod__";

const RESERVED: &[&str] = &[
    "mods", "logicmods", "paks", "content", "phoenix", "binaries", "win64", "ue4ss", "movies",
];

pub fn is_reserved(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "~mods" || RESERVED.iter().any(|item| *item == lower)
}

/// Lowercase letters, digits, hyphen, and underscore. Empty when the name is
/// reserved or nothing usable remains. Repeated separators collapse.
pub fn sanitize_mod_id(raw: &str) -> String {
    let mut out = String::new();
    let mut sep = false;
    for ch in raw.chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            sep = false;
            out.push(ch);
        } else if ch == '-' || ch == '_' {
            if out.is_empty() || sep {
                continue;
            }
            out.push(ch);
            sep = true;
        } else if !out.is_empty() && !sep {
            out.push('-');
            sep = true;
        }
        if out.len() == 64 {
            break;
        }
    }
    while out.ends_with('-') || out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() || is_reserved(&out) { String::new() } else { out }
}

/// Vortex `MakePrefixFromIndex`. The result is at least three letters.
pub fn prefix_from_index(index: usize) -> String {
    let mut rest = index;
    let mut chars = Vec::new();
    while rest > 0 {
        let digit = (rest % 25) as u8;
        chars.push(char::from(b'A' + digit));
        rest /= 25;
    }
    chars.reverse();
    let mut text: String = chars.into_iter().collect();
    while text.len() < 3 {
        text.insert(0, 'A');
    }
    text
}

/// `present` is the default order, low priority first, so the last id wins.
/// Listed ids keep that order when they are still present. Present ids that
/// are not listed yet are appended, so a newly installed mod wins until the
/// player moves it. An empty saved list returns `present` unchanged.
pub fn resolve_order(explicit: &[String], present: &[String]) -> Vec<String> {
    if explicit.is_empty() {
        return dedup(present);
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for id in explicit {
        if let Some(found) = present.iter().find(|item| item.eq_ignore_ascii_case(id))
            && seen.insert(found.to_ascii_lowercase())
        {
            out.push(found.clone());
        }
    }
    for id in present {
        if seen.insert(id.to_ascii_lowercase()) {
            out.push(id.clone());
        }
    }
    out
}

fn dedup(ids: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for id in ids {
        if seen.insert(id.to_ascii_lowercase()) {
            out.push(id.clone());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModsTxtLine {
    pub name: String,
    pub enabled: bool,
}

/// `Name : 1` lines. Comments (`;`) and blank lines are ignored.
pub fn parse_mods_txt(text: &str) -> Vec<ModsTxtLine> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') {
            continue;
        }
        let Some((name, rest)) = trimmed.split_once(':') else { continue };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        lines.push(ModsTxtLine {
            name: name.to_string(),
            enabled: rest.trim().starts_with('1'),
        });
    }
    lines
}

/// Merge a shipped `Mods.txt` with Hearth's lua folders.
///
/// `managed` is every Hearth lua folder, including disabled ones, so a
/// disabled mod's line is removed. `enabled` is the dragged order. Unknown
/// lines stay, including `Shared` when the framework shipped it. Hearth does
/// not add `Shared` itself. `Keybinds` is forced last.
pub fn mods_txt(existing: &[ModsTxtLine], managed: &[String], enabled: &[String]) -> String {
    let managed_set: HashSet<String> = managed.iter().map(|id| id.to_ascii_lowercase()).collect();
    let mut preserved = Vec::new();
    let mut seen = HashSet::new();
    let mut keybinds: Option<ModsTxtLine> = None;
    for line in existing {
        if line.name.eq_ignore_ascii_case("Keybinds") {
            keybinds = Some(line.clone());
            continue;
        }
        if managed_set.contains(&line.name.to_ascii_lowercase()) {
            continue;
        }
        if seen.insert(line.name.to_ascii_lowercase()) {
            preserved.push(line.clone());
        }
    }
    for id in enabled {
        if id.eq_ignore_ascii_case("Shared") || id.eq_ignore_ascii_case("Keybinds") {
            continue;
        }
        if seen.insert(id.to_ascii_lowercase()) {
            preserved.push(ModsTxtLine { name: id.clone(), enabled: true });
        }
    }
    if enabled.iter().any(|id| id.eq_ignore_ascii_case("Keybinds")) {
        keybinds = Some(ModsTxtLine { name: "Keybinds".into(), enabled: true });
    }
    let mut text = String::from("; Lua mods load order generated by Hearth\r\n");
    text.push_str("; Pak mods use ~mods folder prefixes. This file does not decide which pak wins.\r\n");
    if keybinds.is_some() {
        text.push_str("; Built-in keybinds, do not move up!\r\n");
    }
    for line in preserved {
        push_line(&mut text, &line);
    }
    if let Some(line) = keybinds {
        push_line(&mut text, &line);
    }
    text
}

fn push_line(text: &mut String, line: &ModsTxtLine) {
    let flag = if line.enabled { "1" } else { "0" };
    text.push_str(&line.name);
    text.push_str(" : ");
    text.push_str(flag);
    text.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_matches_vortex() {
        assert_eq!(prefix_from_index(0), "AAA");
        assert_eq!(prefix_from_index(1), "AAB");
        assert_eq!(prefix_from_index(25), "ABA");
    }

    #[test]
    fn sanitize_rejects_engine_folders() {
        assert_eq!(sanitize_mod_id("Lanterns"), "lanterns");
        assert_eq!(sanitize_mod_id("My Mod"), "my-mod");
        assert_eq!(sanitize_mod_id("mods"), "");
        assert_eq!(sanitize_mod_id("~mods"), "");
        assert_eq!(sanitize_mod_id("Phoenix"), "");
        assert_eq!(sanitize_mod_id("LogicMods"), "");
    }

    #[test]
    fn resolve_appends_new_ids_so_they_win() {
        let present = vec!["lanterns".into(), "robes".into()];
        assert_eq!(resolve_order(&[], &present), present);
        let explicit = vec!["robes".into(), "lanterns".into()];
        assert_eq!(resolve_order(&explicit, &present), explicit);
        let present = vec!["lanterns".into(), "robes".into(), "Spells".into()];
        assert_eq!(
            resolve_order(&explicit, &present),
            vec!["robes".to_string(), "lanterns".into(), "Spells".into()]
        );
    }

    #[test]
    fn mods_txt_keeps_builtins_and_drops_disabled_hearth_ids() {
        let existing = parse_mods_txt(
            "CheatManagerEnablerMod : 1\r\nKeybinds : 1\r\nShared : 1\r\nOldSpell : 1\r\n",
        );
        let text = mods_txt(
            &existing,
            &["OldSpell".into(), "Spells".into()],
            &["Spells".into()],
        );
        assert!(text.contains("CheatManagerEnablerMod : 1"));
        assert!(text.contains("Shared : 1"));
        assert!(text.contains("Spells : 1"));
        assert!(!text.lines().any(|line| line.starts_with("OldSpell")));
        let body: Vec<_> = text
            .lines()
            .filter(|line| {
                let line = line.trim();
                !line.is_empty() && !line.starts_with(';')
            })
            .collect();
        assert!(body.last().unwrap().starts_with("Keybinds"));
        assert!(text.contains("does not decide which pak wins"));
    }

    #[test]
    fn shared_is_not_added_as_a_user_mod() {
        let text = mods_txt(&[], &["Shared".into(), "Spells".into()], &["Shared".into(), "Spells".into()]);
        assert!(!text.to_ascii_lowercase().contains("shared"));
        assert!(text.contains("Spells : 1"));
        assert!(!text.contains("keybinds"));
    }
}
