use crate::{InstallError, InstallPlan, paths};
use hearth_core::DeployTarget;
use std::collections::HashSet;
use std::path::Path;

pub fn plan(root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    let mut candidates = Vec::new();
    for mut file in paths::files(root)? {
        let extension = crate::simple::extension(&file.dst).to_ascii_lowercase();
        if !matches!(extension.as_str(), "package" | "ts4script") {
            continue;
        }
        let mut parts = file.dst.split('/').collect::<Vec<_>>();
        if let Some(mods) = parts
            .iter()
            .take(parts.len() - 1)
            .position(|part| part.eq_ignore_ascii_case("mods"))
        {
            parts.drain(..=mods);
        }
        file.dst = parts.join("/");
        candidates.push((file, extension == "ts4script"));
    }
    if candidates.is_empty() {
        return Ok(None);
    }
    let script_parents: HashSet<String> = candidates
        .iter()
        .filter(|(_, script)| *script)
        .map(|(file, _)| parent(&file.dst).to_lowercase())
        .collect();
    let mut seen = HashSet::new();
    let mut files = Vec::with_capacity(candidates.len());
    for (mut file, script) in candidates {
        // The game hardcodes a one-folder limit for scripts. The standard
        // Resource.cfg matches packages up to five levels deep.
        // https://github.com/Nexus-Mods/Vortex/issues/4928
        // https://github.com/ModOrganizer2/modorganizer-basic_games/blob/master/games/game_sims4.py
        let keep = if script || script_parents.contains(&parent(&file.dst).to_lowercase()) {
            2
        } else {
            6
        };
        let parts = file.dst.split('/').collect::<Vec<_>>();
        file.dst = parts[parts.len().saturating_sub(keep)..].join("/");
        if !seen.insert(file.dst.to_lowercase()) {
            return Ok(None);
        }
        files.push(file);
    }
    files.sort_by(|left, right| left.dst.cmp(&right.dst));
    Ok(Some(InstallPlan {
        files,
        target: DeployTarget::ModDir,
    }))
}

fn parent(file: &str) -> &str {
    file.rsplit_once('/').map_or("", |(parent, _)| parent)
}
