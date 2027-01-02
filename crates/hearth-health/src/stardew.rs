use crate::{Fix, Issue, ModCheck, Severity};
use hearth_core::{GameStore, stardew::SmapiManifest};
use std::collections::HashSet;
use std::path::Path;
use walkdir::WalkDir;

pub(super) fn check_mod(input: &ModCheck<'_>, issues: &mut Vec<Issue>) {
    let current = manifests(input.staging_dir);
    if current.is_empty() {
        issues.push(Issue::new(
            "smapi-manifest-missing", Severity::Warning, "Firefellow couldn’t read this mod’s manifest",
            "SMAPI looks for a manifest.json in each mod folder. Download the current SMAPI version of this mod and reinstall it.",
        ).shared(
            "Firefellow couldn’t read some mods’ manifests",
            "SMAPI looks for a manifest.json in each mod folder. Download the current SMAPI version of these mods and reinstall them.",
        ));
        return;
    }
    let loader = input.game_root.join("StardewModdingAPI.exe");
    if !loader.is_file() {
        issues.push(Issue::new(
            "smapi-missing", Severity::Warning, "Stardew Valley needs SMAPI to load this mod",
            "Download SMAPI and run its Windows installer. Then start Stardew Valley from Firefellow.",
        ).shared(
            "Stardew Valley needs SMAPI to load these mods",
            "Download SMAPI and run its Windows installer. Then start Stardew Valley from Firefellow.",
        ).with_fix(nexus(2400, "SMAPI")));
    } else if input.store == GameStore::Xbox
        && !is_xbox_smapi_setup(&loader, &input.game_root.join(&input.game.executable))
    {
        // https://stardewvalleywiki.com/Modding:Installing_SMAPI_on_Windows#Xbox_app
        issues.push(Issue::new(
            "smapi-xbox-setup", Severity::Warning, "Finish setting up SMAPI for Xbox",
            "SMAPI is installed, but the Xbox app still starts the original game. Follow the Xbox section of the SMAPI guide, then start Stardew Valley from Firefellow.",
        ).with_fix(Fix::OpenUrl { url: "https://stardewvalleywiki.com/Modding:Installing_SMAPI_on_Windows#Xbox_app".into() }));
    }
    let available: HashSet<_> = manifests(&input.game_root.join(&input.game.mod_dir))
        .into_iter()
        .chain(
            input
                .other_enabled_staging
                .iter()
                .flat_map(|path| manifests(path)),
        )
        .map(|manifest| manifest.id.to_ascii_lowercase())
        .chain(
            current
                .iter()
                .map(|manifest| manifest.id.to_ascii_lowercase()),
        )
        .collect();
    for manifest in current {
        for id in manifest.required {
            if available.contains(&id.to_ascii_lowercase()) {
                continue;
            }
            let (name, fix) = dependency_fix(&id);
            issues.push(
                Issue::new(
                    "smapi-dependency-missing",
                    Severity::Warning,
                    &format!("{} needs {name}", manifest.name),
                    format!(
                        "Install and enable {name} before playing, or turn off {}.",
                        manifest.name
                    ),
                )
                .shared(
                    format!("Mods need {name}"),
                    format!("Install and enable {name} before playing, or turn off the mods that need it."),
                )
                .for_plugin(&id)
                .with_fix(fix),
            );
        }
    }
}

fn manifests(root: &Path) -> Vec<SmapiManifest> {
    WalkDir::new(root)
        .max_depth(16)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0 || !entry.file_name().to_string_lossy().starts_with('.')
        })
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_type().is_file() && entry.file_name().eq_ignore_ascii_case("manifest.json")
        })
        .filter_map(|entry| SmapiManifest::read(entry.path()).ok())
        .collect()
}

fn is_xbox_smapi_setup(loader: &Path, game: &Path) -> bool {
    let size = |path: &Path| std::fs::metadata(path).ok().map(|info| info.len());
    const MAX_EXE: u64 = 8 * 1024 * 1024;
    size(loader).is_some_and(|len| len <= MAX_EXE && size(game) == Some(len))
        && std::fs::read(loader)
            .is_ok_and(|loader| std::fs::read(game).is_ok_and(|game| game == loader))
}

fn dependency_fix(id: &str) -> (String, Fix) {
    match id.to_ascii_lowercase().as_str() {
        // https://github.com/Pathoschild/StardewMods/blob/develop/ContentPatcher/docs/author-guide.md
        "pathoschild.contentpatcher" => ("Content Patcher".into(), nexus(1915, "Content Patcher")),
        _ => {
            let fragment: String = id
                .bytes()
                .filter(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(byte))
                .map(char::from)
                .collect();
            (
                id.into(),
                Fix::OpenUrl {
                    url: format!("https://smapi.io/mods#{fragment}"),
                },
            )
        }
    }
}

fn nexus(mod_id: u64, name: &str) -> Fix {
    Fix::OpenNexusMod {
        domain: "stardewvalley".into(),
        mod_id,
        name: name.into(),
    }
}
