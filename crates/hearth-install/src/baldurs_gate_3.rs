use crate::{InstallError, InstallPlan, paths};
use hearth_core::DeployTarget;
use std::collections::HashSet;
use std::path::Path;

pub fn plan(root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    let files = paths::files(root)?;
    let mut paks = Vec::new();
    let mut extender = None;
    let mut names = HashSet::new();
    for mut file in files {
        let name = file.dst.rsplit('/').next().unwrap_or_default().to_owned();
        if name.eq_ignore_ascii_case("DWrite.dll") {
            if extender.is_some() {
                return Ok(None);
            }
            file.dst = "bin/DWrite.dll".into();
            extender = Some(file);
        } else if name.to_ascii_lowercase().ends_with(".pak") {
            if !names.insert(name.to_ascii_lowercase()) {
                return Ok(None);
            }
            file.dst = name;
            paks.push(file);
        }
    }
    // https://github.com/LaughingLeader/BG3ModManager#-important-tips
    // Files in Mods must be flat. Norbyte's DWrite.dll belongs in game/bin.
    match (extender, paks.is_empty()) {
        (None, false) => Ok(Some(InstallPlan { files: paks, target: DeployTarget::ModDir })),
        (Some(file), true) => Ok(Some(InstallPlan { files: vec![file], target: DeployTarget::GameRoot })),
        _ => Ok(None),
    }
}
