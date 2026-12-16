use std::fs;
use std::path::Path;

use hearth_core::paths::game_path;

use crate::{Fix, Issue, ModCheck, Severity, StagedEntry, extension};

// Core layout verified against the Vortex extension and upstream releases.
// https://github.com/E1337Kat/cyberpunk2077_ext_redux/blob/main/src/installers.layouts.ts
// https://github.com/jac3km4/redscript/releases/tag/v1.0.1
// https://github.com/wopss/RED4ext/releases/tag/v1.31.1
// https://github.com/psiberx/cp2077-archive-xl/releases/tag/v1.28.9
// https://github.com/psiberx/cp2077-tweak-xl/releases/tag/v1.12.2
const CET_ASI: &str = "bin/x64/plugins/cyber_engine_tweaks.asi";
const REDSCRIPT_FILES: &[&str] = &["engine/config/base/scripts.ini", "engine/tools/scc.exe"];
const RED4EXT_FILES: &[&str] = &["bin/x64/winmm.dll", "red4ext/RED4ext.dll"];
const ARCHIVE_XL_DLL: &str = "red4ext/plugins/ArchiveXL/ArchiveXL.dll";
const TWEAK_XL_DLL: &str = "red4ext/plugins/TweakXL/TweakXL.dll";
// https://www.nexusmods.com/cyberpunk2077/mods/4575 (Input Loader)
const INPUT_LOADER_DLL: &str = "red4ext/plugins/input_loader/input_loader.dll";
// https://www.nexusmods.com/cyberpunk2077/mods/12001 (Audioware)
const AUDIOWARE_DLL: &str = "red4ext/plugins/audioware/audioware.dll";

#[derive(Default)]
struct Requirements {
    cet: bool,
    redscript: bool,
    red4ext: bool,
    archive_xl: bool,
    tweak_xl: bool,
    input_loader: bool,
    audioware: bool,
    redmod: bool,
}

impl Requirements {
    fn add(&mut self, file: &str) {
        let ext = extension(file);
        let basename = file.rsplit('/').next().unwrap_or(file);
        let red4ext_plugin = file.starts_with("red4ext/plugins/");
        self.cet |=
            basename == "init.lua" || file.starts_with("bin/x64/plugins/cyber_engine_tweaks/");
        // RED4ext plugins can load their own bundled scripts. ArchiveXL and
        // TweakXL ship those scripts and list RED4ext as their requirement.
        self.redscript |= ext == "reds" && !red4ext_plugin;
        self.red4ext |= red4ext_plugin;
        self.archive_xl |= ext == "xl";
        self.tweak_xl |=
            file.starts_with("r6/tweaks/") && matches!(ext.as_str(), "yaml" | "yml" | "tweak");
        // Key bindings in r6/input are read by Input Loader; sounds and
        // their manifests in r6/audioware by Audioware.
        self.input_loader |= file.starts_with("r6/input/") && ext == "xml";
        self.audioware |= file.starts_with("r6/audioware/");
        // https://cdn-l-cyberpunk.cdprojektred.com/REDmod-docs.pdf
        self.redmod |= basename == "info.json"
            && file
                .strip_prefix("mods/")
                .is_some_and(|rest| rest.split('/').count() == 2);
    }

    fn scan(root: &Path) -> Self {
        let mut requirements = Self::default();
        let mut dirs = vec![(root.to_path_buf(), String::new())];
        while let Some((dir, prefix)) = dirs.pop() {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.filter_map(|entry| StagedEntry::new(entry.ok()?).ok().flatten()) {
                let relative = format!("{prefix}{}", entry.name.to_lowercase());
                if entry.is_dir {
                    dirs.push((entry.entry.path(), format!("{relative}/")));
                } else {
                    requirements.add(&relative);
                }
            }
        }
        requirements
    }
}

pub(super) fn check(input: &ModCheck<'_>, issues: &mut Vec<Issue>) {
    let requirements = Requirements::scan(input.staging_dir);
    // Framework files keep their release casing, which can differ on disk.
    // game_path matches each component case-insensitively on Linux.
    let has_file = |file: &str| {
        [input.game_root, input.staging_dir]
            .into_iter()
            .chain(input.other_enabled_staging.iter().copied())
            .any(|root| game_path(root, file).is_file())
    };
    // Nexus IDs match the framework links in the Cyberpunk Modding wiki.
    // https://wiki.redmodding.org/cyberpunk-2077-modding/for-mod-creators-theory/core-mods-explained
    for (missing, code, name, id, detail) in [
        (
            requirements.cet && !has_file(CET_ASI),
            "missing-cyber-engine-tweaks",
            "Cyber Engine Tweaks",
            107,
            "This mod uses scripts or settings loaded by Cyber Engine Tweaks. Install or enable Cyber Engine Tweaks before playing.",
        ),
        (
            requirements.redscript && !REDSCRIPT_FILES.iter().all(|file| has_file(file)),
            "missing-redscript",
            "redscript",
            1511,
            "This mod contains scripts that need the redscript compiler. Install or enable redscript before playing.",
        ),
        (
            requirements.red4ext && !RED4EXT_FILES.iter().all(|file| has_file(file)),
            "missing-red4ext",
            "RED4ext",
            2380,
            "This mod includes files that Cyberpunk loads through RED4ext. Install or enable RED4ext before playing.",
        ),
        (
            requirements.archive_xl && !has_file(ARCHIVE_XL_DLL),
            "missing-archivexl",
            "ArchiveXL",
            4198,
            "This mod asks ArchiveXL to load extra game assets. Install or enable ArchiveXL before playing.",
        ),
        (
            requirements.tweak_xl && !has_file(TWEAK_XL_DLL),
            "missing-tweakxl",
            "TweakXL",
            4197,
            "This mod contains game data changes that TweakXL loads. Install or enable TweakXL before playing.",
        ),
        (
            requirements.input_loader && !has_file(INPUT_LOADER_DLL),
            "missing-input-loader",
            "Input Loader",
            4575,
            "This mod adds key bindings that Input Loader reads. Install or enable Input Loader, or its keys won't work.",
        ),
        (
            requirements.audioware && !has_file(AUDIOWARE_DLL),
            "missing-audioware",
            "Audioware",
            12001,
            "This mod adds sounds that Audioware plays. Install or enable Audioware before playing.",
        ),
    ] {
        if missing {
            issues.push(
                Issue::new(
                    code,
                    Severity::Warning,
                    &format!("{} needs {name}", input.mod_name),
                    detail,
                )
                .shared(
                    format!("Mods need {name}"),
                    format!("These mods load through {name}. Install or enable {name} before playing."),
                )
                .with_fix(Fix::OpenNexusMod {
                    domain: input.game.nexus_domain.clone(),
                    mod_id: id,
                    name: name.into(),
                }),
            );
        }
    }

    if requirements.redmod {
        issues.push(Issue::new(
            "redmod-deploy-required",
            Severity::Info,
            "This mod uses REDmod",
            "Install the free REDmod DLC if needed. Turn on Enable Mods in the game's launcher and launch from there so it can prepare the mod for Cyberpunk to load.",
        ).shared(
            "These mods use REDmod",
            "Install the free REDmod DLC if needed. Turn on Enable Mods in the game's launcher and launch from there so it can prepare the mods for Cyberpunk to load.",
        ));
    }
}

pub(super) fn archive_override_issues(pairs: &[crate::ArchiveOverride]) -> Vec<Issue> {
    pairs
        .iter()
        .filter(|pair| pair.files > 0 && pair.winner != pair.loser)
        .map(|pair| {
            let files = if pair.files == 1 {
                "1 file".to_string()
            } else {
                format!("{} files", pair.files)
            };
            Issue::new(
                "archive-resource-override",
                Severity::Warning,
                &format!("{} overrides {files} from {}", pair.winner, pair.loser),
                format!(
                    "Both mods change the same files. Cyberpunk keeps the copy from the archive that loads first ({}). The copies in {} do nothing. Drag the archives on the Load order page if you want {} to win.",
                    pair.winner, pair.loser, pair.loser
                ),
            )
        })
        .collect()
}

#[cfg(test)]
mod override_tests {
    use super::*;

    #[test]
    fn override_warning_names_the_first_mod() {
        let issues = archive_override_issues(&[
            crate::ArchiveOverride { winner: "Zebra Clothes".into(), loser: "Alpha Clothes".into(), files: 1 },
            crate::ArchiveOverride { winner: "Alpha Clothes".into(), loser: "Neon Signs".into(), files: 12 },
            crate::ArchiveOverride { winner: "Same".into(), loser: "Same".into(), files: 4 },
        ]);
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].code, "archive-resource-override");
        assert_eq!(issues[0].severity, Severity::Warning);
        assert_eq!(issues[0].title, "Zebra Clothes overrides 1 file from Alpha Clothes");
        assert!(issues[0].detail.contains("loads first (Zebra Clothes)"));
        assert_eq!(issues[1].title, "Alpha Clothes overrides 12 files from Neon Signs");
    }
}
