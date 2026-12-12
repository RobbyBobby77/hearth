//! Kingdom Come: Deliverance II install layouts.
//!
//! A mod is a folder with `mod.manifest` and, usually, `Data/*.pak` (zip,
//! stored). Optional siblings are `mod.cfg`, `Localization/`, and `Engine/`.
//! The retail loader ignores other loose files. Sources: Warhorse's notes in
//! <https://github.com/muyuanjin/kcd2-mod-docs> (KM-A-56) and Vortex's
//! installer, which generates a manifest when it sees those folders and no
//! readable manifest:
//! <https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/blob/main/game-kingdomcomedeliverance2/index.js>.
//!
//! Hearth deploys the whole plan to the game root (`Mods/<modid>/...` plus a
//! root `user.cfg` when the archive has one). `user.cfg` sits next to
//! `system.cfg`. Vortex copies a cfg over the previous file; Hearth does not
//! merge lines either. Two `user.cfg` files, or a dll / `bin/` tree that is
//! not inside `Data`, need a manual folder pick. Vortex would guess a root
//! for those. A broken manifest is kept as the author shipped it; the folder
//! name is the fallback id and health reports the file.

use crate::{Analysis, InstallError, InstallPlan, PlannedFile, paths};
use hearth_core::DeployTarget;
use hearth_core::kcd::{self, ModInfo};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const DOC_EXT: &[&str] = &[
    "txt", "md", "markdown", "pdf", "html", "htm", "rtf", "nfo", "url",
];
const IMAGE_EXT: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp"];
const SKIP_FOLDER: &[&str] = &["mods", "data", "localization", "engine", "bin", "fomod"];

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

struct Root {
    prefix: String,
}

/// Route the files a FOMOD selected. Vortex roots KCD2 mods at `<game>/Mods`,
/// so destinations are usually `<folder>/...`; some authors write
/// `Mods/<folder>/...` instead. Both end up as `Mods/<modid>/...`, and a
/// `user.cfg` goes to the game root. A missing manifest is generated under
/// `scratch`. A shipped manifest whose `<modid>` needs normalizing is
/// rewritten in place, in this install's extracted copy; the archive itself
/// is not changed.
pub(crate) fn plan_fomod(files: &[PlannedFile], scratch: &Path) -> Result<Option<InstallPlan>, InstallError> {
    let files = files
        .iter()
        .map(|file| {
            let dst = file.dst.replace('\\', "/");
            let dst = match dst.get(..5) {
                Some(head) if head.eq_ignore_ascii_case("mods/") => dst[5..].to_string(),
                _ => dst,
            };
            PlannedFile { src: file.src.clone(), dst }
        })
        .collect();
    recognize_files(files, scratch)
}

fn recognize(root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    recognize_files(paths::files(root)?, root)
}

fn recognize_files(files: Vec<PlannedFile>, root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    if files.is_empty() {
        return Ok(None);
    }
    let roots = roots_of(&files);
    let mut user_cfg: Vec<&PlannedFile> = Vec::new();
    let mut outside = false;
    let mut grouped: Vec<Vec<&PlannedFile>> = vec![Vec::new(); roots.len()];
    for file in &files {
        if file_name(&file.dst).eq_ignore_ascii_case("user.cfg") {
            user_cfg.push(file);
            continue;
        }
        if is_binary_payload(&file.dst) {
            outside = true;
            continue;
        }
        match owner(&roots, &file.dst) {
            Some(index) => grouped[index].push(file),
            None if skippable_outside(&file.dst) => {}
            None => outside = true,
        }
    }
    if outside || user_cfg.len() > 1 {
        return Ok(None);
    }
    if roots.is_empty() {
        return Ok(user_cfg.first().map(|file| InstallPlan {
            files: vec![PlannedFile { src: file.src.clone(), dst: "user.cfg".into() }],
            target: DeployTarget::GameRoot,
        }));
    }

    let mut planned = Vec::new();
    let mut ids = Vec::new();
    for (root_index, spec) in roots.iter().enumerate() {
        let members = &grouped[root_index];
        if members.is_empty() {
            continue;
        }
        let manifest = members.iter().find(|file| is_manifest(&file.dst, &spec.prefix));
        let text = match manifest.map(|file| paths::read_metadata(&file.src, "mod.manifest", 256 << 10)) {
            Some(Ok(bytes)) => Some(kcd::decode_xml_bytes(&bytes)),
            Some(Err(error @ InstallError::MetadataTooLarge { .. })) => return Err(error),
            _ => None,
        };
        let parsed = text.as_deref().and_then(kcd::parse_manifest);
        let Some(id) = choose_id(&spec.prefix, members, parsed.as_ref()) else {
            return Ok(None);
        };
        if ids.iter().any(|existing: &String| existing == &id) {
            return Ok(None);
        }
        ids.push(id.clone());
        if let Some(file) = manifest
            && let Some(body) = text.as_deref().and_then(|text| kcd::normalized_manifest(text, &id))
        {
            fs::write(&file.src, &body).map_err(|error| InstallError::io(&file.src, error))?;
        }
        if manifest.is_none() {
            let name = display_name(&spec.prefix, &id, parsed.as_ref());
            let path = manifest_path(root, &spec.prefix);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| InstallError::io(parent, error))?;
            }
            let body = kcd::generated_manifest(&id, &name, "1.0");
            fs::write(&path, body).map_err(|error| InstallError::io(&path, error))?;
            planned.push(PlannedFile {
                src: path,
                dst: format!("Mods/{id}/mod.manifest"),
            });
        }
        for file in members {
            let rest = strip_prefix(&spec.prefix, &file.dst);
            let rest = if is_manifest(&file.dst, &spec.prefix) {
                "mod.manifest".to_string()
            } else {
                rest
            };
            let dst = if rest.is_empty() {
                format!("Mods/{id}")
            } else {
                format!("Mods/{id}/{rest}")
            };
            paths::relative(&dst)?;
            planned.push(PlannedFile { src: file.src.clone(), dst });
        }
    }
    for file in &user_cfg {
        planned.push(PlannedFile { src: file.src.clone(), dst: "user.cfg".into() });
    }
    if planned.is_empty() {
        return Ok(None);
    }
    planned.sort_by(|left, right| left.dst.cmp(&right.dst));
    Ok(Some(InstallPlan { files: planned, target: DeployTarget::GameRoot }))
}

fn roots_of(files: &[PlannedFile]) -> Vec<Root> {
    let mut found: BTreeMap<String, bool> = BTreeMap::new();
    for file in files {
        let name = file_name(&file.dst);
        if name.eq_ignore_ascii_case("mod.manifest") {
            found.insert(parent(&file.dst), true);
        } else if name.eq_ignore_ascii_case("mod.cfg") {
            found.entry(parent(&file.dst)).or_insert(false);
        } else if let Some(prefix) = marker_prefix(&file.dst) {
            found.entry(prefix).or_insert(false);
        }
    }
    let manifests: Vec<String> = found.iter().filter(|(_, manifest)| **manifest).map(|(prefix, _)| prefix.clone()).collect();
    found.retain(|prefix, manifest| {
        *manifest || !manifests.iter().any(|other| other != prefix && under(other, prefix))
    });
    found.into_keys().map(|prefix| Root { prefix }).collect()
}

fn choose_id(prefix: &str, files: &[&PlannedFile], parsed: Option<&ModInfo>) -> Option<String> {
    if let Some(info) = parsed {
        return Some(info.id.clone());
    }
    if !prefix.is_empty()
        && let Some(folder) = prefix.rsplit('/').next()
    {
        let id = kcd::sanitize_mod_id(folder);
        if !id.is_empty() && !SKIP_FOLDER.contains(&id.as_str()) {
            return Some(id);
        }
    }
    let mut paks: Vec<&str> = files
        .iter()
        .map(|file| file_name(&file.dst))
        .filter(|name| name.to_ascii_lowercase().ends_with(".pak"))
        .collect();
    paks.sort_unstable();
    if paks.len() == 1 {
        let stem = paks[0].rsplit_once('.').map(|(stem, _)| stem).unwrap_or(paks[0]);
        let id = kcd::sanitize_mod_id(stem);
        if !id.is_empty() {
            return Some(id);
        }
    }
    if paks.is_empty() && prefix.is_empty() {
        return None;
    }
    Some("loose_pak".into())
}

fn display_name(prefix: &str, id: &str, parsed: Option<&ModInfo>) -> String {
    if let Some(info) = parsed.filter(|info| !info.name.is_empty()) {
        return info.name.clone();
    }
    prefix.rsplit('/').next().filter(|folder| !folder.is_empty()).unwrap_or(id).to_string()
}

fn manifest_path(root: &Path, prefix: &str) -> PathBuf {
    if prefix.is_empty() {
        root.join("mod.manifest")
    } else {
        root.join(prefix).join("mod.manifest")
    }
}

fn owner(roots: &[Root], rel: &str) -> Option<usize> {
    roots
        .iter()
        .enumerate()
        .filter(|(_, root)| under(&root.prefix, rel))
        .max_by_key(|(_, root)| root.prefix.len())
        .map(|(index, _)| index)
}

fn marker_prefix(rel: &str) -> Option<String> {
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() < 2 {
        return None;
    }
    let mut acc = Vec::new();
    for part in &parts[..parts.len() - 1] {
        if matches!(part.to_ascii_lowercase().as_str(), "data" | "localization" | "engine") {
            return Some(acc.join("/"));
        }
        acc.push(*part);
    }
    None
}

fn under(prefix: &str, rel: &str) -> bool {
    prefix.is_empty() || rel == prefix || rel.starts_with(&(prefix.to_string() + "/"))
}

fn strip_prefix(prefix: &str, rel: &str) -> String {
    if prefix.is_empty() {
        rel.to_string()
    } else if rel == prefix {
        String::new()
    } else {
        rel[prefix.len() + 1..].to_string()
    }
}

fn parent(rel: &str) -> String {
    match rel.rfind('/') {
        Some(index) => rel[..index].to_string(),
        None => String::new(),
    }
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn is_manifest(rel: &str, prefix: &str) -> bool {
    parent(rel) == prefix && file_name(rel).eq_ignore_ascii_case("mod.manifest")
}

fn is_binary_payload(rel: &str) -> bool {
    if known_tree(rel) {
        return false;
    }
    let name = file_name(rel).to_ascii_lowercase();
    let ext = name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    ext == "dll" || ext == "exe" || ext == "asi" || rel.split('/').any(|part| part.eq_ignore_ascii_case("bin"))
}

fn known_tree(rel: &str) -> bool {
    rel.split('/')
        .rev()
        .skip(1)
        .any(|part| matches!(part.to_ascii_lowercase().as_str(), "data" | "localization" | "engine"))
}

fn skippable_outside(rel: &str) -> bool {
    if !rel.contains('/') && file_name(rel).eq_ignore_ascii_case("mod_order.txt") {
        return true;
    }
    let name = file_name(rel).to_ascii_lowercase();
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name.as_str(), ""));
    DOC_EXT.contains(&ext)
        || IMAGE_EXT.contains(&ext)
        || matches!(stem, "readme" | "license" | "licence" | "copying" | "changelog" | "changes")
}
