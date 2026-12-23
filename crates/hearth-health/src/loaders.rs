//! Check the installed files and enabled staging roots before and after deploy.
use crate::{Fix, Issue, ModCheck, Severity};
use hearth_core::paths::game_path;
use std::path::Path;
use walkdir::WalkDir;

pub(super) fn check(input: &ModCheck<'_>, issues: &mut Vec<Issue>) {
    let root = input.staging_dir;
    let present = |file: &str| {
        std::iter::once(input.game_root)
            .chain(std::iter::once(root))
            .chain(input.other_enabled_staging.iter().copied())
            .any(|dir| game_path(dir, file).is_file())
    };
    match input.game.id.as_str() {
        "monsterhunterworld" => {
            if has_extension(&game_path(root, "nativePC/plugins"), "dll", 8)
                && !["loader.dll", "loader-config.json", "dinput8.dll"]
                    .iter()
                    .all(|name| present(name))
            {
                issues.push(Issue::new(
                    "missing-stracker", Severity::Warning, "Plugins need Stracker’s Loader",
                    "Install the complete loader beside MonsterHunterWorld.exe, including loader.dll, loader-config.json and dinput8.dll.",
                ).with_fix(Fix::OpenNexusMod {
                    domain: input.game.nexus_domain.clone(),
                    mod_id: 1982,
                    name: "Stracker’s Loader".into(),
                }));
            }
            if has_extension(root, "ini", 1)
                && !game_path(input.game_root, "reshade-shaders").is_dir()
                && !present("ReShade.ini")
            {
                issues.push(Issue::new(
                    "check-reshade", Severity::Info, "Check that ReShade is installed",
                    "This preset needs ReShade. Install it for the game and select this preset in its overlay.",
                ));
            }
        }
        "reddeadredemption2" => {
            let lml = game_path(root, "lml").is_dir();
            if lml && !present("vfs.asi") {
                issues.push(Issue::new(
                    "missing-lml",
                    Severity::Warning,
                    "This mod needs Lenny’s Mod Loader",
                    "Install the ModLoader folder from Lenny’s Mod Loader beside RDR2.exe.",
                ));
            }
            let asi = has_extension(root, "asi", 1);
            if asi || lml {
                if !present("dinput8.dll") && !present("version.dll") {
                    issues.push(Issue::new(
                        "missing-asi-loader",
                        Severity::Warning,
                        "Install an ASI loader",
                        "Install one compatible ASI loader beside RDR2.exe. Use only one loader.",
                    ));
                }
                if !present("ScriptHookRDR2.dll") && !game_path(root, "vfs.asi").is_file() && asi {
                    issues.push(Issue::new(
                        "check-script-hook", Severity::Info, "Check the plugin’s Script Hook requirements",
                        "If this ASI plugin requires Script Hook RDR2, install ScriptHookRDR2.dll beside RDR2.exe.",
                    ));
                }
            }
            let detail = "Remove all deployed mods and any manually installed loaders before joining Red Dead Online.";
            issues.push(
                Issue::new(
                    "rdr2-story-mode",
                    Severity::Warning,
                    "Use mods in Story Mode only",
                    detail,
                )
                .shared("Use mods in Story Mode only", detail),
            );
        }
        _ => {}
    }
}

fn has_extension(root: &Path, extension: &str, depth: usize) -> bool {
    WalkDir::new(root)
        .follow_root_links(false)
        .max_depth(depth)
        .into_iter()
        .flatten()
        .any(|entry| {
            entry.file_type().is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        })
}
