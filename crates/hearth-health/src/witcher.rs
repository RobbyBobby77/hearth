use crate::{Fix, Issue, Severity};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use walkdir::WalkDir;

pub(super) fn check_setup(install: &Path) -> Vec<Issue> {
    let mut scripts = BTreeMap::<String, BTreeSet<String>>::new();
    let mut merged = BTreeSet::new();
    let root = install.join("mods");
    for entry in WalkDir::new(&root)
        .max_depth(24)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file()
            || !entry
                .path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ws"))
        {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(&root) else {
            continue;
        };
        let path = relative.to_string_lossy().replace('\\', "/");
        let Some((mod_name, script)) = path.split_once('/') else {
            continue;
        };
        let script = script.to_ascii_lowercase();
        if !script.starts_with("content/scripts/") {
            continue;
        }
        if mod_name.eq_ignore_ascii_case("mod0000_MergedFiles") {
            merged.insert(script);
        } else {
            scripts
                .entry(script)
                .or_default()
                .insert(mod_name.to_owned());
        }
    }
    let conflicts: Vec<_> = scripts
        .into_iter()
        .filter(|(script, mods)| mods.len() > 1 && !merged.contains(script))
        .collect();
    if conflicts.is_empty() {
        return Vec::new();
    }
    let dx12_only = !install.join("bin/x64/witcher3.exe").is_file()
        && install.join("bin/x64_dx12/witcher3.exe").is_file();
    // Original Script Merger predates the newer DX12-only release.
    // https://github.com/AnotherSymbiote/WitcherScriptMerger
    // https://github.com/Nexus-Mods/Vortex/issues/24370
    let fix = if dx12_only {
        Fix::OpenUrl {
            url: "https://github.com/IDCs/WitcherScriptMerger/releases/latest".into(),
        }
    } else {
        Fix::OpenNexusMod {
            domain: "witcher3".into(),
            mod_id: 484,
            name: "Script Merger".into(),
        }
    };
    let (script, mods) = &conflicts[0];
    vec![Issue::new(
        "witcher-script-overlap", Severity::Warning, "Witcher 3 mods may need a script merge",
        format!("{} script path(s) appear in multiple mods. For example, {} both provide {}. Use a Script Merger build for your game version, or disable one of the mods.",
            conflicts.len(), mods.iter().cloned().collect::<Vec<_>>().join(", "), script),
    ).with_fix(fix)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_loose_script_overlaps_and_recognizes_existing_merges() {
        let folder = tempfile::tempdir().unwrap();
        let write = |mod_name: &str| {
            let script = folder
                .path()
                .join("mods")
                .join(mod_name)
                .join("content/scripts/game/Test.ws");
            fs::create_dir_all(script.parent().unwrap()).unwrap();
            fs::write(script, mod_name).unwrap();
        };
        write("modOne");
        assert!(check_setup(folder.path()).is_empty());
        write("modTwo");
        let issues = check_setup(folder.path());
        assert_eq!(issues[0].code, "witcher-script-overlap");
        assert!(matches!(
            &issues[0].fix,
            Some(Fix::OpenNexusMod { mod_id: 484, .. })
        ));
        write("mod0000_MergedFiles");
        assert!(check_setup(folder.path()).is_empty());
    }
}
