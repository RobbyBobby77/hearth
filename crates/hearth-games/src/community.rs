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
    executable: String,
    layout: Layout,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Layout {
    Bepinex,
    MelonLoader,
    ReFramework,
    UnrealPak,
    Ue4ss,
    Asi,
}

impl Definition {
    fn game(self) -> Option<GameDef> {
        if self.domain.is_empty()
            || !self
                .domain
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            || self.name.trim().is_empty()
            || self.steam == 0
            || !self.executable.to_ascii_lowercase().ends_with(".exe")
            || self.executable.contains(['/', '\\', ':'])
        {
            return None;
        }
        let (ext, path, framework) = match self.layout {
            Layout::Bepinex => ("dll", "BepInEx/plugins", Some(Framework::BepInEx)),
            Layout::MelonLoader => ("dll", "Mods", Some(Framework::MelonLoader)),
            Layout::ReFramework => ("lua", "reframework/autorun", Some(Framework::REFramework)),
            Layout::UnrealPak => ("pak", "Content/Paks/~mods", None),
            Layout::Ue4ss => ("lua", "ue4ss/Mods", Some(Framework::UE4SS)),
            Layout::Asi => ("asi", ".", Some(Framework::AsiLoader)),
        };
        // UE4SS looks for Mods/<name>/Scripts/main.lua. Keep that tree intact.
        let (matcher, strip) = if matches!(self.layout, Layout::Ue4ss) {
            (
                RuleMatch::TopFolder("Mods".into()),
                StripFolders::Through("Mods".into()),
            )
        } else {
            (RuleMatch::Extension(ext.into()), StripFolders::FileParent)
        };
        let rule = InstallRule {
            priority: 10,
            matcher,
            target: RuleTarget::Fixed(InstallLocation {
                base: DeployTarget::GameRoot,
                path: path.into(),
            }),
            strip,
            framework,
        };
        Some(GameDef {
            id: GameId::new(&self.domain),
            name: self.name,
            nexus_domain: self.domain,
            family: GameFamily::Generic,
            support: GameSupport::Community,
            store_ids: StoreIds {
                steam: vec![self.steam],
                ..Default::default()
            },
            executable: self.executable,
            required_files: vec![],
            mod_dir: String::new(),
            install_rules: InstallRules {
                rules: vec![rule],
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
        assert!(!defs.is_empty());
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
                .remove(0);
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
