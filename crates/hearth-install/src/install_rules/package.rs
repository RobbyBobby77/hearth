//! Keep a loader's plugin tree intact. Once an archive names a loader,
//! never fall back to flattening DLLs from an unsupported layout.
use super::{Framework, InstallPlan, InstallRules, PlannedFile, finish, paths, simple};
use std::collections::HashSet;

pub(super) fn recognize(
    rules: &InstallRules,
    files: &[PlannedFile],
) -> Option<Option<InstallPlan>> {
    use Framework::*;
    let supports = |loader| rules.rules.iter().any(|r| r.framework == Some(loader));
    if !(supports(BepInEx) || supports(MelonLoader) || supports(REFramework)) {
        return None;
    }
    let anchor = |s: &str| match s.to_ascii_lowercase().as_str() {
        "bepinex" => Some(BepInEx),
        "mods" | "userdata" | "userlibs" => Some(MelonLoader),
        "reframework" | "natives" => Some(REFramework),
        _ => None,
    };
    let (loader, wrapper) = files.iter().find_map(|file| {
        let mut start = 0;
        for (end, _) in file.dst.match_indices('/') {
            if let Some(loader) = anchor(&file.dst[start..end]) {
                return Some((loader, &file.dst[..start]));
            }
            start = end + 1;
        }
        None
    })?;
    if !supports(loader) {
        return Some(None);
    }
    Some(tree(files, wrapper, loader))
}

fn tree(files: &[PlannedFile], wrapper: &str, loader: Framework) -> Option<InstallPlan> {
    use Framework::*;
    let mut payload = false;
    let mut installed = Vec::new();
    let mut destinations = HashSet::new();
    for mut file in files.iter().cloned() {
        let path = file.dst.strip_prefix(wrapper)?;
        let lower = path.to_ascii_lowercase();
        let ext = simple::extension(&lower);
        let config = matches!(ext, "json" | "cfg" | "ini" | "toml");
        let (folder, primary) = match loader {
            BepInEx if lower.starts_with("bepinex/plugins/") && (ext == "dll" || config) => {
                ("BepInEx/plugins", ext == "dll")
            }
            BepInEx
                if lower.starts_with("bepinex/config/")
                    && config
                    && lower != "bepinex/config/bepinex.cfg" =>
            {
                ("BepInEx/config", false)
            }
            MelonLoader if lower.starts_with("mods/") && ext == "dll" => ("Mods", true),
            MelonLoader if lower.starts_with("userlibs/") && ext == "dll" => ("UserLibs", false),
            MelonLoader
                if lower.starts_with("userdata/")
                    && config
                    && lower != "userdata/loader.cfg"
                    && lower != "userdata/melonpreferences.cfg" =>
            {
                ("UserData", false)
            }
            REFramework if lower.starts_with("reframework/plugins/") && ext == "dll" => {
                ("reframework/plugins", true)
            }
            REFramework if lower.starts_with("reframework/autorun/") && ext == "lua" => {
                ("reframework/autorun", true)
            }
            REFramework if lower.starts_with("reframework/data/") && config => {
                ("reframework/data", false)
            }
            REFramework
                if (lower.starts_with("natives/stm/") || lower.starts_with("natives/x64/"))
                    && (ext.parse::<u64>().is_ok()
                        || matches!(
                            ext,
                            "mesh"
                                | "tex"
                                | "mdf2"
                                | "mot"
                                | "pfb"
                                | "scn"
                                | "user"
                                | "msg"
                                | "bnk"
                                | "wem"
                        )) =>
            {
                ("natives", true)
            }
            _ => return None,
        };
        payload |= primary;
        file.dst = paths::join(folder, &path[folder.len() + 1..]);
        if !destinations.insert(file.dst.to_lowercase()) {
            return None;
        }
        installed.push(file);
    }
    if !payload {
        return None;
    }
    finish(installed, destinations)
}
