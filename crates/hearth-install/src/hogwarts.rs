//! Hogwarts Legacy install layouts.
//!
//! Asset paks deploy under `Phoenix/Content/Paks/~mods/<id>/`. At deploy time
//! Hearth renames `<id>` to Vortex's alphabetical prefix so the last mod wins.
//! A `.lua` file, a UE4SS logic marker, or a `LogicMods` path sends every pak
//! in that archive to `Phoenix/Content/Paks/LogicMods/` instead (Vortex's
//! blueprint installer). Lua scripts stay at
//! `Phoenix/Binaries/Win64/Mods/<folder>/` unless the archive already uses a
//! `ue4ss/` path, which is kept.
//!
//! `dwmapi.dll` is the live injector and always lands in
//! `Phoenix/Binaries/Win64`, never the game root. Hearth does not download
//! RE-UE4SS (Nexus hogwartslegacy mods/942, Narknon).
//!
//! Sources:
//! - Vortex extension `Nexus-Mods/game-hogwartslegacy` (main):
//!   `src/common.ts` (`e3410323`), `src/index.ts` (`edc7f033`),
//!   `src/modtypes/hogwarts-PAK-modtype.ts` (`04534a37`),
//!   `src/installers/hogwarts-installer-bp-lua.ts` (`4b8bfabbf`).
//! - Developer article: <https://www.nexusmods.com/hogwartslegacy/articles/132>
//!
//! A loose `.bk2` with no `Movies` folder is a manual install. Vortex searches
//! the game's movie tree by filename; analyze() has no game root, so Hearth
//! does not guess. The shipping executable, EOS SDK, and `steam_api64.dll`
//! are never replaced.

use crate::{Analysis, InstallError, InstallPlan, PlannedFile, paths};
use hearth_core::DeployTarget;
use hearth_core::hogwarts::{self, MOD_PLACEHOLDER};
use std::collections::BTreeSet;
use std::path::Path;

const DOC_EXT: &[&str] = &[
    "txt", "md", "markdown", "pdf", "html", "htm", "rtf", "nfo", "url", "png", "jpg", "jpeg",
    "gif", "webp", "bmp", "bak",
];

const WIN64: &str = "Phoenix/Binaries/Win64";
const MODS_ROOT: &str = "Phoenix/Content/Paks/~mods";
const LOGIC_ROOT: &str = "Phoenix/Content/Paks/LogicMods";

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
}

fn recognize(root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    plan_files(&paths::files(root)?)
}

pub(crate) fn plan_files(files: &[PlannedFile]) -> Result<Option<InstallPlan>, InstallError> {
    if files.is_empty() {
        return Ok(None);
    }
    let rels: Vec<(std::path::PathBuf, String)> = files
        .iter()
        .map(|file| (file.src.clone(), file.dst.replace('\\', "/")))
        .collect();
    if rels.iter().any(|(_, rel)| stops_archive(rel)) || rels.iter().any(|(_, rel)| is_loose_bk2(rel)) {
        return Ok(None);
    }
    if !rels.iter().any(|(_, rel)| is_real_asset(rel)) {
        return Ok(None);
    }
    let lua_or_logic = rels.iter().any(|(_, rel)| is_lua_or_logic(rel));
    let framework = rels.iter().any(|(_, rel)| is_framework_marker(rel));
    let mut planned = Vec::new();
    for (src, rel) in &rels {
        match classify(rel, lua_or_logic, framework, &rels) {
            Class::Deploy(dst) => {
                let dst = paths::relative(&dst)?;
                planned.push(PlannedFile { src: src.clone(), dst });
            }
            Class::Skip => {}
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

fn classify(rel: &str, lua_or_logic: bool, framework: bool, all: &[(std::path::PathBuf, String)]) -> Class {
    let name = file_name(rel);
    if is_logic_marker(name) || name.eq_ignore_ascii_case("enabled.txt") {
        return Class::Skip;
    }
    if name.eq_ignore_ascii_case("mods.txt") {
        return if framework {
            Class::Deploy(format!("{WIN64}/Mods/Mods.txt"))
        } else {
            Class::Skip
        };
    }
    if is_doc(rel) {
        return if under(rel, "scripts") {
            Class::Deploy(lua_dest(rel))
        } else {
            Class::Skip
        };
    }
    if name.eq_ignore_ascii_case("dwmapi.dll") {
        return Class::Deploy(format!("{WIN64}/dwmapi.dll"));
    }
    if is_pak_file(rel) {
        return Class::Deploy(pak_dest(rel, lua_or_logic));
    }
    if is_bk2(rel) && under(rel, "movies") {
        return Class::Deploy(movies_dest(rel));
    }
    if under(rel, "ue4ss") {
        return Class::Deploy(format!("{WIN64}/ue4ss/{}", rest_after(rel, "ue4ss")));
    }
    if is_lua(rel) {
        return Class::Deploy(lua_dest(rel));
    }
    if is_framework_file(name) {
        return Class::Deploy(format!("{WIN64}/{name}"));
    }
    if under(rel, "mods") {
        return Class::Deploy(format!("{WIN64}/Mods/{}", rest_after(rel, "mods")));
    }
    if let Some(dst) = sidecar_dest(rel, lua_or_logic, all) {
        return Class::Deploy(dst);
    }
    Class::Skip
}

fn pak_dest(rel: &str, lua_or_logic: bool) -> String {
    let parts = parts(rel);
    let name = parts.last().copied().unwrap_or(rel);
    if lua_or_logic || parts.iter().any(|part| part.eq_ignore_ascii_case("logicmods")) {
        return format!("{LOGIC_ROOT}/{name}");
    }
    if let Some(index) = parts.iter().position(|part| part.eq_ignore_ascii_case("~mods")) {
        let rest = &parts[index + 1..];
        if rest.len() <= 1 {
            return format!("{MODS_ROOT}/{MOD_PLACEHOLDER}/{name}");
        }
        let id = pak_id(rest[0]);
        let tail = rest[1..].join("/");
        return format!("{MODS_ROOT}/{id}/{tail}");
    }
    if parts.iter().any(|part| part.eq_ignore_ascii_case("phoenix")) {
        return format!("{MODS_ROOT}/{MOD_PLACEHOLDER}/{name}");
    }
    if parts.len() >= 2 {
        let id = pak_id(parts[0]);
        let tail = parts[1..].join("/");
        return format!("{MODS_ROOT}/{id}/{tail}");
    }
    format!("{MODS_ROOT}/{MOD_PLACEHOLDER}/{name}")
}

fn lua_dest(rel: &str) -> String {
    let parts = parts(rel);
    let Some(index) = parts.iter().position(|part| part.eq_ignore_ascii_case("scripts")) else {
        let name = parts.last().copied().unwrap_or(rel);
        return format!("{WIN64}/Mods/{MOD_PLACEHOLDER}/{name}");
    };
    let tail = parts[index..].join("/");
    if index == 0 {
        return format!("{WIN64}/Mods/{MOD_PLACEHOLDER}/{tail}");
    }
    let id = lua_id(parts[index - 1]);
    format!("{WIN64}/Mods/{id}/{tail}")
}

fn movies_dest(rel: &str) -> String {
    format!("Phoenix/Content/Movies/{}", rest_after(rel, "movies"))
}

fn sidecar_dest(rel: &str, lua_or_logic: bool, all: &[(std::path::PathBuf, String)]) -> Option<String> {
    if !has_ext(file_name(rel), &["ini", "json", "cfg", "xml"]) {
        return None;
    }
    let dir = parent_dir(rel);
    for (_, other) in all {
        if parent_dir(other) != dir {
            continue;
        }
        let primary = if is_pak_file(other) {
            pak_dest(other, lua_or_logic)
        } else if is_lua(other) {
            lua_dest(other)
        } else {
            continue;
        };
        let dest_dir = parent_dir(&primary);
        if dest_dir.is_empty() {
            return None;
        }
        return Some(format!("{dest_dir}/{}", file_name(rel)));
    }
    None
}

fn pak_id(raw: &str) -> String {
    let id = hogwarts::sanitize_mod_id(raw);
    if id.is_empty() { MOD_PLACEHOLDER.to_string() } else { id }
}

fn lua_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || hogwarts::is_reserved(trimmed) {
        MOD_PLACEHOLDER.to_string()
    } else {
        trimmed.to_string()
    }
}

fn stops_archive(rel: &str) -> bool {
    let name = file_name(rel);
    if name.eq_ignore_ascii_case("HogwartsLegacy.exe")
        || name.eq_ignore_ascii_case("EOSSDK-Win64-Shipping.dll")
        || name.eq_ignore_ascii_case("steam_api64.dll")
    {
        return true;
    }
    if has_ext(name, &["exe"]) && !name.eq_ignore_ascii_case("UE4SS.exe") {
        return true;
    }
    has_ext(name, &["dll"])
        && !name.eq_ignore_ascii_case("dwmapi.dll")
        && !name.eq_ignore_ascii_case("UE4SS.dll")
        && !under(rel, "mods")
        && !under(rel, "ue4ss")
}

fn is_real_asset(rel: &str) -> bool {
    is_pak_file(rel)
        || is_lua(rel)
        || is_framework_marker(rel)
        || (is_bk2(rel) && under(rel, "movies"))
}

fn is_lua_or_logic(rel: &str) -> bool {
    is_lua(rel) || is_logic_marker(file_name(rel)) || under(rel, "logicmods")
}

fn is_framework_marker(rel: &str) -> bool {
    let name = file_name(rel);
    name.eq_ignore_ascii_case("dwmapi.dll") || name.eq_ignore_ascii_case("UE4SS.dll")
}

fn is_framework_file(name: &str) -> bool {
    name.eq_ignore_ascii_case("UE4SS.dll")
        || name.eq_ignore_ascii_case("UE4SS-settings.ini")
        || name.eq_ignore_ascii_case("UE4SS.exe")
}

fn is_loose_bk2(rel: &str) -> bool {
    is_bk2(rel) && !under(rel, "movies")
}

fn is_pak_file(rel: &str) -> bool {
    has_ext(file_name(rel), &["pak", "ucas", "utoc"])
}

fn is_lua(rel: &str) -> bool {
    has_ext(file_name(rel), &["lua"])
}

fn is_bk2(rel: &str) -> bool {
    has_ext(file_name(rel), &["bk2"])
}

fn is_logic_marker(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "ue4sslogicmod.info" || lower == ".ue4sslogicmod" || lower == ".logicmod"
        || lower.ends_with(".ue4sslogicmod")
        || lower.ends_with(".logicmod")
}

fn is_doc(rel: &str) -> bool {
    has_ext(file_name(rel), DOC_EXT)
}

fn under(rel: &str, name: &str) -> bool {
    parts(rel).iter().any(|part| part.eq_ignore_ascii_case(name))
}

fn rest_after(rel: &str, name: &str) -> String {
    let parts = parts(rel);
    match parts.iter().position(|part| part.eq_ignore_ascii_case(name)) {
        Some(index) => parts[index + 1..].join("/"),
        None => file_name(rel).to_string(),
    }
}

fn parts(rel: &str) -> Vec<&str> {
    rel.split('/').filter(|part| !part.is_empty()).collect()
}

fn parent_dir(rel: &str) -> &str {
    rel.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

fn file_name(rel: &str) -> &str {
    rel.rsplit(['/', '\\']).next().unwrap_or(rel)
}

fn has_ext(name: &str, exts: &[&str]) -> bool {
    let ext = name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    exts.iter().any(|item| ext.eq_ignore_ascii_case(item))
}
