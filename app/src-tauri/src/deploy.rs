//! Deploying the active profile into the game folder.

use crate::ctx::{ActiveGame, AppCtx, ConflictStats, Ctx, blocking, lock};
use crate::dto::DeploySummary;
use crate::error::{CmdError, CmdResult};
use hearth_core::{DeployTarget, GameDef, GameFamily, GameId, ModId, ModRecord, oblivion_remastered as obr};
use hearth_deploy::{DeployInput, DeployMod, Manifest};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, UNIX_EPOCH};
use tauri::State;

static LAST_DEPLOY: Mutex<Option<(GameId, DeploySummary)>> = Mutex::new(None);

pub(crate) fn remember_deploy(game: &GameId, summary: &DeploySummary) {
    *lock(&LAST_DEPLOY) = Some((game.clone(), summary.clone()));
}

pub(crate) fn last_summary(game: &GameId) -> Option<DeploySummary> {
    lock(&LAST_DEPLOY)
        .as_ref()
        .filter(|(id, _)| id == game)
        .map(|(_, summary)| summary.clone())
}

struct Location {
    input: DeployInput,
    manifest: PathBuf,
    backups: PathBuf,
    external: bool,
}

fn manifest_path(ctx: &AppCtx, game: &GameId, external: bool) -> PathBuf {
    let suffix = if external { "-mods.json" } else { ".json" };
    ctx.paths.deploy_manifests().join(format!("{game}{suffix}"))
}

pub(crate) fn last_deployed_at(ctx: &AppCtx, def: &GameDef) -> Option<u64> {
    [false, true]
        .into_iter()
        .filter(|external| !external || def.family == GameFamily::BaldursGate3)
        .filter_map(|external| manifest_path(ctx, &def.id, external).metadata().ok()?.modified().ok())
        .max()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|age| age.as_secs())
}

/// Enabled mods of the active profile, lowest priority first.
fn deploy_input(
    ctx: &AppCtx, active: &ActiveGame, replacement: Option<&ModRecord>, excluded: &HashSet<ModId>,
) -> CmdResult<DeployInput> {
    let store = ctx.store();
    let mods: HashMap<ModId, _> =
        store.mods_for_game(&active.def.id)?.into_iter().map(|m| (m.id, m)).collect();
    let mut rows = store.profile_mods(active.profile)?;
    rows.sort_by_key(|r| r.priority);
    let deploy_mods = rows
        .iter()
        .filter(|r| r.enabled && !excluded.contains(&r.mod_id))
        .filter_map(|r| mods.get(&r.mod_id))
        .map(|m| replacement.filter(|replacement| replacement.id == m.id).unwrap_or(m))
        .filter(|m| m.staging_dir.is_dir())
        .map(|m| DeployMod {
            id: m.id,
            name: m.name.clone(),
            staging_dir: m.staging_dir.clone(),
            target: m.target,
        })
        .collect();
    Ok(DeployInput {
        game_root: active.install.path.clone(),
        mod_dir: PathBuf::from(&active.def.mod_dir),
        mods: deploy_mods,
        generated: Vec::new(),
    })
}

fn locations(
    ctx: &AppCtx, active: &ActiveGame, replacement: Option<&ModRecord>, excluded: &HashSet<ModId>,
) -> CmdResult<Vec<Location>> {
    let name = &active.def.id;
    let backups = ctx.paths.backups(name);
    let mut location = Location {
        input: deploy_input(ctx, active, replacement, excluded)?,
        manifest: manifest_path(ctx, name, false),
        backups: backups.clone(),
        external: false,
    };
    if !matches!(active.def.family, GameFamily::BaldursGate3 | GameFamily::Sims4) {
        return Ok(vec![location]);
    }
    let mod_root = hearth_games::game_external_mods(&active.def, &active.install.path, active.install.store)?
        .ok_or_else(|| crate::error::CmdError::user(format!("Couldn't find the Windows Mods folder for {}.", active.def.name)))?;
    let (mods, root_mods) = location.input.mods.into_iter().partition(|item| item.target == DeployTarget::ModDir);
    location.input.mods = root_mods;
    location.input.mod_dir = PathBuf::new();
    Ok(vec![
        location,
        Location {
            input: DeployInput { game_root: mod_root, mod_dir: PathBuf::new(), mods, generated: Vec::new() },
            manifest: manifest_path(ctx, name, true),
            backups: backups.join("external-mods"),
            external: true,
        },
    ])
}

fn merge_conflicts(out: &mut HashMap<ModId, ConflictStats>, plan: &hearth_deploy::DeployPlan) {
    for c in plan.conflicts() {
        out.entry(c.winner).or_default().overwrites += 1;
        for loser in &c.losers {
            out.entry(*loser).or_default().overwritten_by += 1;
        }
    }
}

type FileKey = (bool, String);

fn file_keys(m: &Manifest) -> HashSet<FileKey> {
    m.files()
        .map(|f| {
            let rel = f.rel_path.to_string_lossy().replace('\\', "/").to_lowercase();
            (f.target == DeployTarget::ModDir, rel)
        })
        .collect()
}

fn is_plugin(rel: &str) -> bool {
    !rel.contains('/')
        && [".esp", ".esm", ".esl"].iter().any(|ext| rel.ends_with(ext))
}

fn deployed_plugins(def: &GameDef, keys: impl IntoIterator<Item = FileKey>) -> Vec<String> {
    let data_prefix = format!("{}/", def.mod_dir.to_ascii_lowercase());
    keys.into_iter().filter_map(|(in_mod_dir, rel)| {
        let name = if in_mod_dir { &rel } else { rel.strip_prefix(&data_prefix)? };
        is_plugin(name).then(|| name.to_owned())
    }).collect()
}

fn plan(input: &DeployInput, family: GameFamily) -> CmdResult<hearth_deploy::DeployPlan> {
    let redirect = (family == GameFamily::OblivionRemastered && obr::is_xbox(&input.game_root))
        .then_some((Path::new(obr::WIN64), Path::new(obr::WINGDK)));
    Ok(hearth_deploy::plan_with_game_root_redirect(input, redirect)?)
}

/// Deploys the active profile. Serialized: concurrent callers wait their turn.
pub async fn run(ctx: Ctx) -> CmdResult<DeploySummary> {
    let _guard = ctx.deploy_lock.lock().await;
    let active = ctx.active()?;
    run_locked(&ctx, &active, None).await
}

pub async fn run_for(ctx: Ctx, active: ActiveGame) -> CmdResult<DeploySummary> {
    let _guard = ctx.deploy_lock.lock().await;
    run_locked(&ctx, &active, None).await
}

pub(crate) async fn run_if_active(ctx: &Ctx, approved: &ActiveGame) -> CmdResult<DeploySummary> {
    let _guard = ctx.deploy_lock.lock().await;
    let active = ctx.active()?;
    if active.def.id != approved.def.id || active.profile != approved.profile
        || active.install.path != approved.install.path
    {
        return Err(CmdError::user("The active game or profile changed before deployment."));
    }
    run_locked(ctx, approved, None).await
}

/// Runs while the caller holds the deployment lock. An update can deploy
/// staged files before making the replacement visible in the database.
pub(crate) async fn run_locked(ctx: &Ctx, active: &ActiveGame, replacement: Option<&ModRecord>) -> CmdResult<DeploySummary> {
    run_locked_with(ctx, active, replacement, HashSet::new()).await
}

pub(crate) async fn run_locked_excluding(ctx: &Ctx, active: &ActiveGame, excluded: HashSet<ModId>) -> CmdResult<DeploySummary> {
    run_locked_with(ctx, active, None, excluded).await
}

async fn run_locked_with(
    ctx: &Ctx, active: &ActiveGame, replacement: Option<&ModRecord>, excluded: HashSet<ModId>,
) -> CmdResult<DeploySummary> {
    let locations = locations(ctx, active, replacement, &excluded)?;
    let check_setup = replacement.is_none() && excluded.is_empty();
    let ctx2 = ctx.clone();
    let family = active.def.family;
    let profile = active.profile;
    let active_game = active.clone();
    let modlist_dir = ctx.paths.temp().join(active.def.id.as_str());
    let started = Instant::now();

    let (summary, added, removed, conflicts) = blocking(move || {
        let mut now = HashSet::new();
        let mut before = HashSet::new();
        let mut conflict_count = 0;
        let mut copied = 0;
        let mut conflicts = HashMap::new();
        let mut preserved = Vec::new();
        for mut location in locations {
            let previous = location.manifest.is_file().then(|| Manifest::load(&location.manifest)).transpose()?;
            let mut generated_source = None;
            if family == GameFamily::RedEngine && !location.external
                && let Some((file, source)) = crate::cyberpunk::modlist_file(
                    &ctx2,
                    profile,
                    &location.input.game_root,
                    &modlist_dir,
                    &location.input.mods,
                    previous.as_ref(),
                )?
            {
                location.input.generated.push(file);
                generated_source = Some(source);
            }
            if family == GameFamily::KingdomCome && !location.external
                && let Some(file) = crate::kingdom_come::order_file(&ctx2, &active_game, &modlist_dir, &excluded)?
            {
                location.input.generated.push(file);
            }
            if family == GameFamily::EldenRing && !location.external
                && let Some(file) = crate::elden_ring::order_file(
                    &ctx2, &active_game, &modlist_dir, &excluded, previous.as_ref(),
                )?
            {
                location.input.generated.push(file);
            }
            let pak_prefixes = if family == GameFamily::HogwartsLegacy && !location.external {
                let order = crate::hogwarts::deploy_order(&ctx2, &active_game, &modlist_dir, &excluded)?;
                location.input.generated.extend(order.generated);
                Some(order.prefixes)
            } else {
                None
            };
            if matches!(family, GameFamily::BaldursGate3 | GameFamily::Sims4)
                && location.input.mods.is_empty() && previous.is_none()
                && !hearth_deploy::has_state(&location.backups)
            {
                continue;
            }
            if location.external {
                std::fs::create_dir_all(&location.input.game_root)?;
            }
            let mut plan = plan(&location.input, family)?;
            if let Some(prefixes) = pak_prefixes {
                plan.prefix_pak_folders(&prefixes)?;
            }
            let manifest = hearth_deploy::deploy(&plan, previous.as_ref(), &location.backups, ctx2.progress_sink())?;
            if let Some(dir) = location.manifest.parent() {
                std::fs::create_dir_all(dir)?;
            }
            drop(generated_source);
            manifest.save(&location.manifest)?;
            let keys = file_keys(&manifest);
            if family == GameFamily::BaldursGate3 && location.external {
                let names = keys.iter().map(|(_, name)| name.clone()).collect();
                crate::baldurs_gate_3::sync(&ctx2, manifest.game_root(), &names)?;
            }
            now.extend(keys);
            before.extend(previous.as_ref().map(file_keys).unwrap_or_default());
            copied += manifest.files().filter(|file| file.method == hearth_deploy::DeployMethod::Copy).count() as u64;
            preserved.extend(manifest.preserved().map(|path| path.display().to_string()));
            conflict_count += plan.conflicts().len() as u64;
            merge_conflicts(&mut conflicts, &plan);
        }
        let added: Vec<_> = now.difference(&before).cloned().collect();
        let removed: Vec<_> = before.difference(&now).cloned().collect();
        let summary = DeploySummary {
            files: now.len() as u64,
            added: added.len() as u64,
            removed: removed.len() as u64,
            copied,
            conflicts: conflict_count,
            duration_ms: started.elapsed().as_millis() as u64,
            preserved,
        };
        Ok((summary, added, removed, conflicts))
    })
    .await?;

    *lock(&ctx.conflicts) = conflicts;

    // Newly deployed plugins become active, like any mod manager users know.
    if active.def.family.uses_bethesda_plugins() {
        let new_plugins = deployed_plugins(&active.def, added);
        let removed_plugins = if family == GameFamily::OblivionRemastered {
            deployed_plugins(&active.def, removed)
        } else {
            Vec::new()
        };
        if !new_plugins.is_empty() || !removed_plugins.is_empty() {
            let active2 = active.clone();
            let ctx2 = ctx.clone();
            let res = blocking(move || crate::plugins::mutate(&ctx2, &active2, |pm| {
                pm.prune_removed(&removed_plugins)?;
                if !new_plugins.is_empty() {
                    let listed = pm.load()?;
                    for name in &new_plugins {
                        if let Some(p) = listed.iter().find(|p| p.name.eq_ignore_ascii_case(name))
                            && !p.active {
                                pm.set_active(&p.name, true)?;
                            }
                    }
                }
                Ok(())
            }))
            .await;
            if let Err(e) = res {
                tracing::warn!(error = %e, "couldn't activate new plugins");
            }
        }
    }

    remember_deploy(&active.def.id, &summary);
    tracing::info!(?summary.files, summary.duration_ms, "deployed");
    if matches!(family, GameFamily::RedEngine | GameFamily::KingdomCome | GameFamily::OblivionRemastered | GameFamily::EldenRing | GameFamily::HogwartsLegacy) {
        ctx.emit("plugins-changed", ());
    }
    if check_setup {
        let c = ctx.clone();
        tauri::async_runtime::spawn(async move { crate::health::check_setup(&c).await });
    }
    Ok(summary)
}

/// Removes everything Hearth deployed for the active game and restores originals.
pub async fn purge_all(ctx: Ctx) -> CmdResult<()> {
    let _guard = ctx.deploy_lock.lock().await;
    let active = ctx.active()?;
    let locations = locations(&ctx, &active, None, &HashSet::new())?;
    let ctx2 = ctx.clone();
    let active2 = active.clone();
    let family = active2.def.family;
    let preserved = blocking(move || {
        let mut preserved = 0;
        for location in locations {
            let manifest = location.manifest.try_exists()?
                .then(|| Manifest::load(&location.manifest)).transpose()?;
            let root = &location.input.game_root;
            let report = if let Some(manifest) = &manifest {
                hearth_deploy::purge(manifest, &location.backups, ctx2.progress_sink())?
            } else if hearth_deploy::has_state(&location.backups) {
                hearth_deploy::purge_state(root, &location.backups, ctx2.progress_sink())?
            } else {
                continue;
            };
            let root = manifest.as_ref().map_or(root.as_path(), Manifest::game_root);
            preserved += report.preserved.len();
            if family == GameFamily::BaldursGate3 && location.external {
                crate::baldurs_gate_3::sync(&ctx2, root, &HashSet::new())?;
            }
            if family == GameFamily::OblivionRemastered {
                let removed = if let Some(manifest) = &manifest {
                    deployed_plugins(&active2.def, file_keys(manifest))
                } else {
                    deployed_plugins(&active2.def, report.removed.iter().map(|path| {
                        (false, path.to_string_lossy().replace('\\', "/").to_ascii_lowercase())
                    }))
                };
                let mut pm = hearth_plugins::PluginManager::new(&active2.def, root)?;
                pm.prune_removed(&removed)?;
            }
            if manifest.is_some() {
                std::fs::remove_file(&location.manifest)?;
            }
        }
        Ok(preserved)
    })
    .await?;
    lock(&ctx.conflicts).clear();
    if matches!(family, GameFamily::OblivionRemastered | GameFamily::EldenRing | GameFamily::HogwartsLegacy) {
        ctx.emit("plugins-changed", ());
    }
    if preserved > 0 {
        ctx.toast(
            "info",
            format!("{preserved} changed file(s) left in place"),
            Some("They were modified outside Hearth, so they weren't removed.".into()),
        );
    }
    Ok(())
}

/// Computes conflict counts without touching the game folder (used at startup).
pub async fn refresh_conflicts(ctx: Ctx) -> CmdResult<()> {
    let active = ctx.active()?;
    let locations = locations(&ctx, &active, None, &HashSet::new())?;
    let stats = blocking(move || {
        let mut combined = HashMap::new();
        for mut location in locations {
            if location.external && !location.input.game_root.is_dir() {
                // With no Mods folder yet, only relative paths matter.
                location.input.game_root = active.install.path.clone();
            }
            merge_conflicts(&mut combined, &plan(&location.input, active.def.family)?);
        }
        Ok(combined)
    }).await?;
    *lock(&ctx.conflicts) = stats;
    Ok(())
}

#[tauri::command]
pub async fn deploy(ctx: State<'_, Ctx>) -> CmdResult<DeploySummary> {
    run(ctx.inner().clone()).await
}

#[tauri::command]
pub async fn purge(ctx: State<'_, Ctx>) -> CmdResult<()> {
    purge_all(ctx.inner().clone()).await
}
