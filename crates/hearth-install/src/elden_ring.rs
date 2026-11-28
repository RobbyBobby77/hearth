//! Elden Ring install layouts.
//!
//! Mod Engine 2 loads loose files from each directory in
//! `Game/modengine2/config_eldenring.toml`. The first enabled mod that has a
//! file wins. `regulation.bin` is requested from the game root, so a loose
//! replacement belongs at the mod folder root (`mod/<id>/regulation.bin`),
//! never at `Game/regulation.bin`. `loose_params` is false and is not
//! supported for Elden Ring. Hearth does not merge `regulation.bin` and does
//! not run Smithbox.
//!
//! Seamless Co-op extracts into the `Game` folder and launches with
//! `ersc_launcher.exe`. The ini is loaded from the directory that contains
//! `SeamlessCoop/ersc.dll`, so those files stay there. When both tools are
//! installed, Mod Engine 2's `external_dlls` points at
//! `../SeamlessCoop/ersc.dll` and the Seamless files are left in place.
//!
//! Sources:
//! - Mod Engine 2 (MIT) config and archive lookup:
//!   <https://github.com/soulsmods/ModEngine2/blob/main/installer/dist/config_eldenring.toml>
//!   <https://github.com/soulsmods/ModEngine2/blob/main/src/modengine/ext/mod_loader/archive_file_overrides.cpp>
//! - Seamless Co-op (Yui, Nexus mods/510): extract into `Game` and launch
//!   `ersc_launcher.exe`. <https://www.nexusmods.com/eldenring/mods/510>
//! - Vortex extension (Senjay, not the archived Mod Engine 2 installer;
//!   package.json declares GPLv3):
//!   <https://github.com/Senjay-id/eldenring-vortex-extension>
//!
//! Hearth does not download Mod Engine 2 or Seamless Co-op, does not replace
//! `start_protected_game.exe`, and does not write the shipped
//! `config_eldenring.toml` over the file it generates. An archive that
//! contains both `dinput8.dll` (Elden Mod Loader) and `modengine2_launcher.exe`
//! is a manual pick so the two loaders are not installed together.

use crate::{Analysis, InstallError, InstallPlan, PlannedFile, paths};
use hearth_core::elden::{self, MOD_PLACEHOLDER};
use hearth_core::DeployTarget;
use std::collections::BTreeSet;
use std::path::Path;

const DOC_EXT: &[&str] = &[
    "txt", "md", "markdown", "pdf", "html", "htm", "rtf", "nfo", "url", "png", "jpg", "jpeg",
    "gif", "webp", "bmp", "bak",
];

const NATIVE_DLLS: &[&str] = &[
    "amd_ags_x64.dll",
    "bink2w64.dll",
    "eossdk-win64-shipping.dll",
    "oo2core_6_win64.dll",
    "steam_api64.dll",
];

const TOP_LEVEL_FILES: &[&str] = &[
    "regulation.bin",
    "eboot.bin",
    "eboot.elf",
    "sce_discmap.plt",
    "sce_discmap_patch.plt",
];

pub(crate) fn analyze(extracted: &Path) -> Result<Analysis, InstallError> {
    match recognize(extracted)? {
        Some(plan) => Ok(Analysis::Simple { plan }),
        None => {
            let tree = paths::files(extracted)?.into_iter().map(|file| file.dst).collect();
            Ok(Analysis::NeedsManual { tree })
        }
    }
}

pub(crate) fn plan(root: &Path) -> Result<InstallPlan, InstallError> {
    Ok(recognize(root)?.unwrap_or(InstallPlan {
        files: Vec::new(),
        target: DeployTarget::GameRoot,
    }))
}

enum Class {
    Deploy(String),
    Skip,
    Stop,
}

fn recognize(root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    plan_files(&paths::files(root)?)
}

pub(crate) fn plan_files(files: &[PlannedFile]) -> Result<Option<InstallPlan>, InstallError> {
    if files.is_empty() {
        return Ok(None);
    }
    if files.iter().any(|file| file_name(&file.dst).eq_ignore_ascii_case("dinput8.dll"))
        && files.iter().any(|file| is_me2_marker(&file.dst))
    {
        return Ok(None);
    }
    let (items, fallback_id) = prepare(files);
    let me2 = items.iter().any(|(_, rel)| is_me2_marker(rel));
    let has_asset = items.iter().any(|(_, rel)| is_strong_asset(rel));
    let mut planned = Vec::new();
    for (src, rel) in &items {
        match classify(rel, &fallback_id, me2, has_asset) {
            Class::Deploy(dst) => {
                if dst.eq_ignore_ascii_case("Game/regulation.bin")
                    || dst.eq_ignore_ascii_case("Game/start_protected_game.exe")
                {
                    return Ok(None);
                }
                let dst = paths::relative(&dst)?;
                planned.push(PlannedFile { src: src.clone(), dst });
            }
            Class::Skip => {}
            Class::Stop => return Ok(None),
        }
    }
    if planned.is_empty() {
        return Ok(None);
    }
    let mut seen = BTreeSet::new();
    for file in &planned {
        if !seen.insert(file.dst.to_ascii_lowercase()) {
            return Ok(None);
        }
    }
    planned.sort_by(|left, right| left.dst.cmp(&right.dst));
    Ok(Some(InstallPlan { files: planned, target: DeployTarget::GameRoot }))
}

fn prepare(files: &[PlannedFile]) -> (Vec<(std::path::PathBuf, String)>, String) {
    let mut rels: Vec<(std::path::PathBuf, String)> = files
        .iter()
        .map(|file| (file.src.clone(), file.dst.replace('\\', "/")))
        .collect();
    if shared_prefix(&rels, "game") {
        rels = strip_top(&rels, "game");
    }
    let mut mod_id = MOD_PLACEHOLDER.to_string();
    if let Some(top) = shared_top(&rels) {
        if package_wrapper(&rels, &top) {
            rels = strip_top(&rels, &top);
        } else if mod_wrapper(&top) {
            let id = elden::sanitize_mod_id(&top);
            mod_id = if id.is_empty() { MOD_PLACEHOLDER.to_string() } else { id };
            rels = strip_top(&rels, &top);
        }
    }
    (rels, mod_id)
}

fn shared_prefix(rels: &[(std::path::PathBuf, String)], name: &str) -> bool {
    let mut saw = false;
    for (_, rel) in rels {
        if is_doc(rel) {
            continue;
        }
        saw = true;
        if !under_name(rel, name) {
            return false;
        }
    }
    saw
}

fn shared_top(rels: &[(std::path::PathBuf, String)]) -> Option<String> {
    let mut top: Option<String> = None;
    let mut saw = false;
    for (_, rel) in rels {
        if is_doc(rel) {
            continue;
        }
        saw = true;
        let (head, rest) = split_first(rel)?;
        // A file sitting at this level is not a directory wrapper.
        if rest.is_empty() {
            return None;
        }
        match &top {
            None => top = Some(head.to_string()),
            Some(existing) if existing.eq_ignore_ascii_case(head) => {}
            Some(_) => return None,
        }
    }
    saw.then_some(top).flatten()
}

fn package_wrapper(rels: &[(std::path::PathBuf, String)], top: &str) -> bool {
    rels.iter().any(|(_, rel)| {
        let Some((head, rest)) = split_first(rel) else {
            return false;
        };
        head.eq_ignore_ascii_case(top)
            && !rest.contains('/')
            && (rest.eq_ignore_ascii_case("modengine2_launcher.exe")
                || rest.eq_ignore_ascii_case("launchmod_eldenring.bat")
                || rest.eq_ignore_ascii_case("ersc_launcher.exe")
                || rest.eq_ignore_ascii_case("launch_elden_ring_seamlesscoop.exe"))
    })
}

fn mod_wrapper(top: &str) -> bool {
    !elden::is_content_dir(top)
        && !top.eq_ignore_ascii_case("seamlesscoop")
        && !top.eq_ignore_ascii_case("mods")
        && !top.eq_ignore_ascii_case("mod")
        && !top.eq_ignore_ascii_case("modengine2")
        && !top.eq_ignore_ascii_case("game")
}

fn strip_top(rels: &[(std::path::PathBuf, String)], top: &str) -> Vec<(std::path::PathBuf, String)> {
    rels.iter()
        .map(|(src, rel)| {
            let rel = if under_name(rel, top) {
                strip_name(rel, top).to_string()
            } else {
                rel.clone()
            };
            (src.clone(), rel)
        })
        .collect()
}

fn classify(rel: &str, fallback_id: &str, me2: bool, has_asset: bool) -> Class {
    if rel.is_empty() {
        return Class::Skip;
    }
    if let Some(dst) = seamless_dest(rel) {
        return Class::Deploy(dst);
    }
    if is_doc(rel) {
        return Class::Skip;
    }
    let name = file_name(rel);
    if name.eq_ignore_ascii_case("config_eldenring.toml") {
        return Class::Skip;
    }
    if name.eq_ignore_ascii_case("start_protected_game.exe") {
        return Class::Stop;
    }
    if name.eq_ignore_ascii_case("modengine2_launcher.exe") {
        return Class::Deploy("Game/modengine2/modengine2_launcher.exe".into());
    }
    if name.eq_ignore_ascii_case("launchmod_eldenring.bat") {
        return Class::Deploy("Game/modengine2/launchmod_eldenring.bat".into());
    }
    if name.eq_ignore_ascii_case("dinput8.dll") {
        return Class::Deploy("Game/dinput8.dll".into());
    }
    if is_strong_asset(rel) || (has_asset && !me2 && is_side_file(name)) {
        return asset_dest(rel, fallback_id);
    }
    if me2 {
        if under_name(rel, "mod") {
            return Class::Skip;
        }
        if ext_is(name, "exe") && !rel.eq_ignore_ascii_case("modengine2/crashpad/crashpad_handler.exe") {
            return Class::Stop;
        }
        return Class::Deploy(format!("Game/modengine2/{rel}"));
    }
    if is_native_dll(name) {
        return Class::Stop;
    }
    if has_component(rel, "mods") {
        let rest = from_component(rel, "mods").unwrap_or_else(|| name.to_string());
        return Class::Deploy(format!("Game/mods/{rest}"));
    }
    if ext_is(name, "dll") {
        return Class::Deploy(format!("Game/modengine2/{name}"));
    }
    if ext_is(name, "ini") || ext_is(name, "json") {
        return Class::Deploy(format!("Game/modengine2/{name}"));
    }
    if ext_is(name, "exe") || ext_is(name, "bat") || ext_is(name, "msi") || ext_is(name, "ps1") {
        return Class::Stop;
    }
    Class::Stop
}

fn asset_dest(rel: &str, fallback_id: &str) -> Class {
    let normalized = strip_known_prefixes(rel);
    let (id, rest) = asset_id_and_rest(normalized, fallback_id);
    let rest = canonicalize_asset(&rest);
    if rest.is_empty() {
        return Class::Stop;
    }
    Class::Deploy(format!("Game/modengine2/mod/{id}/{rest}"))
}

fn asset_id_and_rest(rel: &str, fallback: &str) -> (String, String) {
    let Some((head, rest)) = split_first(rel) else {
        return (fallback.to_string(), rel.to_string());
    };
    if elden::is_content_dir(head)
        || head.eq_ignore_ascii_case("seamlesscoop")
        || head.eq_ignore_ascii_case("mods")
        || is_top_level_file(head)
    {
        return (fallback.to_string(), rel.to_string());
    }
    if rest.is_empty() {
        return (fallback.to_string(), rel.to_string());
    }
    let id = elden::sanitize_mod_id(head);
    let id = if id.is_empty() { fallback.to_string() } else { id };
    (id, rest.to_string())
}

fn canonicalize_asset(rest: &str) -> String {
    let mut out = Vec::new();
    for (index, part) in rest.split('/').filter(|part| !part.is_empty()).enumerate() {
        if index == 0 && let Some(canon) = content_canon(part) {
            out.push(canon.to_string());
        } else if part.eq_ignore_ascii_case("regulation.bin") {
            out.push("regulation.bin".to_string());
        } else {
            out.push(part.to_string());
        }
    }
    out.join("/")
}

fn content_canon(name: &str) -> Option<&'static str> {
    elden::CONTENT_DIRS.iter().copied().find(|dir| dir.eq_ignore_ascii_case(name))
}

fn strip_known_prefixes(rel: &str) -> &str {
    let mut rel = rel;
    if let Some(rest) = strip_named(rel, "game") {
        rel = rest;
    }
    if let Some(rest) = strip_named(rel, "modengine2") {
        rel = rest;
    }
    if let Some(rest) = strip_named(rel, "mod") {
        rel = rest;
    }
    rel
}

fn seamless_dest(rel: &str) -> Option<String> {
    if let Some(rest) = from_component(rel, "SeamlessCoop") {
        if file_name(&rest).eq_ignore_ascii_case("ersc.dll") {
            return Some("Game/SeamlessCoop/ersc.dll".into());
        }
        if file_name(&rest).eq_ignore_ascii_case("elden_ring_seamless_coop.dll") {
            return Some("Game/SeamlessCoop/elden_ring_seamless_coop.dll".into());
        }
        return Some(format!("Game/SeamlessCoop/{rest}"));
    }
    let name = file_name(rel);
    if name.eq_ignore_ascii_case("ersc_launcher.exe") {
        return Some("Game/ersc_launcher.exe".into());
    }
    if name.eq_ignore_ascii_case("launch_elden_ring_seamlesscoop.exe") {
        return Some("Game/launch_elden_ring_seamlesscoop.exe".into());
    }
    if name.eq_ignore_ascii_case("ersc_settings.ini") {
        return Some("Game/ersc_settings.ini".into());
    }
    if name.eq_ignore_ascii_case("ersc.dll") {
        return Some("Game/SeamlessCoop/ersc.dll".into());
    }
    if name.eq_ignore_ascii_case("elden_ring_seamless_coop.dll") {
        return Some("Game/SeamlessCoop/elden_ring_seamless_coop.dll".into());
    }
    None
}

fn from_component(rel: &str, component: &str) -> Option<String> {
    let mut parts = rel.split('/');
    let head = parts.next()?;
    if head.eq_ignore_ascii_case(component) {
        let rest = parts.collect::<Vec<_>>().join("/");
        return Some(rest);
    }
    let lower = rel.to_ascii_lowercase();
    let needle = format!("/{}/", component.to_ascii_lowercase());
    let index = lower.find(&needle)?;
    Some(rel[index + 1 + component.len() + 1..].to_string())
}

fn is_strong_asset(rel: &str) -> bool {
    let name = file_name(rel);
    if is_top_level_file(name) || ext_is(name, "dcx") || ext_is(name, "dds") || ext_is(name, "tpf") {
        return true;
    }
    rel.split('/').any(elden::is_content_dir)
}

fn is_top_level_file(name: &str) -> bool {
    TOP_LEVEL_FILES.iter().any(|file| file.eq_ignore_ascii_case(name))
}

fn is_side_file(name: &str) -> bool {
    ext_is(name, "ini") || ext_is(name, "json") || ext_is(name, "xml") || ext_is(name, "csv")
}

fn is_me2_marker(rel: &str) -> bool {
    let name = file_name(rel);
    name.eq_ignore_ascii_case("modengine2_launcher.exe") || name.eq_ignore_ascii_case("launchmod_eldenring.bat")
}

fn is_native_dll(name: &str) -> bool {
    NATIVE_DLLS.iter().any(|dll| dll.eq_ignore_ascii_case(name))
}

fn is_doc(rel: &str) -> bool {
    let name = file_name(rel);
    if name.eq_ignore_ascii_case("modinfo.ini") {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("readme") || lower.starts_with("license") || lower.starts_with("changelog") {
        return true;
    }
    DOC_EXT.iter().any(|ext| ext_is(name, ext))
}

fn has_component(rel: &str, name: &str) -> bool {
    rel.split('/').any(|part| part.eq_ignore_ascii_case(name))
}

fn under_name(rel: &str, name: &str) -> bool {
    split_first(rel).is_some_and(|(head, _)| head.eq_ignore_ascii_case(name))
}

fn strip_name<'a>(rel: &'a str, name: &str) -> &'a str {
    strip_named(rel, name).unwrap_or(rel)
}

fn strip_named<'a>(rel: &'a str, name: &str) -> Option<&'a str> {
    let (head, rest) = split_first(rel)?;
    head.eq_ignore_ascii_case(name).then_some(rest)
}

fn split_first(rel: &str) -> Option<(&str, &str)> {
    if rel.is_empty() {
        return None;
    }
    match rel.split_once('/') {
        Some((head, rest)) => Some((head, rest)),
        None => Some((rel, "")),
    }
}

fn file_name(rel: &str) -> &str {
    rel.rsplit(['/', '\\']).next().unwrap_or(rel)
}

fn ext_is(name: &str, ext: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, found)| found.eq_ignore_ascii_case(ext))
}
