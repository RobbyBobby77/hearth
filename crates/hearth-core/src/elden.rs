//! Elden Ring mod folder ids and Mod Engine 2's `config_eldenring.toml`.
//!
//! Mod Engine 2 pushes `extension.mod_loader.mods` into `hooked_file_roots`
//! in array order. `find_override_file` returns the first root that has the
//! file, so the first enabled entry wins.
//! <https://github.com/soulsmods/ModEngine2/blob/main/src/modengine/ext/mod_loader/archive_file_overrides.cpp>
//!
//! `loose_params` stays false. The shipped Elden Ring config says that loader
//! is not supported.

use std::collections::HashSet;

/// Path segment the installer uses when the archive has no folder name.
/// The app replaces it with the mod's name before staging.
pub const MOD_PLACEHOLDER: &str = "__hearth_mod__";

/// Folders Mod Engine 2 treats as game asset roots. A directory with one of
/// these names is the asset tree, not a mod id.
pub const CONTENT_DIRS: &[&str] = &[
    "action", "asset", "chr", "cutscene", "event", "expression", "facegen", "font", "map",
    "material", "menu", "movie", "msg", "mtd", "other", "param", "parts", "sce_sys", "script",
    "sfx", "shader", "sound", "sd",
];

pub fn is_content_dir(name: &str) -> bool {
    CONTENT_DIRS.iter().any(|dir| dir.eq_ignore_ascii_case(name))
}

/// Lowercase letters, digits, and underscore. Empty when nothing usable remains.
pub fn sanitize_mod_id(raw: &str) -> String {
    let mut out = String::new();
    let mut underscore = false;
    for ch in raw.chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' {
            if ch == '_' {
                if out.is_empty() || underscore {
                    continue;
                }
                underscore = true;
            } else {
                underscore = false;
            }
            out.push(ch);
            if out.len() == 64 {
                break;
            }
        } else if !out.is_empty() && !underscore {
            out.push('_');
            underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out == "mod" || out == "game" || out == "mods" || out == "modengine2" || out == "seamlesscoop" {
        String::new()
    } else {
        out
    }
}

/// `present` is the default order, winners first. `explicit` is a saved drag
/// or the current file. Listed ids keep that order. Present ids that are not
/// listed yet are inserted at the front, so a newly installed mod wins until
/// the player moves it.
pub fn resolve_order(explicit: &[String], present: &[String]) -> Vec<String> {
    let present_ids: Vec<String> = present.iter().filter_map(|id| {
        let id = sanitize_mod_id(id);
        (!id.is_empty()).then_some(id)
    }).collect();
    let present_set: HashSet<&str> = present_ids.iter().map(String::as_str).collect();
    let explicit_ids: Vec<String> = explicit.iter().filter_map(|id| {
        let id = sanitize_mod_id(id);
        present_set.contains(id.as_str()).then_some(id)
    }).collect();
    let explicit_set: HashSet<&str> = explicit_ids.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if explicit_ids.is_empty() {
        for id in &present_ids {
            push(&mut out, &mut seen, id);
        }
    } else {
        for id in &present_ids {
            if !explicit_set.contains(id.as_str()) {
                push(&mut out, &mut seen, id);
            }
        }
        for id in &explicit_ids {
            push(&mut out, &mut seen, id);
        }
    }
    out
}

fn push(out: &mut Vec<String>, seen: &mut HashSet<String>, id: &str) {
    if seen.insert(id.to_string()) {
        out.push(id.to_string());
    }
}

/// Mod Engine 2 config. `mod_ids` is winner-first. `dlls` are paths relative
/// to `Game/modengine2` (the launcher's working directory).
pub fn config_text(mod_ids: &[String], dlls: &[String]) -> String {
    let mut text = String::from(
        "# Written by Hearth. The first enabled mod wins a file conflict.\n\
         # Mod Engine 2 walks extension.mod_loader.mods in order and uses the first file that exists.\n\
         # loose_params stays off. Elden Ring does not support it.\n\
         \n\
         [modengine]\n\
         debug = false\n",
    );
    text.push_str(&toml_array("external_dlls", dlls));
    text.push_str("\n[extension.mod_loader]\nenabled = true\nloose_params = false\n");
    if mod_ids.is_empty() {
        text.push_str("mods = []\n");
    } else {
        text.push_str("mods = [\n");
        for id in mod_ids {
            let quoted = toml_string(id);
            text.push_str(&format!(
                "  {{ enabled = true, name = {quoted}, path = \"mod/{id}\" }},\n"
            ));
        }
        text.push_str("]\n");
    }
    text.push_str("\n[extension.scylla_hide]\nenabled = false\n");
    text
}

fn toml_array(key: &str, values: &[String]) -> String {
    if values.is_empty() {
        return format!("{key} = []\n");
    }
    let mut text = format!("{key} = [\n");
    for value in values {
        text.push_str(&format!("  {},\n", toml_string(value)));
    }
    text.push_str("]\n");
    text
}

fn toml_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Quoted strings in the `external_dlls` array. Empty when the key is absent.
/// A DLL the player commented out with `#` stays out.
pub fn parse_external_dlls(text: &str) -> Vec<String> {
    let text = strip_comments(text);
    let Some(body) = array_body(&text, "external_dlls") else {
        return Vec::new();
    };
    quoted_strings(body)
}

/// Folder ids from `path = "mod/<id>"`. The engine default `path = "mod"` is
/// not an id: that folder is the parent of Hearth's per-mod folders.
pub fn parse_mod_ids(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = text;
    while let Some(idx) = rest.to_ascii_lowercase().find("path") {
        rest = &rest[idx + 4..];
        let trimmed = rest.trim_start();
        if !trimmed.starts_with('=') {
            continue;
        }
        let trimmed = trimmed[1..].trim_start();
        if !trimmed.starts_with('"') {
            continue;
        }
        let trimmed = &trimmed[1..];
        let Some(end) = trimmed.find('"') else {
            break;
        };
        if let Some(id) = mod_id_from_path(&trimmed[..end]) {
            ids.push(id);
        }
        rest = &trimmed[end + 1..];
    }
    ids
}

fn mod_id_from_path(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let rest = path.strip_prefix("mod/").or_else(|| path.strip_prefix("Mod/"))?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    let id = sanitize_mod_id(rest);
    (!id.is_empty()).then_some(id)
}

fn array_body<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find(&key.to_ascii_lowercase())?;
    let after = &text[start + key.len()..];
    let open = after.find('[')?;
    let close = after[open + 1..].find(']')?;
    Some(&after[open + 1..open + 1 + close])
}

/// `text` without TOML `#` comments. A `#` inside a basic (`"`) or literal
/// (`'`) string is kept. Strings do not span lines here.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let mut quote = None;
        let mut escaped = false;
        let mut end = line.len();
        for (index, ch) in line.char_indices() {
            match quote {
                Some('"') if escaped => escaped = false,
                Some('"') if ch == '\\' => escaped = true,
                Some(open) if ch == open => quote = None,
                Some(_) => {}
                None if ch == '"' || ch == '\'' => quote = Some(ch),
                None if ch == '#' => {
                    end = index;
                    break;
                }
                None => {}
            }
        }
        out.push_str(&line[..end]);
        if end < line.len() && line.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

fn quoted_strings(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '"' {
            continue;
        }
        let mut cur = String::new();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
                continue;
            }
            if ch == '"' {
                break;
            }
            cur.push(ch);
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_mod_is_written_first_and_loose_params_stay_off() {
        let text = config_text(
            &["cleavers".into(), "merchant".into()],
            &["custom_hook.dll".into(), "../SeamlessCoop/ersc.dll".into()],
        );
        let cleavers = text.find("mod/cleavers").unwrap();
        let merchant = text.find("mod/merchant").unwrap();
        assert!(cleavers < merchant, "{text}");
        assert!(text.contains("loose_params = false"));
        assert!(!text.contains("loose_params = true"));
        assert!(text.contains("custom_hook.dll"));
        assert_eq!(text.matches("../SeamlessCoop/ersc.dll").count(), 1);
        assert_eq!(
            parse_mod_ids(&text),
            vec!["cleavers".to_string(), "merchant".to_string()]
        );
        assert_eq!(
            parse_external_dlls(&text),
            vec!["custom_hook.dll".to_string(), "../SeamlessCoop/ersc.dll".to_string()]
        );
    }

    #[test]
    fn commented_out_dlls_stay_out() {
        let text = r#"[modengine]
debug = false
# external_dlls = ["old.dll"]
external_dlls = [
  "custom_hook.dll", # keep this one
  # "disabled.dll",
  #"also_disabled.dll",
  "../Mods/hash#name.dll",
]
"#;
        assert_eq!(
            parse_external_dlls(text),
            vec!["custom_hook.dll".to_string(), "../Mods/hash#name.dll".to_string()]
        );
    }

    #[test]
    fn the_engine_default_mod_path_is_not_a_mod_id() {
        let text = "external_dlls = [\"custom_hook.dll\"]\nmods = [\n  { enabled = true, name = \"default\", path = \"mod\" }\n]\n";
        assert_eq!(parse_mod_ids(text), Vec::<String>::new());
        assert_eq!(parse_external_dlls(text), vec!["custom_hook.dll".to_string()]);
    }

    #[test]
    fn a_new_mod_is_inserted_before_a_saved_order() {
        let present = vec!["armor".into(), "cleavers".into(), "merchant".into()];
        let explicit = vec!["merchant".into(), "cleavers".into()];
        assert_eq!(
            resolve_order(&explicit, &present),
            vec!["armor".to_string(), "merchant".to_string(), "cleavers".to_string()]
        );
        assert_eq!(
            resolve_order(&[], &["cleavers".into(), "merchant".into()]),
            vec!["cleavers".to_string(), "merchant".to_string()]
        );
    }
}
