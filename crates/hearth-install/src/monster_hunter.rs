//! Monster Hunter Wilds install layouts.
//!
//! REFramework reads three places in the game folder:
//! `dinput8.dll` (the loader), `reframework/autorun` and
//! `reframework/plugins`, and a loose `natives/` tree (Loose File Loader).
//! Paks with any name can be listed from `pak_mods/`. A file already named
//! `re_chunk_000.pak.sub_000.pak.patch_<digits>.pak` is the form the engine
//! loads from the game root.
//!
//! Sources:
//! - REFramework install notes: <https://www.nexusmods.com/monsterhunterwilds/mods/93>
//!   and <https://github.com/praydog/REFramework>
//! - `pak_mods/`: REFramework PR 1548 (<https://github.com/praydog/REFramework/pull/1548>).
//!   Issue 1782 reports builds that list those paks without applying them:
//!   <https://github.com/praydog/REFramework/issues/1782>
//! - Loose File Loader's Steam segment is `natives/STM`
//!   (`LooseTextureLoader.cpp`, `DEFAULT_ROOT_RESOURCE_PATH`).
//! - Vortex (ChemBoy1 1.0.3, 2026-11-23) does not deploy these paths. It
//!   copies `dinput8.dll` and loose Lua, then re-zips everything else into
//!   Fluffy's `Games/MonsterHunterWilds/Mods` and tells the player to enable
//!   mods in Fluffy. The pak installer is commented out (`reZip` stays true):
//!   <https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/blob/main/game-monsterhunterwilds/index.js>
//!
//! Hearth writes the folders REFramework loads and does not install Fluffy,
//! re-zip archives, or download frameworks. `modinfo.ini` and `.prt` presets
//! are Fluffy metadata and are not deployed. An archive that is only those,
//! or that contains an executable or an unclassified file, is a manual pick.

use crate::{Analysis, InstallError, InstallPlan, PlannedFile, paths};
use hearth_core::DeployTarget;
use std::collections::BTreeSet;
use std::path::Path;

const DOC_EXT: &[&str] = &[
    "txt", "md", "markdown", "pdf", "html", "htm", "rtf", "nfo", "url", "png", "jpg", "jpeg",
    "gif", "webp", "bmp",
];

/// Graphics replacements Vortex copies to the game root (`ROOT_FILES`).
const ROOT_FILES: &[&str] = &[
    "nvngx_dlss.dll",
    "dstoragecore.dll",
    "dstorage.dll",
    "amd_fidelityfx_dx12.dll",
    "amd_ags_x64.dll",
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
    Lua,
    Skip,
    Stop,
}

fn recognize(root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    let anchor = root.file_name().and_then(|name| name.to_str()).unwrap_or("");
    plan_files(&paths::files(root)?, anchor)
}

pub(crate) fn plan_files(files: &[PlannedFile], anchor: &str) -> Result<Option<InstallPlan>, InstallError> {
    if files.is_empty() {
        return Ok(None);
    }
    // A zip often wraps the loader as REFramework/dinput8.dll. That folder is
    // the package, not the runtime reframework/ directory (which sits beside
    // the dll). Strip it before classifying. Two different wrappers conflict.
    let package = match package_prefix(files) {
        Prefix::Conflict => return Ok(None),
        Prefix::Dir(prefix) => prefix,
        Prefix::None => String::new(),
    };
    let mut planned = Vec::new();
    let mut luas = Vec::new();
    for file in files {
        if !package.is_empty() && !under_prefix(&package, &file.dst) {
            // A readme beside the wrapper is metadata. Anything else is a
            // second payload and needs a folder pick.
            if !is_doc(&file.dst) {
                return Ok(None);
            }
            continue;
        }
        let rel = strip_prefix(&package, &file.dst);
        match classify(rel, anchor) {
            Class::Deploy(dst) => {
                let dst = paths::relative(&dst)?;
                planned.push(PlannedFile { src: file.src.clone(), dst });
            }
            Class::Lua => luas.push(file),
            Class::Skip => {}
            Class::Stop => return Ok(None),
        }
    }
    for (file, dst) in lua_destinations(&luas) {
        let dst = paths::relative(&dst)?;
        planned.push(PlannedFile { src: file.src.clone(), dst });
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

fn classify(rel: &str, anchor: &str) -> Class {
    let name = file_name(rel);
    if ext_is(name, "exe") {
        return Class::Stop;
    }
    if name.eq_ignore_ascii_case("dinput8.dll") {
        return Class::Deploy("dinput8.dll".into());
    }
    if ext_is(name, "pak") {
        let dst = if is_patch_pak(name) {
            name.to_string()
        } else {
            format!("pak_mods/{name}")
        };
        return Class::Deploy(dst);
    }
    if let Some(dst) = from_component(rel, "natives") {
        return Class::Deploy(dst);
    }
    if anchor.eq_ignore_ascii_case("natives") {
        return Class::Deploy(format!("natives/{rel}"));
    }
    if let Some(dst) = from_component(rel, "reframework") {
        return Class::Deploy(dst);
    }
    if anchor.eq_ignore_ascii_case("reframework") {
        return Class::Deploy(format!("reframework/{rel}"));
    }
    if is_doc(rel) {
        return Class::Skip;
    }
    if is_root_file(name) {
        return Class::Deploy(name.to_ascii_lowercase());
    }
    if ext_is(name, "lua") {
        return Class::Lua;
    }
    if anchor.eq_ignore_ascii_case("autorun") {
        return Class::Deploy(format!("reframework/autorun/{rel}"));
    }
    Class::Stop
}

enum Prefix {
    None,
    Dir(String),
    Conflict,
}

/// Directory that directly contains `dinput8.dll`, when that directory is not
/// the archive root. The runtime `reframework` folder never contains the loader.
fn package_prefix(files: &[PlannedFile]) -> Prefix {
    let mut found: Option<String> = None;
    for file in files {
        if !file_name(&file.dst).eq_ignore_ascii_case("dinput8.dll") {
            continue;
        }
        let parent = match file.dst.rfind('/') {
            Some(index) => file.dst[..index].to_string(),
            None => String::new(),
        };
        match &found {
            None => found = Some(parent),
            Some(existing) if existing.eq_ignore_ascii_case(&parent) => {}
            Some(_) => return Prefix::Conflict,
        }
    }
    match found {
        Some(prefix) if !prefix.is_empty() => Prefix::Dir(prefix),
        _ => Prefix::None,
    }
}

fn under_prefix(prefix: &str, rel: &str) -> bool {
    rel.eq_ignore_ascii_case(prefix)
        || (rel.len() > prefix.len()
            && rel.as_bytes().get(prefix.len()) == Some(&b'/')
            && rel.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix)))
}

fn strip_prefix<'a>(prefix: &str, rel: &'a str) -> &'a str {
    if prefix.is_empty() {
        rel
    } else if rel.eq_ignore_ascii_case(prefix) {
        ""
    } else if under_prefix(prefix, rel) {
        &rel[prefix.len() + 1..]
    } else {
        rel
    }
}

/// Loose scripts share the deepest common directory, matching Vortex's
/// `installLooseLua`, then land in `reframework/autorun`.
fn lua_destinations<'a>(files: &'a [&'a PlannedFile]) -> Vec<(&'a PlannedFile, String)> {
    let dirs: Vec<Vec<&str>> = files
        .iter()
        .map(|file| match file.dst.rfind('/') {
            Some(index) => file.dst[..index].split('/').collect(),
            None => Vec::new(),
        })
        .collect();
    let mut shared = dirs.first().cloned().unwrap_or_default();
    for dir in dirs.iter().skip(1) {
        let mut count = 0;
        while count < shared.len()
            && count < dir.len()
            && shared[count].eq_ignore_ascii_case(dir[count])
        {
            count += 1;
        }
        shared.truncate(count);
    }
    let prefix = if shared.is_empty() { 0 } else { shared.join("/").len() + 1 };
    files
        .iter()
        .map(|file| {
            let rest = if prefix == 0 { file.dst.as_str() } else { &file.dst[prefix..] };
            (*file, format!("reframework/autorun/{rest}"))
        })
        .collect()
}

fn from_component(rel: &str, name: &str) -> Option<String> {
    let parts: Vec<&str> = rel.split('/').collect();
    let index = parts.iter().position(|part| part.eq_ignore_ascii_case(name))?;
    let mut out = Vec::with_capacity(parts.len() - index);
    out.push(name);
    out.extend_from_slice(&parts[index + 1..]);
    Some(out.join("/"))
}

fn is_patch_pak(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("re_chunk_000.pak.sub_000.pak.patch_") else {
        return false;
    };
    let Some(number) = rest.strip_suffix(".pak") else {
        return false;
    };
    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_root_file(name: &str) -> bool {
    ROOT_FILES.iter().any(|file| name.eq_ignore_ascii_case(file))
}

fn is_doc(rel: &str) -> bool {
    let name = file_name(rel).to_ascii_lowercase();
    name == "modinfo.ini"
        || name.ends_with(".prt")
        || name.starts_with("license")
        || DOC_EXT.contains(&ext(&name))
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn ext(name: &str) -> &str {
    name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("")
}

fn ext_is(name: &str, want: &str) -> bool {
    ext(&name.to_ascii_lowercase()) == want
}
