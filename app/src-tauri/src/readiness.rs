//! Read existing loader markers and version resources without running them.
use crate::ctx::{ActiveGame, Ctx};
use crate::error::{CmdError, CmdResult};
use crate::health::finding;
use hearth_core::file_version::{file_version, to_string};
use hearth_core::install_rules::{Framework, RuleMatch};
use hearth_core::{GameDef, GameSupport};
use hearth_health::{Issue, Severity};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::State;

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    pub order_paks: bool,
    pub activate_scripts: bool,
}

#[derive(Clone, Serialize)]
struct Loader {
    name: &'static str,
    found: bool,
    version: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Readiness {
    game_version: Option<String>,
    report: Option<bool>,
    changed: bool,
    #[serde(skip)]
    snapshot: Snapshot,
    loaders: Vec<Loader>,
    can_order: bool,
    can_activate: bool,
    options: Options,
}

// Layout sources for these titles flag signature checks. Keep in sync
// with the game list. File deployment cannot establish online safety.
const SIGNED: &[&str] = &[
    "beastofreincarnation",
    "blackmythwukong",
    "dragonballsparkingzero",
    "fatekeeper",
    "frostpunk2",
    "hellisus",
    "lostsoulaside",
    "mandragorawhispersofthewitchtree",
    "metaleden",
    "mortalkombat",
    "myheroacademiaallsjustice",
    "wuchangfallenfeathers",
];

fn capabilities(game: &GameDef) -> (bool, bool) {
    if game.support != GameSupport::Community {
        return (false, false);
    }
    let rules = &game.install_rules;
    let pak = rules.rules.iter().any(|r| {
        matches!(r.matcher, RuleMatch::UnrealPak { .. })
            && rules
                .location(&r.target)
                .is_some_and(|loc| loc.path.ends_with("/~mods"))
    });
    let scripts = rules
        .rules
        .iter()
        .any(|r| r.framework == Some(Framework::UE4SS));
    (pak, scripts)
}

pub(crate) fn options_key(profile: i64) -> String {
    format!("unreal.options.{profile}")
}

pub(crate) fn options(ctx: &Ctx, active: &ActiveGame) -> CmdResult<Options> {
    Ok(ctx
        .store()
        .get_setting(&options_key(active.profile))?
        .unwrap_or_default())
}

#[tauri::command]
pub async fn unreal_options(
    ctx: State<'_, Ctx>,
    game: String,
    profile: i64,
    options: Options,
) -> CmdResult<()> {
    let _guard = ctx.deploy_lock.lock().await;
    let active = ctx.active()?;
    let (pak, scripts) = capabilities(&active.def);
    if active.profile != profile
        || active.def.id.as_str() != game
        || !(pak || scripts)
        || (options.order_paks && !pak)
        || (options.activate_scripts && !scripts)
    {
        return Err(CmdError::user(
            "The game or profile changed. Open Setup health again.",
        ));
    }
    if crate::deploy::mods_removed(&ctx.store(), &active.def.id) {
        return Err(CmdError::user(
            "Deploy your mods before changing Unreal options.",
        ));
    }
    let old = self::options(&ctx, &active)?;
    ctx.store().set_setting(&options_key(profile), &options)?;
    if let Err(error) = crate::deploy::run_locked(&ctx, &active, None).await {
        ctx.store().set_setting(&options_key(profile), &old)?;
        return Err(error);
    }
    Ok(())
}

pub(crate) fn xbox_redirect(game: &GameDef, root: &Path) -> Option<(PathBuf, PathBuf)> {
    if game.store_ids.xbox.is_empty() || !root.join("gamelaunchhelper.exe").is_file() {
        return None;
    }
    let rules = &game.install_rules;
    let rule = rules
        .rules
        .iter()
        .find(|r| r.framework == Some(Framework::UE4SS))?;
    let location = rules.location(&rule.target)?;
    let path = |xbox| PathBuf::from(Framework::UE4SS.directory(location, xbox));
    Some((path(false), path(true)))
}

fn loaders(game: &GameDef, root: &Path, issues: &mut Vec<Issue>) -> Vec<Loader> {
    let xbox = xbox_redirect(game, root).is_some();
    let mut loaders = Vec::new();
    for rule in &game.install_rules.rules {
        let Some(framework) = rule.framework else {
            continue;
        };
        let (name, markers, _) = framework.details();
        if loaders.iter().any(|l: &Loader| l.name == name) {
            continue;
        }
        let Some(loc) = game.install_rules.location(&rule.target) else {
            continue;
        };
        let dir = root.join(framework.directory(loc, xbox));
        let found: Vec<_> = markers
            .iter()
            .map(|path| dir.join(path))
            .filter(|p| p.is_file())
            .collect();
        let version = found.first().and_then(|p| file_version(p)).map(to_string);
        if framework == Framework::UE4SS && !found.is_empty() && !dir.join(markers[0]).is_file() {
            issues.push(finding("ue4ss-layout",Severity::Warning,"Check the UE4SS version".into(),
                "Only the older UE4SS folder layout was found. Check that your loader reads ue4ss/Mods before using script mods."));
        }
        if framework == Framework::BepInEx && found.len() > 1 {
            issues.push(finding("bepinex-mixed",Severity::Warning,"Check the BepInEx installation".into(),
                "Both BepInEx core layouts are present. Check which version the mod requires and follow its clean install instructions."));
        }
        loaders.push(Loader {
            name,
            found: !found.is_empty(),
            version,
        });
    }
    if ["MelonLoader", "BepInEx"]
        .iter()
        .all(|name| loaders.iter().any(|l| l.name == *name && l.found))
    {
        issues.push(finding("unity-loaders", Severity::Warning,"Two Unity loaders were found".into(),
            "Check which loader your enabled mods need. Using both can prevent plugins from loading."));
    }
    loaders
}

// The report stays in the local store. Never send mod metadata or paths
// from the snapshot to the webview or to the assistant.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Snapshot {
    version: Option<String>,
    mods: Vec<(i64, i64, i64, Option<String>)>,
    loaders: Vec<(String, bool, Option<String>)>,
    options: (bool, bool),
    removed: bool,
}

impl Snapshot {
    fn capture(
        ctx: &Ctx,
        active: &ActiveGame,
        version: Option<String>,
        loaders: &[Loader],
        options: Options,
    ) -> CmdResult<Self> {
        let store = ctx.store();
        let rows = store.profile_mods(active.profile)?;
        let enabled: std::collections::HashMap<_, _> = rows
            .into_iter()
            .filter(|r| r.enabled)
            .map(|r| (r.mod_id, r.priority))
            .collect();
        let mut mods: Vec<_> = store
            .mods_for_game(&active.def.id)?
            .into_iter()
            .filter_map(|m| Some((m.id, *enabled.get(&m.id)?, m.installed_at, m.version)))
            .collect();
        mods.sort_unstable();
        Ok(Self {
            version,
            mods,
            loaders: loaders
                .iter()
                .map(|l| (l.name.to_owned(), l.found, l.version.clone()))
                .collect(),
            options: (options.order_paks, options.activate_scripts),
            removed: crate::deploy::mods_removed(&store, &active.def.id),
        })
    }
}

pub(crate) fn report_key(game: &hearth_core::GameId, profile: i64) -> String {
    format!("compatibility.{}.{profile}", game.as_str())
}

#[tauri::command]
pub async fn record_compatibility(
    ctx: State<'_, Ctx>,
    game: String,
    profile: i64,
    works: bool,
) -> CmdResult<()> {
    let _guard = ctx.deploy_lock.lock().await;
    let active = ctx.active()?;
    let stale =
        || CmdError::user("The setup changed. Check this profile again before saving a report.");
    if active.profile != profile || active.def.id.as_str() != game {
        return Err(stale());
    }
    let previous = crate::health::readiness(&ctx, &active).ok_or_else(stale)?;
    let current = inspect(&ctx, &active, &mut vec![])?;
    if previous.snapshot != current.snapshot {
        return Err(stale());
    }
    ctx.store()
        .set_setting(&report_key(&active.def.id, active.profile), &(current.snapshot, Some(works)))?;
    crate::health::check_setup(&ctx).await;
    Ok(())
}

fn version_warnings(saved: &Snapshot, current: &Snapshot, issues: &mut Vec<Issue>) {
    if let (Some(before), Some(after)) = (&saved.version, &current.version)
        && before != after
    {
        issues.push(finding(
            "game-version-changed",
            Severity::Warning,
            "The game executable changed version".into(),
            "Check loader and mod compatibility after the update. Test the profile, then record how it ran in Setup health.",
        ));
    }
    for (name, _, version) in &current.loaders {
        let Some((_, _, Some(old))) = saved.loaders.iter().find(|(n, _, _)| n == name) else {
            continue;
        };
        if let Some(new) = version
            && old.split('.').next() != new.split('.').next()
        {
            issues.push(finding(
                &format!("loader-version-{}",name.to_ascii_lowercase()),
                Severity::Warning,
                format!("{name} changed major version"),
                "Check that your plugins support this loader version before playing. Record a new result after testing.",
            ));
        }
    }
}

pub(crate) fn inspect(
    ctx: &Ctx,
    active: &ActiveGame,
    issues: &mut Vec<Issue>,
) -> CmdResult<Readiness> {
    let game = &active.def;
    let root = &active.install.path;
    let (can_order, can_activate) = capabilities(game);
    let exe = hearth_games::game_executable(game, root);
    // The shared Xbox helper has its own version, unrelated to the game.
    let game_version = if exe
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("gamelaunchhelper.exe"))
    {
        None
    } else {
        file_version(&exe).map(to_string)
    };
    let loaders = loaders(game, root, issues);
    let options = options(ctx, active)?;
    let snapshot = Snapshot::capture(ctx, active, game_version.clone(), &loaders, options)?;
    if game.support == GameSupport::Community
        && SIGNED.contains(&game.id.as_str())
        && !snapshot.removed
        && !snapshot.mods.is_empty()
    {
        issues.push(finding(
            "signed-content",
            Severity::Warning,
            "This game checks content signatures".into(),
            "The game may reject modified files. Check the game's rules and use only permitted mods and modes.",
        ));
    }
    let key = report_key(&active.def.id, active.profile);
    let mut report = None;
    let mut changed = false;
    if let Some((saved, result)) = ctx.store().get_setting::<(Snapshot, Option<bool>)>(&key)? {
        if saved == snapshot {
            report = result
        } else {
            changed = result.is_some()
        }
        version_warnings(&saved, &snapshot, issues);
    } else {
        ctx.store().set_setting(&key, &(&snapshot, None::<bool>))?;
    }
    Ok(Readiness {
        game_version,
        report,
        changed,
        snapshot,
        loaders,
        can_order,
        can_activate,
        options,
    })
}

/// Create one independent source per marker so hard links never tie two
/// mods together. The deployment journal owns the game-side copies.
pub(crate) fn activate(
    input: &mut hearth_deploy::DeployInput,
    plan: &hearth_deploy::DeployPlan,
    previous: Option<&hearth_deploy::Manifest>,
    temp: &Path,
) -> CmdResult<Option<tempfile::TempDir>> {
    use hearth_core::{DeployTarget, ModId};
    use std::collections::HashSet;
    let key = |p: &Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
    let owned: HashSet<_> = previous
        .into_iter()
        .flat_map(|m| m.files())
        .filter(|f| f.mod_id == ModId::MIN)
        .map(|f| key(&f.rel_path))
        .collect();
    let mut taken: HashSet<_> = plan.winners().iter().map(|f| key(&f.rel_path)).collect();
    let mut sources = None;
    for file in plan.winners() {
        if file.target != DeployTarget::GameRoot {
            continue;
        }
        let path = key(&file.rel_path);
        if !(path.ends_with("/scripts/main.lua") || path.ends_with("/dlls/main.dll")) {
            continue;
        }
        let Some(folder) = file.rel_path.parent().and_then(Path::parent) else {
            continue;
        };
        if !folder
            .parent()
            .is_some_and(|p| key(p).ends_with("/ue4ss/mods") || key(p) == "ue4ss/mods")
        {
            continue;
        }
        let marker = folder.join("enabled.txt");
        let id = key(&marker);
        if !taken.insert(id.clone())
            || (!owned.contains(&id) && input.game_root.join(&marker).try_exists()?)
        {
            continue;
        }
        if sources.is_none() {
            std::fs::create_dir_all(temp)?;
            sources = Some(tempfile::tempdir_in(temp)?);
        }
        if let Some(dir) = &sources {
            let source = dir.path().join(input.generated.len().to_string());
            std::fs::File::create_new(&source)?;
            input.generated.push(hearth_deploy::GeneratedFile {
                rel_path: marker,
                target: DeployTarget::GameRoot,
                source,
            });
        }
    }
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activation_preserves_existing_markers_and_skips_libraries() {
        use hearth_core::DeployTarget;
        use hearth_deploy::{DeployInput, DeployMod, plan};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("game");
        let staging = temp.path().join("staging");
        let mods = Path::new("Project/Binaries/Win64/ue4ss/Mods");
        for (dir, relative) in [
            (&root, "Manual/enabled.txt"),
            (&staging, "Manual/Scripts/main.lua"),
            (&staging, "Bundled/Scripts/main.lua"),
            (&staging, "Bundled/enabled.txt"),
            (&staging, "Library/Scripts/extra.lua"),
            (&staging, "Example/Dlls/main.dll"),
            (&staging, "Example/Scripts/main.lua"),
        ] {
            let path = dir.join(mods).join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "original").unwrap();
        }
        let mut input = DeployInput {
            game_root: root.clone(),
            mod_dir: PathBuf::new(),
            mods: vec![DeployMod {
                id: 1,
                name: "Example".into(),
                staging_dir: staging,
                target: DeployTarget::GameRoot,
            }],
            generated: vec![],
        };
        let initial = plan(&input).unwrap();
        let _sources = activate(&mut input, &initial, None, temp.path()).unwrap();
        assert_eq!(input.generated.len(), 1);
        assert_eq!(
            input.generated[0].rel_path,
            mods.join("Example/enabled.txt")
        );
        assert!(!root.join(mods).join("Example/enabled.txt").exists());
        assert_eq!(
            std::fs::read(root.join(mods).join("Manual/enabled.txt")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn signed_games_match_the_documented_sources() {
        let docs = include_str!("../../../docs/community-games.md");
        let rows: Vec<_> = docs
            .lines()
            .filter(|line| line.starts_with('|') && line.contains("Signature checks"))
            .collect();
        assert_eq!(SIGNED.len(), rows.len());
        for domain in SIGNED {
            assert!(
                rows.iter()
                    .any(|row| row.contains(&format!("nexusmods.com/{domain})")))
            );
        }
    }

    #[test]
    fn version_changes_need_known_evidence() {
        let saved = Snapshot {
            version: Some("1.0.0.0".into()),
            mods: vec![],
            loaders: vec![("BepInEx".into(), true, Some("5.1.0.0".into()))],
            options: (false, false),
            removed: false,
        };
        let mut current = saved.clone();
        current.version = None;
        current.loaders[0].2 = Some("5.2.0.0".into());
        let mut issues = vec![];
        version_warnings(&saved, &current, &mut issues);
        assert!(issues.is_empty());
        current.version = Some("1.1.0.0".into());
        current.loaders[0].2 = Some("6.0.0.0".into());
        version_warnings(&saved, &current, &mut issues);
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[1].code, "loader-version-bepinex");
    }

    #[test]
    fn markers_distinguish_legacy_and_xbox_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let game = hearth_games::find_game(&hearth_core::GameId::new("manorlords")).unwrap();
        let mut issues = vec![];
        assert!(!loaders(&game, root, &mut issues)[0].found);
        std::fs::write(root.join("gamelaunchhelper.exe"), "").unwrap();
        let (source, target) = xbox_redirect(&game, root).unwrap();
        assert!(source.ends_with("Binaries/Win64"));
        assert!(target.ends_with("Binaries/WinGDK"));
        std::fs::create_dir_all(root.join(&target)).unwrap();
        std::fs::write(root.join(&target).join("UE4SS.dll"), "").unwrap();
        assert!(loaders(&game, root, &mut issues)[0].found);
        assert_eq!(issues[0].code, "ue4ss-layout");
    }
}
