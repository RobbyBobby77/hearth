//! Health checks: run after every install (per mod) and every deploy (whole
//! setup). Issues are kept here so the UI can show them and apply fixes.

use crate::ctx::{ActiveGame, AppCtx, Ctx, blocking, lock};
use crate::error::{CmdError, CmdResult};
use hearth_core::{GameFamily, GameId, ModId, ModRecord, ModSource, ProfileMod};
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

/// Every plugin the game could load: the Data folder plus enabled mods.
fn available_plugins(ctx: &AppCtx, active: &ActiveGame, extra: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        plugins_in(&hearth_games::game_path(&active.install.path, &active.def.mod_dir)).collect();
    let store = ctx.store();
    let rows: Vec<ProfileMod> = store.profile_mods(active.profile).unwrap_or_default();
    for row in rows.iter().filter(|r| r.enabled) {
        if let Ok(Some(m)) = store.mod_by_id(row.mod_id) {
            let dir = if m.target == hearth_core::DeployTarget::GameRoot {
                m.staging_dir.join(&active.def.mod_dir)
            } else {
                m.staging_dir
            };
            names.extend(plugins_in(&dir));
        }
    }
    names.extend(plugins_in(extra));
    if active.def.family == GameFamily::OblivionRemastered {
        names.extend(plugins_in(&extra.join(&active.def.mod_dir)));
    }
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// Staging folders of the active profile's enabled mods, by mod id.
fn enabled_staging(ctx: &AppCtx, active: &ActiveGame) -> Vec<(ModId, PathBuf)> {
    let store = ctx.store();
    let rows: Vec<ProfileMod> = store.profile_mods(active.profile).unwrap_or_default();
    rows.iter()
        .filter(|r| r.enabled)
        .filter_map(|r| store.mod_by_id(r.mod_id).ok().flatten())
        .map(|m| (m.id, m.staging_dir))
        .collect()
}

fn run_mod_check(
    ctx: &AppCtx,
    active: &ActiveGame,
    record: &ModRecord,
    enabled: &[(ModId, PathBuf)],
    archive_md5: Option<&str>,
    expected_md5: Option<&str>,
) -> Vec<Issue> {
    let available = available_plugins(ctx, active, &record.staging_dir);
    let external_mods = hearth_games::game_external_mods(&active.def, &active.install.path, active.install.store)
        .ok().flatten();
    let my_games = hearth_games::game_my_games(&active.def, &active.install.path, active.install.store)
        .ok().flatten();
    // Frameworks (SKSE plugins, CET, RED4ext, ...) installed in Hearth count
    // even before they're deployed.
    let others: Vec<&Path> = enabled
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
        available_plugins: &available,
        other_enabled_staging: &others,
    })
}

/// Re-runs per-mod checks for every enabled mod (after a deploy), so a
/// warning like "needs Cyber Engine Tweaks" clears once CET is installed, and
/// appears when it's disabled. Disabled mods' warnings are dropped. The
/// download-integrity result can only be computed at install, so it's kept.
fn recheck_mods(ctx: &AppCtx, active: &ActiveGame) {
    let enabled = enabled_staging(ctx, active);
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
    for (id, _) in &enabled {
        let Ok(Some(record)) = ctx.store().mod_by_id(*id) else {
            continue;
        };
        // A purge leaves the profile enabled but its files are no longer live.
        let mut issues = if removed { Vec::new() } else {
            run_mod_check(ctx, active, &record, &enabled, None, None)
        };
        if let Some(old) = corrupted.get(id) {
            issues.extend(old.iter().cloned());
        }
        if !issues.is_empty() {
            next.insert(*id, issues);
        }
    }
    lock(&health.by_mod).replace_older(&active.def.id, started, next);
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
    let issues = blocking(move || {
        let enabled = enabled_staging(&ctx2, &active2);
        Ok(run_mod_check(
            &ctx2,
            &active2,
            &record2,
            &enabled,
            archive_md5.as_deref(),
            expected_md5.as_deref(),
        ))
    })
    .await
    .unwrap_or_default();
    let health = ctx.app.state::<Health>();
    let views = issues.iter().map(|i| view(i, i.mod_id.into_iter().collect())).collect();
    lock(&health.by_mod).set(record.id, Some(active.def.id.clone()), issues);
    ctx.emit("health-changed", ());
    views
}

/// Re-checks the whole setup (after a deploy or a fix).
pub async fn check_setup(ctx: &Ctx) {
    let Ok(active) = ctx.active() else { return };
    let game = active.def.id.clone();
    let ctx2 = ctx.clone();
    let res = blocking(move || {
        recheck_mods(&ctx2, &active);
        if active.def.family == GameFamily::BaldursGate3 {
            return crate::baldurs_gate_3::check(&active);
        }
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
        if active.def.family == GameFamily::RedEngine {
            match crate::cyberpunk::override_issues(&ctx2, &active) {
                Ok(extra) => issues.extend(extra),
                Err(error) => tracing::warn!(%error, "archive override check failed"),
            }
        }
        if active.def.family == GameFamily::KingdomCome {
            match crate::kingdom_come::setup_issues(&ctx2, &active) {
                Ok(extra) => issues.extend(extra),
                Err(error) => tracing::warn!(%error, "kingdom come check failed"),
            }
        }
        if active.def.family == GameFamily::EldenRing {
            match crate::elden_ring::setup_issues(&ctx2, &active) {
                Ok(extra) => issues.extend(extra),
                Err(error) => tracing::warn!(%error, "elden ring check failed"),
            }
        }
        if active.def.family == GameFamily::HogwartsLegacy {
            match crate::hogwarts::setup_issues(&ctx2, &active) {
                Ok(extra) => issues.extend(extra),
                Err(error) => tracing::warn!(%error, "hogwarts legacy check failed"),
            }
        }
        Ok(issues)
    })
    .await;
    match res {
        Ok(issues) => {
            lock(&ctx.app.state::<Health>().setup).insert(game, issues);
            ctx.emit("health-changed", ());
        }
        Err(e) => tracing::warn!(error = %e, "setup health check failed"),
    }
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

fn current_fix(ctx: &AppCtx, game: &GameId, id: &str) -> Option<Fix> {
    all_issues(&ctx.app.state::<Health>(), Some(game))
        .into_iter()
        .find(|shown| issue_id(&shown.issue) == id)?
        .issue
        .fix
}

pub async fn apply_fix(ctx: &Ctx, id: &str) -> CmdResult<()> {
    let active = ctx.active()?;
    let fix = current_fix(ctx, &active.def.id, id)
        .ok_or_else(|| CmdError::user("That problem has already been resolved."))?;
    run_fix(ctx, &active, fix).await
}

async fn run_fix(ctx: &Ctx, active: &ActiveGame, fix: Fix) -> CmdResult<()> {
    match fix {
        Fix::EnablePlugin { name } => {
            let c = ctx.clone();
            crate::plugins::with_game_mutation(c, active.clone(), move |pm| {
                Ok(pm.set_active(&name, true)?)
            })
            .await?;
        }
        Fix::EnableMod { mod_id } => {
            {
                let store = ctx.store();
                if let Some(mut row) = store
                    .profile_mods(active.profile)?
                    .into_iter()
                    .find(|r| r.mod_id == mod_id)
                {
                    row.enabled = true;
                    store.set_profile_mod(&row)?;
                }
            }
            crate::deploy::run_if_active(ctx, active).await?;
            ctx.emit("mods-changed", ());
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
    check_setup(ctx).await;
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
