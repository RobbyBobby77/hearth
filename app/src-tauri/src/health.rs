//! Health checks: run after every install (per mod) and every deploy (whole
//! setup). Issues are kept here so the UI can show them and apply fixes.

use crate::ctx::{ActiveGame, AppCtx, Ctx, blocking, lock};
use crate::error::{CmdError, CmdResult};
use hearth_core::{GameFamily, GameId, ModId, ModRecord, ModSource};
use hearth_health::{Fix, Issue, ModCheck, PluginState, SetupCheck, Severity};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{Manager, State};
use tauri_plugin_opener::OpenerExt;

/// Issues are kept per game and only the active game's are shown, so
/// switching games never shows the previous game's problems.
#[derive(Default)]
pub struct Health {
    by_mod: Mutex<ModIssues>,
    scan: tokio::sync::Mutex<()>,
    status: Mutex<HashMap<GameId, ScanStatus>>,
    setup: Mutex<HashMap<GameId, Vec<Issue>>>,
}

/// Per-mod issues, each stamped with when it was written. A recheck runs its
/// checks without the lock, so an install check or a removal that lands in
/// the meantime is newer than the recheck's result and must win.
#[derive(Default)]
struct ModIssues {
    clock: u64,
    /// An empty list records a removal, so an older recheck can't bring a
    /// forgotten mod's issues back.
    entries: HashMap<ModId, ModEntry>,
}

struct ModEntry {
    stamp: u64,
    /// The game the mod belongs to; `None` for a removal marker.
    game: Option<GameId>,
    issues: Vec<Issue>,
}

impl ModIssues {
    fn set(&mut self, id: ModId, game: Option<GameId>, issues: Vec<Issue>) {
        self.clock += 1;
        self.entries.insert(id, ModEntry { stamp: self.clock, game, issues });
    }

    fn forget(&mut self, id: ModId) {
        self.set(id, None, Vec::new());
    }

    /// Marks the start of a recheck, for [`ModIssues::replace_older`].
    fn stamp(&self) -> u64 {
        self.clock
    }

    fn get(&self, id: ModId) -> Option<&[Issue]> {
        self.entries.get(&id).map(|entry| entry.issues.as_slice())
    }

    fn all<'a>(&'a self, game: &'a GameId) -> impl Iterator<Item = &'a Issue> {
        self.entries
            .values()
            .filter(move |entry| entry.game.as_ref() == Some(game))
            .flat_map(|entry| &entry.issues)
    }

    /// Replaces `game`'s entries written at or before `started` with `next`.
    /// Entries written after `started` are newer than `next` and are kept,
    /// and so are other games' entries: the recheck didn't look at them.
    fn replace_older(&mut self, game: &GameId, started: u64, next: HashMap<ModId, Vec<Issue>>) {
        self.entries.retain(|_, entry| {
            entry.stamp > started || entry.game.as_ref().is_some_and(|other| other != game)
        });
        for (id, issues) in next {
            if !self.entries.contains_key(&id) {
                self.set(id, Some(game.clone()), issues);
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueView {
    pub id: String,
    /// "error" | "warning" | "info" (the UI's `Severity` type).
    pub severity: &'static str,
    pub title: String,
    pub detail: String,
    /// The first of `mod_ids`, kept for callers that only show one mod.
    pub mod_id: Option<ModId>,
    /// Every mod that reports this problem. It is shown once for all of them.
    pub mod_ids: Vec<ModId>,
    pub plugin: Option<String>,
    /// Button text for the one-click fix, when there is one.
    pub fix_label: Option<String>,
}

/// Starts with the issue code (tests match on that prefix). The title keeps
/// different problems with one code apart, such as two override pairs.
fn issue_id(i: &Issue) -> String {
    format!(
        "{}|{}|{}|{}",
        i.code,
        i.mod_id.unwrap_or(0),
        i.plugin.as_deref().unwrap_or(""),
        i.title
    )
}

fn fix_label(f: &Fix) -> String {
    match f {
        Fix::EnablePlugin { name } => format!("Activate {name}"),
        Fix::EnableMod { .. } => "Enable the mod".into(),
        Fix::SortPlugins => "Sort load order".into(),
        Fix::Redeploy => "Deploy again".into(),
        Fix::OpenNexusMod { name, .. } => format!("Get {name}"),
        Fix::OpenUrl { .. } => "Open page".into(),
    }
}

fn view(i: &Issue, mod_ids: Vec<ModId>) -> IssueView {
    IssueView {
        id: issue_id(i),
        severity: match i.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        },
        title: i.title.clone(),
        detail: i.detail.clone(),
        mod_id: i.mod_id,
        mod_ids,
        plugin: i.plugin.clone(),
        fix_label: i.fix.as_ref().map(fix_label),
    }
}

fn is_plugin_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".esp") || n.ends_with(".esm") || n.ends_with(".esl")
}

fn plugins_in(dir: &Path) -> impl Iterator<Item = String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| is_plugin_name(n))
}

#[derive(Default)]
struct Inventory {
    available: Vec<String>,
    disabled: HashMap<String, Vec<(ModId, String)>>,
    enabled: Vec<(ModId, PathBuf)>,
}

fn inventory(ctx: &AppCtx, active: &ActiveGame, extra: Option<&Path>) -> CmdResult<Inventory> {
    let (mods, rows) = {
        let store = ctx.store();
        (store.mods_for_game(&active.def.id)?, store.profile_mods(active.profile)?)
    };
    let on: std::collections::HashSet<_> = rows.iter().filter(|r| r.enabled).map(|r| r.mod_id).collect();
    let mut out = Inventory::default();
    let plugins = active.def.family.uses_bethesda_plugins();
    if plugins {
        out.available.extend(plugins_in(&hearth_games::game_path(&active.install.path, &active.def.mod_dir)));
        if let Some(path) = extra {
            out.available.extend(plugins_in(path));
            out.available.extend(plugins_in(&path.join(&active.def.mod_dir)));
        }
    }
    for m in mods {
        let enabled = on.contains(&m.id);
        if plugins {
            let dir = if m.target == hearth_core::DeployTarget::GameRoot {
                m.staging_dir.join(&active.def.mod_dir)
            } else { m.staging_dir.clone() };
            for name in plugins_in(&dir) {
                if enabled {
                    out.available.push(name);
                } else {
                    out.disabled.entry(name.to_lowercase()).or_default().push((m.id, m.name.clone()));
                }
            }
        }
        if enabled { out.enabled.push((m.id, m.staging_dir)); }
    }
    out.available.sort_by_key(|n| n.to_lowercase());
    out.available.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(out)
}

fn run_mod_check(
    active: &ActiveGame,
    record: &ModRecord,
    inventory: &Inventory,
    archive_md5: Option<&str>,
    expected_md5: Option<&str>,
) -> Vec<Issue> {

    let external_mods = hearth_games::game_external_mods(&active.def, &active.install.path, active.install.store)
        .ok().flatten();
    let my_games = hearth_games::game_my_games(&active.def, &active.install.path, active.install.store)
        .ok().flatten();
    // Frameworks (SKSE plugins, CET, RED4ext, ...) installed in Hearth count
    // even before they're deployed.
    let others: Vec<&Path> = inventory.enabled
        .iter()
        .filter(|(id, _)| *id != record.id)
        .map(|(_, p)| p.as_path())
        .collect();
    hearth_health::check_mod(&ModCheck {
        game: &active.def,
        store: active.install.store,
        my_games: my_games.as_deref(),
        external_mods: external_mods.as_deref(),
        game_root: &active.install.path,
        mod_id: record.id,
        mod_name: &record.name,
        staging_dir: &record.staging_dir,
        target: record.target,
        archive_md5,
        expected_md5,
        available_plugins: &inventory.available,
        other_enabled_staging: &others,
    })
}

/// Re-runs per-mod checks for every enabled mod (after a deploy), so a
/// warning like "needs Cyber Engine Tweaks" clears once CET is installed, and
/// appears when it's disabled. Disabled mods' warnings are dropped. The
/// download-integrity result can only be computed at install, so it's kept.
fn recheck_mods(ctx: &AppCtx, active: &ActiveGame, inventory: &Inventory) -> CmdResult<()> {
    let enabled = &inventory.enabled;
    let removed = crate::deploy::mods_removed(&ctx.store(), &active.def.id);
    let health = ctx.app.state::<Health>();
    let (started, corrupted) = {
        let by_mod = lock(&health.by_mod);
        let corrupted: HashMap<ModId, Vec<Issue>> = enabled
            .iter()
            .filter_map(|(id, _)| {
                let kept: Vec<Issue> = by_mod
                    .get(*id)?
                    .iter()
                    .filter(|i| i.code == "download-corrupted")
                    .cloned()
                    .collect();
                (!kept.is_empty()).then_some((*id, kept))
            })
            .collect();
        (by_mod.stamp(), corrupted)
    };
    let mut next: HashMap<ModId, Vec<Issue>> = HashMap::new();
    for (id, _) in enabled {
        let Some(record) = ctx.store().mod_by_id(*id)? else {
            continue;
        };
        // A purge leaves the profile enabled but its files are no longer live.
        let mut issues = if removed { Vec::new() } else {
            run_mod_check(active, &record, inventory, None, None)
        };
        if let Some(old) = corrupted.get(id) {
            issues.extend(old.iter().cloned());
        }
        if !issues.is_empty() {
            next.insert(*id, issues);
        }
    }
    lock(&health.by_mod).replace_older(&active.def.id, started, next);
    Ok(())
}

/// Checks a freshly installed mod. `expected_md5` is what Nexus says the
/// archive should hash to (when known).
pub async fn check_installed(
    ctx: &Ctx,
    active: &ActiveGame,
    record: &ModRecord,
    archive_md5: Option<String>,
) -> Vec<IssueView> {
    // Ask Nexus whether this exact archive is a known file of the mod.
    let mut expected_md5 = None;
    if let (Some(md5), Some(ModSource::Nexus(n))) = (&archive_md5, &record.source)
        && let Ok(client) = ctx.app.state::<crate::nexus::NexusState>().client()
    {
        match client.file_by_md5(&n.domain, md5).await {
            Ok(matches) if matches.iter().any(|m| m.mod_info.mod_id == n.mod_id) => {
                expected_md5 = Some(md5.clone());
            }
            // Nexus knows the mod but not this hash: the file is damaged.
            Ok(_) => expected_md5 = Some(String::from("no-matching-file-on-nexus")),
            Err(error) => {
                if matches!(error, hearth_nexus::NexusError::SessionExpired) {
                    let _ = crate::nexus::map_nexus(ctx, error);
                }
            }
        }
    }
    let ctx2 = ctx.clone();
    let active2 = active.clone();
    let record2 = record.clone();
    let result = blocking(move || {
        let inventory = inventory(&ctx2, &active2, Some(&record2.staging_dir))?;
        Ok(run_mod_check(
            &active2,
            &record2,
            &inventory,
            archive_md5.as_deref(),
            expected_md5.as_deref(),
        ))
    })
    .await;
    let health = ctx.app.state::<Health>();
    let Ok(issues) = result else {
        lock(&health.status).insert(active.def.id.clone(), ScanStatus {
            profile: active.profile, failed: true, ..Default::default()
        });
        ctx.emit("health-changed", ());
        return Vec::new();
    };
    let views = issues.iter().map(|i| view(i, i.mod_id.into_iter().collect())).collect();
    lock(&health.by_mod).set(record.id, Some(active.def.id.clone()), issues);
    ctx.emit("health-changed", ());
    views
}

/// Re-checks the whole setup (after a deploy or a fix).
pub async fn check_setup(ctx: &Ctx) {
    scan(ctx, false).await;
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStatus {
    profile: i64,
    checking: bool,
    failed: bool,
    checked_at: Option<u64>,
    verified: bool,
    readiness: Option<crate::readiness::Readiness>,
}

pub(crate) fn readiness(ctx: &Ctx, active: &ActiveGame) -> Option<crate::readiness::Readiness> {
    let health = ctx.app.state::<Health>();
    lock(&health.status).get(&active.def.id).filter(|s| s.profile == active.profile)?.readiness.clone()
}

#[tauri::command]
pub fn health_status(ctx: State<'_, Ctx>) -> CmdResult<ScanStatus> {
    let active = ctx.active()?;
    let health = ctx.app.state::<Health>();
    Ok(lock(&health.status).get(&active.def.id).filter(|s| s.profile == active.profile)
        .cloned().unwrap_or(ScanStatus { profile: active.profile, ..Default::default() }))
}

#[tauri::command]
pub async fn rescan_health(ctx: State<'_, Ctx>) -> CmdResult<()> {
    let _deploy = ctx.deploy_lock.lock().await;
    scan(ctx.inner(), true).await;
    Ok(())
}

async fn scan(ctx: &Ctx, verify: bool) {
    let health = ctx.app.state::<Health>();
    let _serial = health.scan.lock().await;
    let Ok(active) = ctx.active() else { return };
    let game = active.def.id.clone();
    let profile = active.profile;
    lock(&health.status).insert(game.clone(), ScanStatus { profile, checking: true, ..Default::default() });
    ctx.emit("health-changed", ());
    let ctx2 = ctx.clone();
    let res = blocking(move || {
        let inventory = inventory(&ctx2, &active, None)?;
        recheck_mods(&ctx2, &active, &inventory)?;
        let plugins: Vec<PluginState> = if active.def.family.uses_bethesda_plugins() {
            crate::plugins::manager(&ctx2, &active)?
                .load()?
                .into_iter()
                .map(|p| PluginState {
                    name: p.name,
                    active: p.active,
                    is_master: p.is_master,
                    is_light: p.is_light,
                    is_medium: p.is_medium,
                    masters: p.masters,
                    missing_masters: p.missing_masters,
                })
                .collect()
        } else {
            Vec::new()
        };
        let mod_dir = hearth_games::game_path(&active.install.path, &active.def.mod_dir);
        let mut issues = hearth_health::check_setup(&SetupCheck {
            game: &active.def,
            game_root: &active.install.path,
            mod_dir: &mod_dir,
            plugins: &plugins,
        });
        if active.def.id.as_str() == "mountandblade2bannerlord"
            && let Err(problem) = crate::games::module_lineup(&ctx2, &active)?
        {
            issues.push(Issue {
                code: "bannerlord-module-order".into(),
                severity: Severity::Error,
                title: "Check Bannerlord’s single-player modules".into(),
                detail: problem.to_string(),
                mod_id: None,
                plugin: None,
                fix: None,
                shared: None,
            });
        }
        if active.def.family == GameFamily::BaldursGate3 {
            issues.extend(crate::baldurs_gate_3::check(&active)?);
        }
        enrich(&ctx2, &active, &inventory, &plugins, &mut issues, verify)?;
        if active.def.family == GameFamily::RedEngine {
            issues.extend(crate::cyberpunk::override_issues(&ctx2, &active)?);
        }
        if active.def.family == GameFamily::KingdomCome {
            issues.extend(crate::kingdom_come::setup_issues(&ctx2, &active)?);
        }
        if active.def.family == GameFamily::EldenRing {
            issues.extend(crate::elden_ring::setup_issues(&ctx2, &active)?);
        }
        if active.def.family == GameFamily::HogwartsLegacy {
            issues.extend(crate::hogwarts::setup_issues(&ctx2, &active)?);
        }
        let readiness = crate::readiness::inspect(&ctx2, &active, &mut issues)?;
        Ok((issues, readiness))
    })
    .await;
    let mut status = ScanStatus { profile, ..Default::default() };
    match res {
        Ok((issues, readiness)) => {
            status.readiness = Some(readiness);
            lock(&health.setup).insert(game.clone(), issues);
            status.checked_at = Some(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs());
            status.verified = verify;
        }
        Err(e) => {
            status.failed = true;
            tracing::warn!(error = %e, "setup health check failed");
        }
    }
    lock(&health.status).insert(game, status);
    ctx.emit("health-changed", ());
}

pub(crate) fn finding(code: &str, severity: Severity, title: String, detail: &str) -> Issue {
    Issue {
        code: code.into(), severity, title, detail: detail.into(),
        mod_id: None, plugin: None, fix: None, shared: None,
    }
}

fn suggest_provider(issue: &mut Issue, plugins: &[PluginState], inventory: &Inventory) {
    let Some(plugin) = plugins.iter().find(|p| Some(&p.name) == issue.plugin.as_ref()) else { return };
    for master in plugin.masters.iter().chain(&plugin.missing_masters) {
        if inventory.available.iter().any(|name| name.eq_ignore_ascii_case(master)) { continue }
        let Some(providers) = inventory.disabled.get(&master.to_lowercase()) else { continue };
        if let [(id, name)] = providers.as_slice() {
            issue.detail.push_str(&format!(" {name} provides {master} and is turned off in this profile."));
            issue.fix = Some(Fix::EnableMod { mod_id: *id });
            return;
        }
        issue.detail.push_str(&format!(" Several installed mods provide {master}. Choose one in Mods."));
    }
}

fn enrich(
    ctx: &Ctx, active: &ActiveGame, inventory: &Inventory, plugins: &[PluginState],
    issues: &mut Vec<Issue>, verify: bool,
) -> CmdResult<()> {
    let game = &active.def.id;
    let removed = crate::deploy::mods_removed(&ctx.store(), game);
    if !removed {
        for issue in issues.iter_mut().filter(|i| i.code == "missing-master") {
            suggest_provider(issue, plugins, inventory);
        }
    }
    for c in crate::collections::installed::load(ctx, game, active.profile)? {
        let c = c.view;
        if c.installing { continue }
        let missing = c.missing.unwrap_or_default();
        let off = c.mod_ids.len().saturating_sub(c.enabled);
        let mut details = Vec::new();
        if missing > 0 { details.push(format!("{missing} missing")); }
        if off > 0 { details.push(format!("{off} turned off in this profile")); }
        if c.update_available { details.push("a newer revision is available".into()); }
        if !details.is_empty() {
            let mut issue = finding("collection-state", if missing > 0 { Severity::Warning } else { Severity::Info },
                c.name, &format!("{}. Open Collections to see which mods.", capitalized(&details.join(", "))));
            issue.code = format!("collection-state-{}", c.key);
            issues.push(issue);
        }
    }
    let store = ctx.store();
    for (id, member) in store.collection_memberships_for_game(game)? {
        if let Some(expected) = member.tested_version
            && let Some(record) = store.mod_by_id(id)?
            && let Some(actual) = record.version
            && !expected.trim().is_empty() && !actual.trim().is_empty()
            && !actual.trim().eq_ignore_ascii_case(expected.trim())
        {
            let mut issue = finding("collection-version", Severity::Info,
                format!("{} differs from the tested version", record.name),
                &format!("{} was tested with {expected}. You have {actual}. Check the collection notes if you see problems.", member.name));
            issue.mod_id = Some(id);
            issues.push(issue);
        }
    }
    drop(store);
    if !verify { return Ok(()) }
    if !removed {
        let audit = crate::deploy::audit(ctx, active)?;
        let safe_to_restore = audit.changed.is_empty();
        for (id, (count, example)) in audit.missing {
            let mut issue = finding("deployment-missing", Severity::Warning, "Files missing from the game folder".into(),
                &missing_files_detail(count, &example, safe_to_restore));
            issue.mod_id = Some(id);
            if safe_to_restore { issue.fix = Some(Fix::Redeploy); }
            issues.push(issue);
        }
        for (id, (count, example)) in audit.changed {
            let mut issue = finding("deployment-changed", Severity::Warning, "Files changed outside Firefellow".into(),
                &changed_files_detail(count, &example));
            issue.mod_id = Some(id);
            issues.push(issue);
        }
    }
    if let Some(message) = crate::saves::latest_warning(ctx, active)? {
        issues.push(finding("save-plugins", Severity::Warning, "Check your latest save".into(), &message));
    }
    Ok(())
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// What a full check says about a mod's deployed files that are gone. The
/// fix button is offered only when no file changed, so the text must not
/// promise one otherwise.
fn missing_files_detail(count: usize, example: &Path, can_fix: bool) -> String {
    let (what, it) = if count == 1 {
        (format!("{} is gone from the game folder.", example.display()), "it")
    } else {
        (format!("{count} of this mod's files are gone from the game folder, such as {}.", example.display()), "them")
    };
    let next = if can_fix {
        format!("Deploy again to put {it} back.")
    } else {
        format!("Firefellow puts {it} back the next time it deploys.")
    };
    format!("{what} A game update, repair or another tool may have removed {it}. {next}")
}

/// A changed file stops being Hearth's: deploy and purge leave it alone.
fn changed_files_detail(count: usize, example: &Path) -> String {
    let (what, it) = if count == 1 {
        (format!("{} changed after Firefellow deployed it", example.display()), "it")
    } else {
        (format!("{count} of this mod's files changed after Firefellow deployed them, such as {}", example.display()), "them")
    };
    format!(
        "{what}, by you, the game or another tool. Firefellow won't overwrite or remove {it}. \
         To go back to the mod's version, delete {it} and deploy again."
    )
}

pub fn forget_mod(ctx: &AppCtx, mod_id: ModId) {
    lock(&ctx.app.state::<Health>().by_mod).forget(mod_id);
}

/// One problem as shown: possibly reported by several mods and the setup.
struct Shown {
    issue: Issue,
    mod_ids: Vec<ModId>,
}

/// Whether two reports are the same problem, to be shown once. Setup and
/// per-mod checks can report the same plugin problem (e.g. a missing master
/// seen at install and again after deploy), and several mods can need the
/// same framework or carry the same warning.
fn same_problem(a: &Issue, b: &Issue) -> bool {
    if a.code != b.code {
        return false;
    }
    if a.code.starts_with("deployment-") || a.code.starts_with("collection-") {
        return a.mod_id == b.mod_id && a.title == b.title && a.detail == b.detail;
    }
    match (&a.plugin, &b.plugin) {
        (Some(p), Some(q)) => p.eq_ignore_ascii_case(q),
        (None, None) => (a.fix.is_some() && a.fix == b.fix) || wording(a) == wording(b),
        _ => false,
    }
}

/// The text an issue has when shared by several mods.
fn wording(i: &Issue) -> (&str, &str) {
    match &i.shared {
        Some(shared) => (&shared.title, &shared.detail),
        None => (&i.title, &i.detail),
    }
}

/// Merges `all` into one entry per problem, at the highest severity reported,
/// linked to every mod that reports it. A setup-wide report's wording wins;
/// otherwise a problem from several mods uses its shared wording.
fn merge(mut all: Vec<Issue>) -> Vec<Shown> {
    all.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.mod_id.is_some().cmp(&b.mod_id.is_some()))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.mod_id.cmp(&b.mod_id))
    });
    let mut out: Vec<Shown> = Vec::with_capacity(all.len());
    for issue in all {
        match out.iter_mut().find(|shown| same_problem(&shown.issue, &issue)) {
            Some(kept) => {
                if let Some(id) = issue.mod_id
                    && !kept.mod_ids.contains(&id)
                {
                    kept.mod_ids.push(id);
                }
            }
            None => out.push(Shown { mod_ids: issue.mod_id.into_iter().collect(), issue }),
        }
    }
    for shown in &mut out {
        shown.mod_ids.sort_unstable();
        if shown.issue.mod_id.is_some()
            && shown.mod_ids.len() > 1
            && let Some(shared) = shown.issue.shared.clone()
        {
            shown.issue.title = shared.title;
            shown.issue.detail = shared.detail;
        }
        shown.issue.mod_id = shown.mod_ids.first().copied();
    }
    out.sort_by(|a, b| {
        b.issue.severity
            .cmp(&a.issue.severity)
            .then_with(|| a.issue.title.cmp(&b.issue.title))
    });
    out
}

/// The game's issues, one per problem. Other games' issues are left out.
fn all_issues(health: &Health, game: Option<&GameId>) -> Vec<Shown> {
    let Some(game) = game else { return Vec::new() };
    let mut all: Vec<Issue> = lock(&health.setup).get(game).cloned().unwrap_or_default();
    all.extend(lock(&health.by_mod).all(game).cloned());
    merge(all)
}

pub(crate) fn issue_views(health: &Health, game: Option<&GameId>) -> Vec<IssueView> {
    all_issues(health, game)
        .into_iter()
        .map(|shown| view(&shown.issue, shown.mod_ids))
        .collect()
}

/// The active game's issues.
pub(crate) fn active_issue_views(ctx: &AppCtx) -> Vec<IssueView> {
    let game = ctx.active_game_id().ok().flatten();
    issue_views(&ctx.app.state::<Health>(), game.as_ref())
}

#[tauri::command]
pub fn health_issues(ctx: State<'_, Ctx>) -> Vec<IssueView> {
    active_issue_views(&ctx)
}

/// The fix Hearth has for a problem right now.
pub(crate) struct OfferedFix {
    pub title: String,
    /// The text on its button.
    pub label: String,
    pub fix: Fix,
}

pub(crate) fn offered_fix(ctx: &AppCtx, active: &ActiveGame, id: &str) -> CmdResult<OfferedFix> {
    let health = ctx.app.state::<Health>();
    if !lock(&health.status).get(&active.def.id).is_some_and(|s| s.profile == active.profile && s.checked_at.is_some()) {
        return Err(CmdError::user("Check this profile again before applying a fix."));
    }
    let issue = all_issues(&health, Some(&active.def.id))
        .into_iter()
        .find(|shown| issue_id(&shown.issue) == id)
        .ok_or_else(|| CmdError::user("That problem has already been resolved."))?
        .issue;
    let fix = issue.fix.ok_or_else(|| CmdError::user("Firefellow can't fix that problem by itself."))?;
    Ok(OfferedFix { title: issue.title, label: fix_label(&fix), fix })
}

pub async fn apply_fix(ctx: &Ctx, id: &str) -> CmdResult<()> {
    let active = ctx.active()?;
    let offered = offered_fix(ctx, &active, id)?;
    run_fix(ctx, &active, offered.fix).await
}

pub(crate) async fn run_fix(ctx: &Ctx, active: &ActiveGame, fix: Fix) -> CmdResult<()> {
    match fix {
        Fix::EnablePlugin { name } => {
            let c = ctx.clone();
            crate::plugins::with_game_mutation(c, active.clone(), move |pm| {
                Ok(pm.set_active(&name, true)?)
            })
            .await?;
        }
        Fix::EnableMod { mod_id } => {
            let _guard = ctx.deploy_lock.lock().await;
            let current = ctx.active()?;
            if current.def.id != active.def.id || current.profile != active.profile || current.install.path != active.install.path {
                return Err(CmdError::user("The selected profile changed. Check again before enabling a mod."));
            }
            if ctx.store().set_profile_enabled(active.profile, &[mod_id], true)? == 0 {
                return Err(CmdError::user("This mod changed. Run the check again."));
            }
            ctx.emit("mods-changed", ());
            crate::deploy::run_locked(ctx, active, None).await?;
        }
        Fix::SortPlugins => {
            crate::plugins::sort_for(ctx.clone(), active.clone()).await?;
        }
        Fix::Redeploy => {
            crate::deploy::run_if_active(ctx, active).await?;
        }
        Fix::OpenNexusMod { domain, mod_id, .. } => {
            #[derive(Serialize, Clone)]
            struct Open {
                url: String,
            }
            ctx.emit(
                "open-browser",
                Open {
                    url: format!("https://www.nexusmods.com/{domain}/mods/{mod_id}?tab=files"),
                },
            );
            return Ok(());
        }
        Fix::OpenUrl { url } => {
            ctx.app
                .opener()
                .open_url(url, None::<&str>)
                .map_err(|e| CmdError::user(e.to_string()))?;
            return Ok(());
        }
    }
    let _guard = ctx.deploy_lock.lock().await;
    scan(ctx, true).await;
    ctx.emit("plugins-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn health_fix(ctx: State<'_, Ctx>, id: String) -> CmdResult<()> {
    apply_fix(ctx.inner(), &id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_health::SharedText;

    #[test]
    fn file_drift_details_match_the_count_and_the_offered_fix() {
        let one = Path::new("Data/textures/iron.dds");
        let missing = missing_files_detail(1, one, true);
        assert!(missing.starts_with("Data/textures/iron.dds is gone from the game folder."), "{missing}");
        assert!(missing.ends_with("Deploy again to put it back."), "{missing}");
        let unfixable = missing_files_detail(3, one, false);
        assert!(unfixable.starts_with("3 of this mod's files are gone"), "{unfixable}");
        assert!(!unfixable.contains("Deploy again"), "no button is offered, so none is promised: {unfixable}");
        let changed = changed_files_detail(2, one);
        assert!(changed.contains("Firefellow won't overwrite or remove them."), "{changed}");
        assert!(!changed.contains("identity") && !changed.contains("staging"), "{changed}");
        assert_eq!(capitalized("a newer revision is available"), "A newer revision is available");
        assert_eq!(capitalized(""), "");
    }

    #[test]
    fn missing_master_only_offers_an_unambiguous_disabled_provider() {
        let plugins = [PluginState {
            name: "Addon.esp".into(), active: true, is_master: false, is_light: false, is_medium: false,
            masters: vec!["Base.esm".into()], missing_masters: vec![],
        }];
        let mut inventory = Inventory::default();
        inventory.disabled.insert("base.esm".into(), vec![(3, "Base mod".into())]);
        let check = |inventory: &Inventory| {
            let mut problem = issue("missing-master", 1);
            problem.plugin = Some("Addon.esp".into());
            suggest_provider(&mut problem, &plugins, inventory);
            problem.fix
        };
        assert_eq!(check(&inventory), Some(Fix::EnableMod { mod_id: 3 }));
        inventory.available.push("BASE.ESM".into());
        assert_eq!(check(&inventory), None);
        inventory.available.clear();
        inventory.disabled.get_mut("base.esm").unwrap().push((4, "Other".into()));
        assert_eq!(check(&inventory), None);
    }

    fn issue(code: &str, mod_id: ModId) -> Issue {
        Issue {
            code: code.into(),
            severity: Severity::Warning,
            title: code.into(),
            detail: String::new(),
            mod_id: Some(mod_id),
            plugin: None,
            fix: None,
            shared: None,
        }
    }

    fn game(id: &str) -> GameId {
        GameId::new(id)
    }

    fn codes(issues: &ModIssues, id: ModId) -> Vec<String> {
        issues.get(id).unwrap_or_default().iter().map(|i| i.code.clone()).collect()
    }

    fn set(issues: &mut ModIssues, id: ModId, list: Vec<Issue>) {
        issues.set(id, Some(game("skyrimse")), list);
    }

    #[test]
    fn a_recheck_keeps_results_written_while_it_ran() {
        let mut issues = ModIssues::default();
        set(&mut issues, 1, vec![issue("old", 1)]);
        set(&mut issues, 2, vec![issue("old", 2)]);
        set(&mut issues, 3, vec![issue("old", 3)]);
        let started = issues.stamp();
        // While the recheck runs unlocked: mod 2 is installed again and mod 3
        // is removed.
        set(&mut issues, 2, vec![issue("fresh-install", 2)]);
        issues.forget(3);
        let next = HashMap::from([
            (1, vec![issue("recheck", 1)]),
            (2, vec![issue("recheck", 2)]),
            (3, vec![issue("recheck", 3)]),
        ]);
        issues.replace_older(&game("skyrimse"), started, next);
        assert_eq!(codes(&issues, 1), ["recheck"]);
        assert_eq!(codes(&issues, 2), ["fresh-install"]);
        assert!(codes(&issues, 3).is_empty());
    }

    #[test]
    fn a_recheck_drops_mods_it_no_longer_reports() {
        let mut issues = ModIssues::default();
        set(&mut issues, 1, vec![issue("old", 1)]);
        set(&mut issues, 2, vec![issue("old", 2)]);
        let started = issues.stamp();
        issues.replace_older(&game("skyrimse"), started, HashMap::from([(1, vec![issue("recheck", 1)])]));
        assert_eq!(codes(&issues, 1), ["recheck"]);
        assert!(issues.get(2).is_none());
        assert_eq!(issues.all(&game("skyrimse")).count(), 1);
    }

    #[test]
    fn only_the_active_games_issues_are_shown() {
        let health = Health::default();
        lock(&health.setup).insert(game("cyberpunk2077"), vec![Issue { mod_id: None, ..issue("needs-redscript", 0) }]);
        lock(&health.by_mod).set(1, Some(game("cyberpunk2077")), vec![issue("missing-cet", 1)]);
        lock(&health.by_mod).set(2, Some(game("hogwartslegacy")), vec![issue("missing-ue4ss", 2)]);

        let hogwarts: Vec<String> = issue_views(&health, Some(&game("hogwartslegacy"))).into_iter().map(|v| v.title).collect();
        assert_eq!(hogwarts, ["missing-ue4ss"]);
        let cyberpunk = issue_views(&health, Some(&game("cyberpunk2077")));
        assert_eq!(cyberpunk.len(), 2);
        assert!(issue_views(&health, Some(&game("eldenring"))).is_empty());
        assert!(issue_views(&health, None).is_empty());
    }

    #[test]
    fn a_recheck_of_one_game_keeps_the_other_games_issues() {
        let mut issues = ModIssues::default();
        issues.set(1, Some(game("cyberpunk2077")), vec![issue("download-corrupted", 1)]);
        issues.set(2, Some(game("hogwartslegacy")), vec![issue("old", 2)]);
        let started = issues.stamp();
        issues.replace_older(&game("hogwartslegacy"), started, HashMap::new());
        assert_eq!(codes(&issues, 1), ["download-corrupted"]);
        assert!(issues.get(2).is_none());
    }

    fn ban(mod_id: Option<ModId>) -> Issue {
        Issue {
            title: "Online play with modified files can ban you".into(),
            mod_id,
            fix: Some(Fix::OpenNexusMod { domain: "eldenring".into(), mod_id: 90, name: "Toggler".into() }),
            ..issue("online-ban", 0)
        }
    }

    fn needs_me2(name: &str, mod_id: ModId) -> Issue {
        Issue {
            title: format!("{name} needs Mod Engine 2"),
            detail: format!("{name} loads through Mod Engine 2."),
            fix: Some(Fix::OpenUrl { url: "https://example.com/me2".into() }),
            shared: Some(SharedText { title: "Mods need Mod Engine 2".into(), detail: "These mods load through Mod Engine 2.".into() }),
            ..issue("missing-mod-engine", mod_id)
        }
    }

    #[test]
    fn a_warning_from_several_mods_is_shown_once_listing_them() {
        let shown = merge(vec![ban(Some(4)), ban(Some(2)), ban(None), ban(Some(3))]);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].mod_ids, [2, 3, 4]);
        assert_eq!(shown[0].issue.mod_id, Some(2));
        assert_eq!(shown[0].issue.title, "Online play with modified files can ban you");
    }

    #[test]
    fn a_framework_several_mods_need_uses_the_shared_wording() {
        let shown = merge(vec![needs_me2("Merchant", 7), needs_me2("Cleavers", 3)]);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].mod_ids, [3, 7]);
        assert_eq!(shown[0].issue.title, "Mods need Mod Engine 2");
        assert_eq!(shown[0].issue.detail, "These mods load through Mod Engine 2.");
        // One mod keeps its own wording.
        let one = merge(vec![needs_me2("Merchant", 7)]);
        assert_eq!(one[0].issue.title, "Merchant needs Mod Engine 2");
        // The whole-setup report's wording wins, and still lists the mods.
        let setup = Issue {
            title: "Asset mods need Mod Engine 2".into(),
            mod_id: None,
            shared: None,
            ..needs_me2("", 0)
        };
        let with_setup = merge(vec![needs_me2("Merchant", 7), setup, needs_me2("Cleavers", 3)]);
        assert_eq!(with_setup.len(), 1);
        assert_eq!(with_setup[0].issue.title, "Asset mods need Mod Engine 2");
        assert_eq!(with_setup[0].mod_ids, [3, 7]);
    }

    #[test]
    fn different_problems_with_one_code_stay_apart() {
        let pair = |title: &str| Issue { title: title.into(), detail: title.into(), mod_id: None, ..issue("mod-file-override", 0) };
        let shown = merge(vec![pair("A overrides 1 file from B"), pair("C overrides 2 files from D")]);
        assert_eq!(shown.len(), 2);
        let ids: Vec<String> = shown.iter().map(|s| issue_id(&s.issue)).collect();
        assert_ne!(ids[0], ids[1]);
        assert!(ids.iter().all(|id| id.starts_with("mod-file-override|")));
    }

    #[test]
    fn a_plugin_problem_from_setup_and_install_is_shown_once_at_the_higher_severity() {
        let plugin = |severity, mod_id| Issue {
            severity,
            plugin: Some("Armor.esp".into()),
            mod_id,
            ..issue("missing-master", 0)
        };
        let shown = merge(vec![plugin(Severity::Warning, Some(5)), plugin(Severity::Error, None)]);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].issue.severity, Severity::Error);
        assert_eq!(shown[0].issue.mod_id, Some(5));
    }
}
