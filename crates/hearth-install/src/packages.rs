//! Route the same package layouts for automatic, manual and FOMOD installs.
//! Stop at a known game folder. Only peel a wrapper shared by every payload.
use crate::{InstallError, InstallPlan, PlannedFile, paths, simple};
use hearth_core::DeployTarget;
use std::collections::HashSet;
use std::path::Path;

pub(crate) fn supported(id: &str) -> bool {
    matches!(
        id,
        "monsterhunterworld" | "reddeadredemption2" | "mountandblade2bannerlord"
    )
}

pub(crate) fn plan(id: &str, root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    plan_files(id, &paths::files(root)?)
}

pub(crate) fn plan_files(
    id: &str,
    files: &[PlannedFile],
) -> Result<Option<InstallPlan>, InstallError> {
    let anchors: &[&str] = match id {
        "monsterhunterworld" => &["nativepc"],
        "reddeadredemption2" => &["lml"],
        "mountandblade2bannerlord" => &["modules"],
        _ => return Ok(None),
    };
    let mut files = files.to_vec();
    for file in &mut files {
        file.dst = paths::relative(&file.dst)?;
    }
    let mut wrappers = 0;
    loop {
        files.retain(|f| f.dst.contains('/') || !simple::documentation(&f.dst));
        let Some(first) = files.first() else {
            return Ok(None);
        };
        let Some((folder, _)) = first.dst.split_once('/') else {
            break;
        };
        if anchors.contains(&folder.to_ascii_lowercase().as_str())
            || files.iter().any(|f| {
                !f.dst
                    .split_once('/')
                    .is_some_and(|(dir, _)| dir.eq_ignore_ascii_case(folder))
            })
        {
            break;
        }
        // Preserve a named module or LML package even when it is the only one.
        if files.iter().any(|f| {
            f.dst.split_once('/').is_some_and(|(_, name)| {
                id == "mountandblade2bannerlord" && name.eq_ignore_ascii_case("SubModule.xml")
                    || id == "reddeadredemption2" && name.eq_ignore_ascii_case("install.xml")
            })
        }) {
            break;
        }
        wrappers += 1;
        if wrappers > 16 {
            return Ok(None);
        }
        let len = folder.len() + 1;
        for file in &mut files {
            file.dst.drain(..len);
        }
    }
    let mut names = HashSet::new();
    for file in &files {
        let name = file.dst.to_ascii_lowercase();
        if name.ends_with(".exe") || !names.insert(name) {
            return Ok(None);
        }
    }
    let valid = match id {
        "monsterhunterworld" => crate::monster_hunter_world::route(&files, &names),
        "reddeadredemption2" => red_dead(&mut files, &names),
        _ => bannerlord(&mut files),
    };
    if !valid {
        return Ok(None);
    }
    names.clear();
    for file in &mut files {
        file.dst = paths::relative(&file.dst)?;
        if !names.insert(file.dst.to_ascii_lowercase()) {
            return Ok(None);
        }
    }
    if names.iter().any(|name| {
        name.match_indices('/')
            .any(|(offset, _)| names.contains(&name[..offset]))
    }) {
        return Ok(None);
    }
    Ok(Some(InstallPlan {
        files,
        target: DeployTarget::GameRoot,
    }))
}

fn red_dead(files: &mut [PlannedFile], names: &HashSet<String>) -> bool {
    let lml = names.contains("vfs.asi");
    let hook = names.contains("scripthookrdr2.dll");
    for file in files {
        let path = file.dst.to_ascii_lowercase();
        if let Some((dir, tail)) = path.split_once('/') {
            if dir == "lml" {
                if tail == "mods.xml" {
                    return false;
                }
                continue;
            }
            if names.contains(&format!("{dir}/install.xml")) && dir != "mods.xml" {
                file.dst.insert_str(0, "lml/");
                continue;
            }
            return false;
        }
        let companion = path
            .strip_suffix(".ini")
            .is_some_and(|stem| names.contains(&format!("{stem}.asi")));
        let allowed = path.ends_with(".asi")
            || companion
            || hook && matches!(path.as_str(), "scripthookrdr2.dll" | "dinput8.dll")
            || lml
                && matches!(
                    path.as_str(),
                    "modmanager.core.dll" | "modmanager.nativeinterop.dll" | "nlog.dll" | "lml.ini"
                );
        if !allowed {
            return false;
        }
    }
    true
}

fn bannerlord(files: &mut [PlannedFile]) -> bool {
    let mut modules = std::collections::HashMap::new();
    let mut ids = HashSet::new();
    for file in files.iter() {
        let (dir, name) = file.dst.rsplit_once('/').unwrap_or(("", &file.dst));
        if !name.eq_ignore_ascii_case("SubModule.xml") {
            continue;
        }
        if modules.len() >= 512 {
            return false;
        }
        let Ok(module) = hearth_core::bannerlord::read(&file.src) else {
            return false;
        };
        if !ids.insert(module.id.to_ascii_lowercase()) {
            return false;
        }
        let folder = dir
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(&module.id);
        if hearth_core::bannerlord::reserved(folder)
            || hearth_core::bannerlord::reserved(&module.id)
            || dir.contains('/')
                && (!dir.to_ascii_lowercase().starts_with("modules/")
                    || dir.matches('/').count() != 1)
            || dir.eq_ignore_ascii_case("modules")
        {
            return false;
        }
        modules.insert(dir.to_ascii_lowercase(), folder.to_owned());
    }
    if modules.is_empty() {
        return false;
    }
    for file in files {
        let lower = file.dst.to_ascii_lowercase();
        let parent = lower
            .split('/')
            .take(if lower.starts_with("modules/") { 2 } else { 1 })
            .collect::<Vec<_>>()
            .join("/");
        let (folder, tail) = if let Some(folder) = modules.get("") {
            if modules.len() != 1 {
                return false;
            }
            (folder, file.dst.as_str())
        } else if let Some(folder) = modules.get(&parent) {
            let Some(tail) = file.dst.get(parent.len() + 1..) else {
                return false;
            };
            (folder, tail)
        } else {
            return false;
        };
        file.dst = format!("Modules/{folder}/{tail}");
    }
    true
}
