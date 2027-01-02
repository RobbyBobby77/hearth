//! Deploying the active profile into the game folder.

use crate::ctx::{ActiveGame, AppCtx, Conflicts, Ctx, SharedFile, blocking, lock};
use crate::dto::{DeploySummary, PluginFailure};
use crate::error::{CmdError, CmdResult};
use hearth_core::store::Store;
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

/// Settings key set by "Remove all mods from game folder" and cleared by the
/// next deploy, so Hearth can say the mods aren't in the game.
fn removed_key(game: &GameId) -> String {
    format!("deploy.removed.{game}")
}

/// Whether the player removed the game's mods from its folder and nothing
/// has deployed them since.
pub(crate) fn mods_removed(store: &Store, game: &GameId) -> bool {
    store.get_setting::<bool>(&removed_key(game)).ok().flatten().unwrap_or(false)
}

fn set_mods_removed(store: &Store, game: &GameId, removed: bool) -> CmdResult<()> {
    let key = removed_key(game);
    if removed {
        store.set_setting(&key, &true)?;
    } else if store.get_setting::<bool>(&key)?.is_some() {
        store.delete_setting(&key)?;
    }
    Ok(())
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

/// The game's mods by id. An update deploys its new version before the
/// database has it, so `replacement` takes the place of the row with its id.
pub(crate) fn mods_by_id(
    store: &Store, game: &GameId, replacement: Option<&ModRecord>,
) -> CmdResult<HashMap<ModId, ModRecord>> {
    let mut mods: HashMap<ModId, _> = store.mods_for_game(game)?.into_iter().map(|m| (m.id, m)).collect();
    if let Some(replacement) = replacement
        && let Some(current) = mods.get_mut(&replacement.id)
    {
        *current = replacement.clone();
    }
    Ok(mods)
}

/// Enabled mods of the active profile, lowest priority first.
pub(crate) fn deploy_input(
    ctx: &AppCtx, active: &ActiveGame, replacement: Option<&ModRecord>, excluded: &HashSet<ModId>,
) -> CmdResult<DeployInput> {
    let store = ctx.store();
    let mods = mods_by_id(&store, &active.def.id, replacement)?;
    let mut rows = store.profile_mods(active.profile)?;
    rows.sort_by_key(|r| r.priority);
    let deploy_mods = rows
        .iter()
        .filter(|r| r.enabled && !excluded.contains(&r.mod_id))
        .filter_map(|r| mods.get(&r.mod_id))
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

/// Caller holds deploy_lock so an in-flight batch cannot look like missing files.
pub(crate) fn audit(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<hearth_deploy::Audit> {
    let mut audit = hearth_deploy::Audit::default();
    for location in locations(ctx, active, None, &HashSet::new())? {
        // Plugin timestamp changes update the engine checkpoint first.
        if hearth_deploy::has_pending(&location.backups) {
            return Err(CmdError::user("An interrupted deployment needs recovery before checking files."));
        }
        let manifest = if let Some(saved) = hearth_deploy::checkpoint(&location.backups)? {
            saved
        } else if location.manifest.try_exists()? {
            Manifest::load(&location.manifest)?
        } else {
            continue;
        };
        manifest.audit(&location.input.game_root, &mut audit)?;
    }
    Ok(audit)
}

fn merge_conflicts(out: &mut Conflicts, plan: &hearth_deploy::DeployPlan) {
    for (c, path) in plan.conflict_destinations() {
        out.add(SharedFile {
            path: path.to_string_lossy().replace('\\', "/"),
            winner: c.winner,
            losers: c.losers.clone(),
        });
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

fn plan(input: &DeployInput, game: &GameDef) -> CmdResult<hearth_deploy::DeployPlan> {
    let xbox = crate::readiness::xbox_redirect(game, &input.game_root);
    let redirect = (game.family == GameFamily::OblivionRemastered && obr::is_xbox(&input.game_root))
        .then_some((Path::new(obr::WIN64), Path::new(obr::WINGDK)))
        .or_else(|| xbox.as_ref().map(|(from, to)| (from.as_path(), to.as_path())));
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
    let replacement = replacement.cloned();

    let (mut summary, added, removed, deployed, conflicts) = blocking(move || {
        let mut now = HashSet::new();
        let mut before = HashSet::new();
        let mut conflict_count = 0;
        let mut copied = 0;
        let mut conflicts = Conflicts::default();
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
                && let Some(file) = crate::kingdom_come::order_file(
                    &ctx2, &active_game, &modlist_dir, &excluded, replacement.as_ref(),
                )?
            {
                location.input.generated.push(file);
            }
            if family == GameFamily::EldenRing && !location.external
                && let Some(file) = crate::elden_ring::order_file(
                    &ctx2, &active_game, &modlist_dir, &excluded, replacement.as_ref(), previous.as_ref(),
                )?
            {
                location.input.generated.push(file);
            }
            let pak_prefixes = if family == GameFamily::HogwartsLegacy && !location.external {
                let order = crate::hogwarts::deploy_order(
                    &ctx2, &active_game, &modlist_dir, &excluded, replacement.as_ref(),
                )?;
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
            let mut deployment = plan(&location.input, &active_game.def)?;
            let mut markers = None;
            if active_game.def.support == hearth_core::GameSupport::Community {
                let options = crate::readiness::options(&ctx2, &active_game)?;
                if options.activate_scripts {
                    markers = crate::readiness::activate(&mut location.input, &deployment, previous.as_ref(), &modlist_dir)?;
                    if markers.is_some() {
                        deployment = plan(&location.input, &active_game.def)?;
                    }
                }
                deployment.unreal_packages(options.order_paks.then_some(location.input.mods.as_slice()))?;
            }
            let mut plan = deployment;
            if let Some(prefixes) = pak_prefixes {
                plan.prefix_pak_folders(&prefixes)?;
            }
            let manifest = hearth_deploy::deploy(&plan, previous.as_ref(), &location.backups, ctx2.progress_sink())?;
            if let Some(dir) = location.manifest.parent() {
                std::fs::create_dir_all(dir)?;
            }
            drop(markers);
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
            plugin_failures: Vec::new(),
        };
        Ok((summary, added, removed, now, conflicts))
    })
    .await?;

    *lock(&ctx.conflicts) = conflicts;
    // The mods are in the game folder again. The files are deployed, so
    // trouble recording that must not fail the deploy.
    if let Err(error) = set_mods_removed(&ctx.store(), &active.def.id, false) {
        tracing::warn!(%error, "couldn't record that the mods are deployed");
    }

    // Newly deployed plugins become active, like any mod manager users know.
    if active.def.family.uses_bethesda_plugins() {
        // The files are deployed; bookkeeping trouble here must not fail that.
        summary.plugin_failures = activate_plugins(ctx, active, added, removed, deployed).await.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "couldn't record plugin activation retries");
            Vec::new()
        });
    }

    remember_deploy(&active.def.id, &summary);
    tracing::info!(?summary.files, summary.duration_ms, "deployed");
    // A deploy can add or remove a script extender's loader and clears the
    // "mods removed" state, so the Play button and Games page must refresh.
    ctx.emit("state-changed", crate::games::build_state(ctx).ok());
    if matches!(family, GameFamily::RedEngine | GameFamily::KingdomCome | GameFamily::OblivionRemastered | GameFamily::EldenRing | GameFamily::HogwartsLegacy) {
        ctx.emit("plugins-changed", ());
    }
    if check_setup {
        let c = ctx.clone();
        tauri::async_runtime::spawn(async move { crate::health::check_setup(&c).await });
    }
    Ok(summary)
}

/// Settings key for plugins a deploy couldn't switch on in `profile`.
pub(crate) fn pending_activation_key(profile: hearth_core::ProfileId) -> String {
    format!("plugins.pending_activation.{profile}")
}

/// Switches on newly deployed plugins and retries earlier failures, one
/// plugin at a time so one bad plugin doesn't block the rest. A plugin the
/// profile remembers as off stays off, and after a profile switch the
/// profile's own order and choices come back (see `plugin_profiles`).
/// Failures are remembered per profile for the next deploy. Plugins that are
/// gone leave the game's plugin list. The caller holds `deploy_lock`.
async fn activate_plugins(
    ctx: &Ctx, active: &ActiveGame, added: Vec<FileKey>, removed: Vec<FileKey>, deployed: HashSet<FileKey>,
) -> CmdResult<Vec<PluginFailure>> {
    let new_plugins = deployed_plugins(&active.def, added);
    let removed_plugins = deployed_plugins(&active.def, removed);
    let deployed: HashSet<String> = deployed_plugins(&active.def, deployed).into_iter().collect();
    let key = pending_activation_key(active.profile);
    let (retry, owned) = {
        let store = ctx.store();
        let retry: Vec<String> = store.get_setting(&key)?.unwrap_or_default();
        (retry, crate::plugin_profiles::owns(&store, &active.def.id, active.profile)?)
    };
    let targets = activation_targets(&new_plugins, &retry, &deployed);
    if targets.is_empty() && removed_plugins.is_empty() && owned {
        // A retry for a plugin that is no longer deployed is dropped.
        if !retry.is_empty() {
            ctx.store().delete_setting(&key)?;
        }
        return Ok(Vec::new());
    }
    let (active2, ctx2) = (active.clone(), ctx.clone());
    let added: HashSet<String> = new_plugins.into_iter().collect();
    let res = blocking(move || crate::plugins::edit(&ctx2, &active2, |pm| {
        pm.prune_removed(&removed_plugins)?;
        let deployed = crate::plugin_profiles::Deployed { added: &added, present: &deployed };
        crate::plugin_profiles::claim(&ctx2, &active2, pm, Some(deployed))
    }))
    .await;
    let failures = match res {
        Ok(failures) => failures,
        Err(e) => {
            tracing::warn!(error = %e, "couldn't update the plugin list after deploying");
            let reason = activation_reason(&e);
            let failures: Vec<PluginFailure> =
                targets.iter().map(|name| PluginFailure { name: name.clone(), reason: reason.clone() }).collect();
            if targets != retry {
                let store = ctx.store();
                if targets.is_empty() { store.delete_setting(&key)? } else { store.set_setting(&key, &targets)? }
            }
            failures
        }
    };
    for failure in &failures {
        tracing::warn!(plugin = %failure.name, reason = %failure.reason, "couldn't activate plugin");
    }
    Ok(failures)
}

/// Plugins to switch on: newly deployed ones, then earlier failures that are
/// still deployed. A retry for a plugin that is no longer deployed is dropped.
fn activation_targets(new_plugins: &[String], retry: &[String], deployed: &HashSet<String>) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    for name in new_plugins.iter().chain(retry) {
        let name = name.to_ascii_lowercase();
        if deployed.contains(&name) && !targets.contains(&name) {
            targets.push(name);
        }
    }
    targets
}

/// Drops `name` from the profile's retry list: the player switched it on or
/// off themselves. The caller holds `deploy_lock`.
pub(crate) fn forget_pending_activation(store: &Store, profile: hearth_core::ProfileId, name: &str) -> CmdResult<()> {
    let key = pending_activation_key(profile);
    let Some(mut pending) = store.get_setting::<Vec<String>>(&key)? else { return Ok(()) };
    let before = pending.len();
    pending.retain(|item| !item.eq_ignore_ascii_case(name));
    if pending.len() != before {
        if pending.is_empty() { store.delete_setting(&key)? } else { store.set_setting(&key, &pending)? }
    }
    Ok(())
}

pub(crate) fn activation_reason(error: &CmdError) -> String {
    match error {
        CmdError::Plugins(e) if e.is_plugin_limit() => {
            "The game's plugin limit is reached. Turn some plugins off in Load order; Firefellow tries again on the next deploy.".into()
        }
        CmdError::Plugins(e) if e.is_file_access() => {
            "Firefellow couldn't write the game's plugin list. Make sure plugins.txt isn't read-only or open in another program; Firefellow tries again on the next deploy.".into()
        }
        other => format!("{other}. Firefellow tries again on the next deploy, or turn it on in Load order."),
    }
}

/// Drops the record of a game that has none of Hearth's files left in it, so
/// the game can be added again from another folder. `false` when some are
/// left. The caller holds `deploy_lock`.
pub(crate) fn release(paths: &hearth_core::AppPaths, game: &GameId) -> CmdResult<bool> {
    let backups = paths.backups(game);
    let path = paths.deploy_manifests().join(format!("{game}.json"));
    let manifest = match hearth_deploy::checkpoint(&backups)? {
        Some(saved) => Some(saved),
        None if path.is_file() => Some(Manifest::load(&path)?),
        None => None,
    };
    if hearth_deploy::has_pending(&backups) || manifest.is_some_and(|manifest| manifest.files().next().is_some()) {
        return Ok(false);
    }
    if path.is_file() {
        std::fs::remove_file(&path)?;
    }
    Ok(true)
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
            if family.uses_bethesda_plugins() {
                let removed = if let Some(manifest) = &manifest {
                    deployed_plugins(&active2.def, file_keys(manifest))
                } else {
                    deployed_plugins(&active2.def, report.removed.iter().map(|path| {
                        (false, path.to_string_lossy().replace('\\', "/").to_ascii_lowercase())
                    }))
                };
                if family == GameFamily::OblivionRemastered {
                    let mut pm = hearth_plugins::PluginManager::new(&active2.def, root)?;
                    pm.prune_removed(&removed)?;
                } else if let Err(error) = crate::plugins::manager(&ctx2, &active2)
                    .and_then(|mut pm| Ok(pm.prune_removed(&removed)?))
                {
                    // The files are gone; a stale plugins.txt line is harmless to the game.
                    tracing::warn!(%error, "couldn't remove purged plugins from the plugin list");
                }
            }
            if manifest.is_some() {
                std::fs::remove_file(&location.manifest)?;
            }
        }
        Ok(preserved)
    })
    .await?;
    set_mods_removed(&ctx.store(), &active.def.id, true)?;
    // Conflicts describe the mods, not the folder: keep showing what the next
    // deploy would do.
    if let Err(error) = refresh_conflicts(ctx.clone()).await {
        tracing::warn!(%error, "couldn't recount conflicts after removing the mods");
        lock(&ctx.conflicts).clear();
    }
    if matches!(family, GameFamily::OblivionRemastered | GameFamily::EldenRing | GameFamily::HogwartsLegacy) {
        ctx.emit("plugins-changed", ());
    }
    ctx.emit("state-changed", crate::games::build_state(&ctx).ok());
    // Checks that look at the game folder (frameworks, loaders) change.
    let c = ctx.clone();
    tauri::async_runtime::spawn(async move { crate::health::check_setup(&c).await });
    if preserved > 0 {
        ctx.toast(
            "info",
            format!("{preserved} changed file(s) left in place"),
            Some("They were modified outside Firefellow, so they weren't removed.".into()),
        );
    }
    Ok(())
}

pub(crate) const INTERRUPTED_DEPLOY: &str = "Firefellow's last change to the game folder was interrupted and couldn't be finished, so the game wasn't started. Close anything that's using the game folder, then press Play again. If it keeps happening, press Report.";

/// Finishes a deployment an earlier run left half done, so the game never
/// starts on a half-written folder. Recovery only: a fresh deploy here would
/// undo a purge the player chose. The caller holds `deploy_lock`.
pub(crate) async fn recover_interrupted(ctx: &Ctx, active: &ActiveGame) -> CmdResult<()> {
    let backups = ctx.paths.backups(&active.def.id);
    let mut targets: Vec<(PathBuf, PathBuf, Option<ActiveGame>)> =
        vec![(backups.clone(), manifest_path(ctx, &active.def.id, false), None)];
    if matches!(active.def.family, GameFamily::BaldursGate3 | GameFamily::Sims4) {
        targets.push((backups.join("external-mods"), manifest_path(ctx, &active.def.id, true), Some(active.clone())));
    }
    let install = active.install.path.clone();
    let sink = ctx.progress_sink();
    blocking(move || {
        for (backups, manifest, external) in targets {
            let root = || match &external {
                None => Ok(install.clone()),
                Some(active) => hearth_games::game_external_mods(&active.def, &active.install.path, active.install.store)?
                    .ok_or_else(|| CmdError::user(INTERRUPTED_DEPLOY)),
            };
            recover_at(root, &backups, &manifest, sink.clone())?;
        }
        Ok(())
    })
    .await
}

/// Recovers one deployment root. Returns whether a batch was waiting. The
/// root is only looked up when one was, so a missing Mods folder never blocks
/// a launch with nothing to recover.
fn recover_at(
    root: impl FnOnce() -> CmdResult<PathBuf>, backups: &Path, manifest: &Path, progress: hearth_core::ProgressSink,
) -> CmdResult<bool> {
    if !hearth_deploy::has_pending(backups) {
        return Ok(false);
    }
    let recovered = root().and_then(|root| {
        hearth_deploy::recover(&root, backups, progress)?;
        // Keep the app's copy in step with the game folder for the next
        // deploy's added/removed plugin bookkeeping.
        if manifest.is_file()
            && let Some(current) = hearth_deploy::checkpoint(backups)?
        {
            current.save(manifest)?;
        }
        Ok(())
    });
    if let Err(error) = recovered {
        tracing::warn!(%error, backups = %backups.display(), "couldn't recover an interrupted deployment");
        return Err(CmdError::user(INTERRUPTED_DEPLOY));
    }
    tracing::info!(backups = %backups.display(), "recovered an interrupted deployment");
    Ok(true)
}

/// Computes conflict counts without touching the game folder (used at startup).
pub async fn refresh_conflicts(ctx: Ctx) -> CmdResult<()> {
    let active = ctx.active()?;
    let locations = locations(&ctx, &active, None, &HashSet::new())?;
    let ctx2 = ctx.clone();
    let stats = blocking(move || {
        let mut combined = Conflicts::default();
        for mut location in locations {
            if location.external && !location.input.game_root.is_dir() {
                // With no Mods folder yet, only relative paths matter.
                location.input.game_root = active.install.path.clone();
            }
            let mut plan = plan(&location.input, &active.def)?;
            if active.def.support == hearth_core::GameSupport::Community
                && crate::readiness::options(&ctx2, &active)?.order_paks
            {
                let _ = plan.unreal_packages(Some(&location.input.mods));
            }
            if active.def.family == GameFamily::HogwartsLegacy && !location.external
                && let Ok(prefixes) = crate::hogwarts::pak_prefixes(&ctx2, &active)
            {
                // Show the folder names a deploy would use. Trouble here also
                // stops the deploy, which reports it, so keep the counts.
                let _ = plan.prefix_pak_folders(&prefixes);
            }
            merge_conflicts(&mut combined, &plan);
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

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::noop_sink;
    use std::sync::Arc;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A deploy that stops after journaling, like Hearth closing mid-deploy.
    fn interrupted_deploy(root: &Path, staging: &Path, backups: &Path) -> Manifest {
        write(&staging.join("Example.esp"), "mod");
        let input = DeployInput {
            game_root: root.into(),
            mod_dir: "Data".into(),
            mods: vec![DeployMod { id: 1, name: "Example".into(), staging_dir: staging.into(), target: DeployTarget::ModDir }],
            generated: Vec::new(),
        };
        let plan = hearth_deploy::plan(&input).unwrap();
        let first = hearth_deploy::deploy(&hearth_deploy::plan(&DeployInput { mods: Vec::new(), ..input }).unwrap(), None, backups, noop_sink()).unwrap();
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = hearth_deploy::deploy(&plan, Some(&first), backups, Arc::new(|event| {
                assert!(event.stage != "Updating game files", "simulated process interruption");
            }));
        }));
        assert!(run.is_err());
        first
    }

    #[test]
    fn launch_recovery_finishes_an_interrupted_deploy_and_syncs_the_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Game");
        std::fs::create_dir_all(root.join("Data")).unwrap();
        let backups = temp.path().join("backups");
        let manifest = temp.path().join("manifest.json");
        interrupted_deploy(&root, &temp.path().join("staging"), &backups).save(&manifest).unwrap();
        assert!(hearth_deploy::has_pending(&backups));

        assert!(recover_at(|| Ok(root.clone()), &backups, &manifest, noop_sink()).unwrap());
        assert!(!hearth_deploy::has_pending(&backups));
        assert_eq!(std::fs::read_to_string(root.join("Data/Example.esp")).unwrap(), "mod");
        assert_eq!(Manifest::load(&manifest).unwrap().files().count(), 1);
        // Nothing pending: the root isn't even looked up.
        assert!(!recover_at(|| panic!("no lookup without a journal"), &backups, &manifest, noop_sink()).unwrap());
    }

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn failed_plugin_activations_are_retried_until_they_succeed_or_leave() {
        let deployed: HashSet<String> = names(&["armor.esp", "lighting.esm"]).into_iter().collect();
        let targets = activation_targets(&names(&["armor.esp", "lighting.esm"]), &[], &deployed);
        assert_eq!(targets, names(&["armor.esp", "lighting.esm"]));
        // The next deploy adds nothing new but retries the failure, once.
        let pending = names(&["lighting.esm"]);
        let targets = activation_targets(&[], &names(&["Lighting.esm", "lighting.esm"]), &deployed);
        assert_eq!(targets, pending);

        // A retry for a plugin whose mod was turned off is dropped.
        let only_armor: HashSet<String> = names(&["armor.esp"]).into_iter().collect();
        assert!(activation_targets(&[], &pending, &only_armor).is_empty());
    }

    #[test]
    fn a_plugin_the_player_switches_is_no_longer_retried() {
        let store = Store::open_in_memory().unwrap();
        let key = pending_activation_key(7);
        store.set_setting(&key, &names(&["armor.esp", "lighting.esm"])).unwrap();
        forget_pending_activation(&store, 7, "Armor.esp").unwrap();
        assert_eq!(store.get_setting::<Vec<String>>(&key).unwrap(), Some(names(&["lighting.esm"])));
        forget_pending_activation(&store, 7, "Lighting.esm").unwrap();
        assert_eq!(store.get_setting::<Vec<String>>(&key).unwrap(), None);
        forget_pending_activation(&store, 8, "Other.esp").unwrap();
    }

    #[test]
    fn activation_reasons_say_what_to_do() {
        let other = activation_reason(&CmdError::user("Something odd happened"));
        assert!(other.starts_with("Something odd happened.") && other.contains("next deploy"));
    }

    #[test]
    fn a_removed_game_can_come_back_in_another_folder() {
        let temp = tempfile::tempdir().unwrap();
        let paths = hearth_core::AppPaths::at(temp.path().join("hearth"));
        let game = GameId::new("custom-example-quest");
        assert!(release(&paths, &game).unwrap(), "nothing was ever deployed");

        let staging = temp.path().join("staging");
        write(&staging.join("Example.esp"), "mod");
        let mods = vec![DeployMod { id: 1, name: "Example".into(), staging_dir: staging, target: DeployTarget::ModDir }];
        let plan = |folder: &str| {
            let root = temp.path().join(folder);
            std::fs::create_dir_all(root.join("Data")).unwrap();
            let input = DeployInput { game_root: root, mod_dir: "Data".into(), mods: mods.clone(), generated: Vec::new() };
            hearth_deploy::plan(&input).unwrap()
        };
        let backups = paths.backups(&game);
        std::fs::create_dir_all(paths.deploy_manifests()).unwrap();
        let record = paths.deploy_manifests().join("custom-example-quest.json");
        let deployed = hearth_deploy::deploy(&plan("First"), None, &backups, noop_sink()).unwrap();
        deployed.save(&record).unwrap();
        assert!(!release(&paths, &game).unwrap(), "a mod's file is still in the game");
        assert!(record.is_file());

        hearth_deploy::purge(&deployed, &backups, noop_sink()).unwrap();
        assert!(release(&paths, &game).unwrap());
        assert!(!record.exists());
        assert!(hearth_deploy::deploy(&plan("Second"), None, &backups, noop_sink()).is_ok());
        assert_eq!(std::fs::read_to_string(temp.path().join("Second/Data/Example.esp")).unwrap(), "mod");
    }

    #[test]
    fn launch_recovery_failure_refuses_with_a_plain_message() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Game");
        std::fs::create_dir_all(root.join("Data")).unwrap();
        let backups = temp.path().join("backups");
        let manifest = temp.path().join("manifest.json");
        interrupted_deploy(&root, &temp.path().join("staging"), &backups);
        let elsewhere = temp.path().join("Other");
        std::fs::create_dir_all(&elsewhere).unwrap();

        let error = recover_at(|| Ok(elsewhere), &backups, &manifest, noop_sink()).unwrap_err();
        assert_eq!(error.to_string(), INTERRUPTED_DEPLOY);
        assert!(hearth_deploy::has_pending(&backups));
        assert!(!manifest.exists());
    }
}
