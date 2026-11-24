use crate::{InstallError, InstallPlan, paths};
use hearth_core::{DeployTarget, stardew::SmapiManifest};
use std::collections::HashSet;
use std::path::Path;

pub fn stardew(root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    let files = paths::files(root)?;
    let mut roots = Vec::new();
    let mut destinations = HashSet::new();
    for file in &files {
        let parts: Vec<_> = file.dst.split('/').collect();
        if parts
            .iter()
            .any(|part| part.starts_with('.') || part.eq_ignore_ascii_case("__MACOSX"))
            || !parts
                .last()
                .is_some_and(|part| part.eq_ignore_ascii_case("manifest.json"))
        {
            continue;
        }
        let Ok(manifest) = SmapiManifest::read(&file.src) else {
            continue;
        };
        let parent = file.dst.rsplit_once('/').map_or("", |(parent, _)| parent);
        let name = if parent.is_empty() {
            &manifest.id
        } else {
            parent.rsplit('/').next().unwrap()
        };
        if name.starts_with('.')
            || !destinations.insert(name.to_lowercase())
            || paths::relative(name).ok().as_deref() != Some(name)
        {
            return Ok(None);
        }
        roots.push((parent.to_owned(), name.to_owned()));
    }
    if roots.is_empty() {
        return Ok(None);
    }
    // A wrapper can contain several separate mods. Each member stays with
    // its manifest and is deployed exactly once.
    // https://github.com/Nexus-Mods/Vortex/tree/master/extensions/games/game-stardewvalley/src/installers
    roots.sort_by_key(|(root, _)| std::cmp::Reverse(root.len()));
    let mut installed = Vec::new();
    for mut file in files {
        if let Some((relative, name)) = roots.iter().find_map(|(root, name)| {
            if root.is_empty() {
                Some((file.dst.as_str(), name))
            } else {
                file.dst
                    .strip_prefix(root)?
                    .strip_prefix('/')
                    .map(|rel| (rel, name))
            }
        }) {
            file.dst = paths::join(name, relative);
            installed.push(file);
        }
    }
    installed.sort_by(|left, right| left.dst.cmp(&right.dst));
    Ok(Some(InstallPlan {
        files: installed,
        target: DeployTarget::ModDir,
    }))
}

pub fn witcher(root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    let mut installed = Vec::new();
    let mut destinations = HashSet::new();
    let selected = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    for mut file in paths::files(root)? {
        if let Some(target) = witcher_destination(selected, &file.dst) {
            if !destinations.insert(target.to_lowercase()) {
                return Ok(None);
            }
            file.dst = target;
            installed.push(file);
        }
    }
    if installed.is_empty() {
        return Ok(None);
    }
    installed.sort_by(|left, right| left.dst.cmp(&right.dst));
    Ok(Some(InstallPlan {
        files: installed,
        target: DeployTarget::GameRoot,
    }))
}

fn witcher_destination(selected: &str, relative: &str) -> Option<String> {
    let segments: Vec<_> = std::iter::once(selected)
        .chain(relative.split('/'))
        .collect();
    for (index, &part) in segments.iter().enumerate() {
        let lower = part.to_ascii_lowercase();
        let remaining = &segments[index + 1..];
        // https://github.com/Nexus-Mods/Vortex/tree/master/extensions/games/game-witcher3
        // Keep distinct Mods and DLC trees together in one deployment.
        if matches!(lower.as_str(), "mods" | "dlc") && remaining.len() >= 2 {
            return Some(format!("{lower}/{}", remaining.join("/")));
        }
        if remaining
            .first()
            .is_some_and(|next| next.eq_ignore_ascii_case("content"))
        {
            let directory = if lower.starts_with("mod") {
                "mods"
            } else if lower.starts_with("dlc") {
                "dlc"
            } else {
                continue;
            };
            return Some(format!("{directory}/{part}/{}", remaining.join("/")));
        }
        if lower == "bin"
            && remaining
                .first()
                .is_some_and(|name| name.eq_ignore_ascii_case("config"))
        {
            return Some(format!("bin/{}", remaining.join("/")));
        }
    }
    None
}
