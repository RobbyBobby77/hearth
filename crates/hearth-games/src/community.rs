//! Reviewed, shareable definitions. Only built-in presets choose destinations.
//! Lethal Company: https://steamdb.info/app/1966720/config/
//! https://www.nexusmods.com/lethalcompany/mods/42
use hearth_core::install_rules::{
    Framework, InstallLocation, InstallRule, InstallRules, RuleMatch, RuleTarget, StripFolders,
};
use hearth_core::{DeployTarget, GameDef, GameFamily, GameId, GameSupport, StoreIds};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    domain: String,
    name: String,
    steam: u32,
    epic: Option<String>,
    gog: Option<String>,
    xbox: Option<String>,
    executable: String,
    layout: Layout,
    unreal_project: Option<String>,
    #[serde(default)]
    io_store: bool,
    #[serde(default)]
    pak_root: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Layout {
    Bepinex,
    MelonLoader,
    UnityPlugins,
    ReFramework,
    Unreal,
    UnrealPak,
    Ue4ss,
    Asi,
}

// Catalog paths are portable Windows paths, even when checked on Linux.
// Only a project prefix is configurable. Presets own the destination suffix.
fn safe_segment(value: &str) -> bool {
    let stem = value
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !value.is_empty()
        && !value.starts_with([' ', '.'])
        && !value.ends_with([' ', '.'])
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" ,._-'()".contains(&c))
        && !matches!(stem.as_str(), "CON" | "AUX" | "PRN" | "NUL")
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        })
}

fn rule(
    matcher: RuleMatch,
    strip: StripFolders,
    path: &str,
    framework: Option<Framework>,
) -> InstallRule {
    InstallRule {
        priority: 10,
        matcher,
        target: RuleTarget::Fixed(InstallLocation {
            base: DeployTarget::GameRoot,
            path: path.into(),
        }),
        strip,
        framework,
    }
}

fn loose(ext: &str, path: &str, framework: Option<Framework>) -> InstallRule {
    rule(
        RuleMatch::Extension(ext.into()),
        StripFolders::FileParent,
        path,
        framework,
    )
}

fn plugin_tree(path: &str, framework: Framework) -> InstallRule {
    rule(
        RuleMatch::PluginDll,
        StripFolders::Through(path.rsplit('/').next().unwrap_or(path).into()),
        path,
        Some(framework),
    )
}

impl Definition {
    fn game(self) -> Option<GameDef> {
        let unreal = matches!(
            self.layout,
            Layout::UnrealPak | Layout::Ue4ss | Layout::Unreal
        );
        if self.domain.is_empty()
            || !self
                .domain
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            || self.name.trim().is_empty()
            || self.steam == 0
            || self
                .epic
                .as_ref()
                .is_some_and(|id| id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
            || self
                .gog
                .as_ref()
                .is_some_and(|id| id.parse::<u64>().unwrap_or_default() == 0)
            || self
                .xbox
                .as_ref()
                .is_some_and(|id| !unreal || !safe_segment(id) || !id.contains('.'))
            || !self.executable.to_ascii_lowercase().ends_with(".exe")
            || !self.executable.split('/').all(safe_segment)
            || ((self.io_store || self.pak_root)
                && !matches!(self.layout, Layout::UnrealPak | Layout::Unreal))
            || (!unreal && (self.executable.contains('/') || self.unreal_project.is_some()))
        {
            return None;
        }
        let (content, binaries) = match self.unreal_project {
            Some(project) if project.split('/').all(safe_segment) => {
                (format!("{project}/"), format!("{project}/Binaries/Win64/"))
            }
            Some(_) => return None,
            None => (String::new(), String::new()),
        };
        let paks = format!("{content}Content/Paks");
        let pak = || {
            let destination = if self.pak_root {
                paks.clone()
            } else {
                format!("{paks}/~mods")
            };
            rule(
                RuleMatch::UnrealPak {
                    io_store: self.io_store,
                },
                StripFolders::FileParent,
                &destination,
                None,
            )
        };
        let ue4ss = || {
            rule(
                RuleMatch::TopFolder("Mods".into()),
                StripFolders::Through("Mods".into()),
                &format!("{binaries}ue4ss/Mods"),
                Some(Framework::UE4SS),
            )
        };
        let rules = match self.layout {
            Layout::Bepinex => vec![loose("dll", "BepInEx/plugins", Some(Framework::BepInEx))],
            Layout::MelonLoader => vec![loose("dll", "Mods", Some(Framework::MelonLoader))],
            Layout::UnityPlugins => vec![
                plugin_tree("BepInEx/plugins", Framework::BepInEx),
                plugin_tree("Mods", Framework::MelonLoader),
            ],
            Layout::ReFramework => vec![loose(
                "lua",
                "reframework/autorun",
                Some(Framework::REFramework),
            )],
            Layout::UnrealPak => vec![pak()],
            Layout::Ue4ss => vec![ue4ss()],
            Layout::Unreal => vec![pak(), ue4ss()],
            Layout::Asi => vec![loose("asi", ".", Some(Framework::AsiLoader))],
        };
        Some(GameDef {
            id: GameId::new(&self.domain),
            name: self.name,
            nexus_domain: self.domain,
            family: GameFamily::Generic,
            support: GameSupport::Community,
            store_ids: StoreIds {
                steam: vec![self.steam],
                epic: self.epic.into_iter().collect(),
                gog: self.gog.into_iter().collect(),
                xbox: self.xbox.into_iter().collect(),
            },
            executable: self.executable,
            // A launcher can be shared by unrelated games. Verify the project
            // before letting an install create a mod directory beneath it.
            required_files: if unreal { vec![paks] } else { vec![] },
            mod_dir: String::new(),
            install_rules: InstallRules {
                rules,
                ..Default::default()
            },
            script_extender: None,
            local_app_data_dir: None,
            my_games_dir: None,
        })
    }
}

const PACK: &str = include_str!("community.json");

pub(crate) fn games() -> Vec<GameDef> {
    serde_json::from_str::<Vec<Definition>>(PACK)
        .unwrap_or_default()
        .into_iter()
        .filter_map(Definition::game)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_definition_is_valid() {
        let defs: Vec<Definition> = serde_json::from_str(PACK).unwrap();
        assert_eq!(defs.len(), 150);
        let domains: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tools/vortex-import/nexus-domains.json"
        ))
        .unwrap();
        let catalog = crate::builtin_games();
        for def in &defs {
            assert!(
                domains["domains"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|id| id == &def.domain)
            );
            assert_eq!(
                catalog
                    .iter()
                    .filter(|g| g.store_ids.steam.contains(&def.steam))
                    .count(),
                1,
                "{}",
                def.domain
            );
            let game = crate::find_game(&GameId::new(&def.domain)).unwrap();
            let temp = tempfile::tempdir().unwrap();
            assert!(!crate::verify_install(&game, temp.path()));
            let exe = temp.path().join(&def.executable);
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, []).unwrap();
            if let Some(project) = &def.unreal_project {
                assert!(!crate::verify_install(&game, temp.path()), "{}", def.domain);
                std::fs::create_dir_all(temp.path().join(project).join("Content/Paks")).unwrap();
            }
            assert!(crate::verify_install(&game, temp.path()), "{}", def.domain);
        }
        assert_eq!(defs.len(), games().len());
        for layout in [
            "bepinex",
            "melon_loader",
            "re_framework",
            "unreal_pak",
            "ue4ss",
            "asi",
        ] {
            let mut def: Definition = serde_json::from_str::<Vec<Definition>>(PACK)
                .unwrap()
                .into_iter()
                .find(|d| d.domain == "lethalcompany")
                .unwrap();
            def.layout = serde_json::from_value(serde_json::json!(layout)).unwrap();
            let game = def.game().unwrap();
            assert_eq!(game.support, GameSupport::Community);
            let rule = &game.install_rules.rules[0];
            let target = game.install_rules.location(&rule.target).unwrap();
            assert_eq!(target.base, DeployTarget::GameRoot);
            assert_eq!(
                target.path,
                match layout {
                    "bepinex" => "BepInEx/plugins",
                    "melon_loader" => "Mods",
                    "re_framework" => "reframework/autorun",
                    "unreal_pak" => "Content/Paks/~mods",
                    "ue4ss" => "ue4ss/Mods",
                    "asi" => ".",
                    _ => unreachable!(),
                }
            );
            assert_eq!(rule.framework.is_some(), layout != "unreal_pak");
        }
    }
    fn unreal_definition(project: &str) -> Definition {
        Definition {
            name: "Example".into(),
            domain: "example".into(),
            steam: 1,
            epic: None,
            gog: None,
            xbox: None,
            executable: "Build/Sample/Binaries/Win64/Sample-Win64-Shipping.exe".into(),
            layout: Layout::Unreal,
            unreal_project: Some(project.into()),
            io_store: false,
            pak_root: false,
        }
    }

    #[test]
    fn unreal_project_keeps_paks_and_scripts_in_distinct_trees() {
        let game = unreal_definition("Build/Sample").game().unwrap();
        let rules = &game.install_rules;
        let targets: Vec<_> = rules
            .rules
            .iter()
            .map(|r| {
                (
                    rules.location(&r.target).unwrap().path.as_str(),
                    r.framework,
                )
            })
            .collect();
        assert_eq!(
            targets,
            [
                ("Build/Sample/Content/Paks/~mods", None),
                (
                    "Build/Sample/Binaries/Win64/ue4ss/Mods",
                    Some(Framework::UE4SS)
                ),
            ]
        );
        let temp = tempfile::tempdir().unwrap();
        let exe = temp.path().join(&game.executable);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(exe, []).unwrap();
        std::fs::create_dir_all(temp.path().join("Build/Sample/Content/Paks")).unwrap();
        assert!(crate::verify_install(&game, temp.path()));
    }

    #[test]
    fn rejects_unsafe_project_and_executable_paths() {
        for path in [
            "", "/root", "../up", "c:/game", "a//b", "a/./b", "a/.. /b", "a\\b", "dir.", "NUL.txt",
            "COM1", "x:stream", "dir ", "a/*",
        ] {
            assert!(unreal_definition(path).game().is_none(), "{path}");
            let mut def = unreal_definition("Sample");
            def.executable = format!("{path}/Game.exe");
            assert!(def.game().is_none(), "{path}");
        }
        let mut def = unreal_definition("Sample");
        def.layout = Layout::Bepinex;
        def.executable = "Game.exe".into();
        assert!(def.game().is_none());
    }

    #[test]
    fn additional_store_ids_are_unique_and_xbox_requires_the_right_game() {
        let games = games();
        for (count, ids) in [
            (
                35,
                games
                    .iter()
                    .flat_map(|g| &g.store_ids.epic)
                    .collect::<Vec<_>>(),
            ),
            (21, games.iter().flat_map(|g| &g.store_ids.gog).collect()),
            (41, games.iter().flat_map(|g| &g.store_ids.xbox).collect()),
        ] {
            assert_eq!(ids.len(), count);
            assert_eq!(
                ids.into_iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                count
            );
        }
        let game = crate::find_game(&GameId::new("manorlords")).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::write(root.join("gamelaunchhelper.exe"), "").unwrap();
        std::fs::create_dir_all(root.join("ManorLords/Content/Paks")).unwrap();
        for (name, valid) in [("Example.Other", false), ("HoodedHorse.ManorLords", true)] {
            std::fs::write(
                root.join("appxmanifest.xml"),
                format!(r#"<Package><Identity Name="{name}"/></Package>"#),
            )
            .unwrap();
            assert_eq!(crate::verify_install(&game, root), valid);
        }
        std::fs::remove_dir(root.join("ManorLords/Content/Paks")).unwrap();
        assert!(!crate::verify_install(&game, root));
    }

    #[test]
    fn no_commands_or_external_executables() {
        assert!(
            serde_json::from_str::<Vec<Definition>>(
                &PACK.replace("\"steam\"", "\"run\":\"bad\",\"steam\"")
            )
            .is_err()
        );
        let mut def: Definition = serde_json::from_str::<Vec<Definition>>(PACK)
            .unwrap()
            .remove(0);
        def.executable = "../outside.exe".into();
        assert!(def.game().is_none());
    }
}
