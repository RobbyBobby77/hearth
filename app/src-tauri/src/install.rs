//! Installing archives: extract → analyze → (FOMOD wizard | manual root) →
//! stage → record. Extraction happens next to the staging folder so staging is
//! a cheap hardlink pass on the same volume.

use crate::ctx::{ActiveGame, AppCtx, Ctx, blocking, lock};
use crate::dto::{
    DuplicateModView, FomodGroupView, FomodOptionView, FomodStepView, FomodView, GroupKindView,
    InstallOutcome, ModView, OptionStateView, SelectionsView,
};
use crate::error::{CmdError, CmdResult};
use crate::mod_updates::{Replacement, UpdateOutcome};
use hearth_collections::{FomodChoices, FomodGroup, FomodStep};
use hearth_core::store::{CollectionMembership, NewMod};
use hearth_core::{GameFamily, GameId, ModRecord, ModSource, NexusRef};
use hearth_install::fomod::{self, FomodEnv, GroupType, ModuleConfig, PluginType, Selections};
use hearth_install::{Analysis, ExtractCancel, InstallError, InstallPlan};
use regex::Regex;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock};
use tauri::{Manager, State};

/// What we know about a mod before installing it (from a download, a
/// collection manifest, or just the archive's file name).
#[derive(Debug, Default)]
pub struct InstallMeta {
    pub name: String,
    pub version: Option<String>,
    pub author: Option<String>,
    pub source: Option<ModSource>,
    /// The download record this came from (marked installed afterwards).
    pub download: Option<u64>,
    /// MD5 of the archive, for the integrity health check.
    pub archive_md5: Option<String>,
    /// True when `name` was only guessed from the archive's file name.
    pub name_is_guess: bool,
    pub replacement: Option<Replacement>,
    pub(crate) collection: Option<CollectionMembership>,
    pub(crate) fomod_choices: Option<FomodChoices>,
    /// Nexus category id, mapped onto a cached category row at install time.
    pub nexus_category_id: Option<u64>,
    /// Whether to ask the player first when this mod is already installed.
    pub duplicates: Duplicates,
    /// A collection's earlier install of this bundled mod: kept when its
    /// files are the same, replaced in place when they changed.
    pub(crate) reuse: Option<ModRecord>,
}

/// What an install does when the same mod is already installed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Duplicates {
    /// Install it anyway. Collections and updates match installed mods
    /// themselves, so they never stop to ask.
    #[default]
    Allow,
    /// Stop and ask: replace the installed mod, add a copy, or cancel.
    /// Used when the player installs a file or a download.
    Ask,
}

/// The installed mod an install would duplicate: the same Nexus file, the
/// same archive file name, or the same name and version. The oldest one wins.
pub(crate) fn find_duplicate<'a>(mods: &'a [ModRecord], meta: &InstallMeta) -> Option<&'a ModRecord> {
    let name = meta.name.trim();
    let version = meta.version.as_deref().map(str::trim).filter(|v| !v.is_empty());
    let same = |m: &ModRecord| match (&meta.source, &m.source) {
        (Some(ModSource::Nexus(new)), Some(ModSource::Nexus(old)))
            if new.domain.eq_ignore_ascii_case(&old.domain) && new.mod_id == old.mod_id =>
        {
            match (new.file_id, old.file_id) {
                (Some(a), Some(b)) => a == b,
                // An archive name carries the mod id and version, not the file id.
                _ => same_name_and_version(m, name, version),
            }
        }
        (Some(ModSource::Nexus(_)), Some(ModSource::Nexus(_))) => false,
        (Some(ModSource::Archive { path: new }), Some(ModSource::Archive { path: old }))
            if file_names_match(new, old) =>
        {
            true
        }
        _ => same_name_and_version(m, name, version),
    };
    mods.iter().filter(|m| same(m)).min_by_key(|m| m.id)
}

fn same_name_and_version(m: &ModRecord, name: &str, version: Option<&str>) -> bool {
    let Some(version) = version else { return false };
    !name.is_empty()
        && m.name.trim().eq_ignore_ascii_case(name)
        && m.version.as_deref().map(str::trim).is_some_and(|v| v.eq_ignore_ascii_case(version))
}

fn file_names_match(a: &Path, b: &Path) -> bool {
    match (a.file_name(), b.file_name()) {
        (Some(a), Some(b)) => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
        _ => false,
    }
}

/// "Better Armor (copy 2)": the first copy number no installed mod uses.
pub(crate) fn copy_name(name: &str, mods: &[ModRecord]) -> String {
    let base = name.trim();
    (2..)
        .map(|n| format!("{base} (copy {n})"))
        .find(|candidate| !mods.iter().any(|m| m.name.trim().eq_ignore_ascii_case(candidate)))
        .unwrap_or_else(|| base.to_string())
}

impl InstallMeta {
    /// Fills gaps from a FOMOD's own info (name, version, author).
    fn enrich_from_fomod(&mut self, cfg: &ModuleConfig) {
        let info = cfg.info.as_ref();
        let fomod_name = info
            .and_then(|i| i.name.clone())
            .filter(|n| !n.trim().is_empty())
            .or_else(|| Some(cfg.module_name.clone()).filter(|n| !n.trim().is_empty()));
        if self.name_is_guess
            && let Some(n) = fomod_name {
                self.name = n.trim().to_string();
                self.name_is_guess = false;
            }
        if self.version.is_none() {
            self.version = info.and_then(|i| i.version.clone()).filter(|v| !v.trim().is_empty());
        }
        if self.author.is_none() {
            self.author = info.and_then(|i| i.author.clone()).filter(|a| !a.trim().is_empty());
        }
    }
}

pub enum SessionKind {
    // Boxed: a parsed installer is large and sessions sit in a map.
    Fomod { config: Box<ModuleConfig>, base: PathBuf, env: FomodEnv },
    Manual,
    /// Extracted, and waiting for the player to say what to do about the
    /// installed mod it duplicates.
    Duplicate { analysis: Box<Analysis>, existing: hearth_core::ModId },
}

pub struct InstallSession {
    pub game: GameId,
    /// Private working folder (deleted when the session ends).
    pub work_dir: PathBuf,
    pub extracted: PathBuf,
    pub meta: InstallMeta,
    pub kind: SessionKind,
}

static NEXUS_NAME: LazyLock<Regex> = LazyLock::new(|| {
    // "SkyUI_5_2_SE-12604-5-2SE-1575215512" → name, mod id, version, upload time
    Regex::new(r"^(?P<name>.+?)-(?P<id>\d+)-(?P<ver>[0-9A-Za-z][0-9A-Za-z-]*?)-(?P<ts>\d{9,11})$").unwrap()
});

/// Best-effort metadata from an archive's file name (Nexus names encode the
/// mod id and version).
pub fn meta_from_filename(archive: &Path, domain: &str) -> InstallMeta {
    let stem = archive.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(c) = NEXUS_NAME.captures(&stem) {
        let mod_id: u64 = c["id"].parse().unwrap_or(0);
        return InstallMeta {
            name: c["name"].replace('_', " ").trim().to_string(),
            version: Some(c["ver"].replace('-', ".")),
            author: None,
            source: match mod_id {
                0 => None,
                // Hearth may not know the page of a game set up on this PC.
                _ if domain.is_empty() => Some(ModSource::Archive { path: archive.to_path_buf() }),
                _ => Some(ModSource::Nexus(NexusRef { domain: domain.to_string(), mod_id, file_id: None })),
            },
            name_is_guess: true,
            ..Default::default()
        };
    }
    InstallMeta {
        name: stem.replace('_', " ").trim().to_string(),
        source: Some(ModSource::Archive { path: archive.to_path_buf() }),
        name_is_guess: true,
        ..Default::default()
    }
}

/// Windows-safe folder name for a mod's staging directory.
fn folder_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .take(80)
        .collect();
    // Trim after shortening: Windows drops a trailing space or dot from a folder
    // name, and a cut can leave one, so the record wouldn't match the folder.
    let cleaned = cleaned.trim().trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        return "mod".into();
    }
    let stem = cleaned.split('.').next().unwrap_or(cleaned).trim_end().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved { format!("_{cleaned}") } else { cleaned.to_owned() }
}

/// Before 0.2.13 a long mod name could be cut so that it ended in a space or a
/// dot. Windows drops those when it creates the folder, so the saved path no
/// longer matched it: health checks saw no files and removal refused. Point
/// such records at the folder that actually exists.
pub(crate) fn repair_staging_names(store: &hearth_core::store::Store) {
    let Ok(installs) = store.installs() else { return };
    for install in installs {
        let Ok(mods) = store.mods_for_game(&install.game) else { continue };
        for mut m in mods {
            let Some(name) = m.staging_dir.file_name().and_then(|n| n.to_str()) else { continue };
            let fixed = name.trim_end_matches([' ', '.']);
            if fixed.len() == name.len() || fixed.is_empty() {
                continue;
            }
            let Some(parent) = m.staging_dir.parent() else { continue };
            let repaired = parent.join(fixed);
            if !repaired.is_dir() {
                continue;
            }
            m.staging_dir = repaired;
            match store.update_mod(&m) {
                Ok(()) => tracing::info!(mod_id = m.id, "repaired a mod folder path that ended in a space or dot"),
                Err(error) => tracing::warn!(%error, mod_id = m.id, "couldn't repair a mod folder path"),
            }
        }
    }
}

/// A game Hearth no longer ships can still be the saved active game.
/// Switch to a managed game Hearth still knows, or clear the selection.
pub(crate) fn repair_active_game(store: &hearth_core::store::Store) {
    let Ok(Some(active)) = store.get_setting::<hearth_core::GameId>("active_game") else { return };
    let games = crate::custom_games::all_games(store);
    let supported = |id: &GameId| games.iter().any(|game| &game.id == id);
    if supported(&active) {
        return;
    }
    let next = store
        .installs()
        .ok()
        .and_then(|installs| installs.into_iter().map(|i| i.game).find(supported));
    let result = match &next {
        Some(id) => store.set_setting("active_game", id),
        None => store.delete_setting("active_game"),
    };
    match result {
        Ok(()) => tracing::info!(from = %active, to = ?next.as_ref().map(|id| id.to_string()), "active game is no longer supported"),
        Err(error) => tracing::warn!(%error, "couldn't move off an unsupported active game"),
    }
}

/// An empty staging folder claimed with `create_dir`. Collection items
/// install concurrently, and checking `exists()` let two same-named mods pick
/// the same folder long before either was published. `publish` accepts the
/// empty reservation; dropping it without `keep` removes it again.
struct ReservedDir {
    path: PathBuf,
    kept: bool,
    /// Set once this install staged its files here. Until the mod record is
    /// saved nothing else tracks them, so dropping removes them too.
    filled: bool,
}

impl ReservedDir {
    fn path(&self) -> &Path {
        &self.path
    }

    fn mark_filled(&mut self) {
        self.filled = true;
    }

    fn keep(mut self) -> PathBuf {
        self.kept = true;
        std::mem::take(&mut self.path)
    }
}

impl Drop for ReservedDir {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        if self.filled {
            cleanup(std::mem::take(&mut self.path));
        // remove_dir only removes an empty folder, so a published mod is never touched.
        } else if let Err(error) = std::fs::remove_dir(&self.path) {
            tracing::warn!(path = %self.path.display(), %error, "couldn't remove an unused staging folder");
        }
    }
}

fn staging_error(error: std::io::Error) -> CmdError {
    CmdError::user(format!(
        "Couldn't create a folder for this mod in the staging folder ({error}). Check that Firefellow can write there, then try again."
    ))
}

fn reserve_dir(root: &Path, name: &str) -> std::io::Result<ReservedDir> {
    std::fs::create_dir_all(root)?;
    let base = folder_name(name);
    let mut candidate = root.join(&base);
    let mut n = 2;
    loop {
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(ReservedDir { path: candidate, kept: false, filled: false }),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                candidate = root.join(format!("{base} ({n})"));
                n += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Versions FOMOD conditions compare against, read from the game executable
/// and the script extender loader like Vortex does. Unreadable means unknown.
fn installed_versions(game_root: &Path, def: &hearth_core::GameDef) -> (Option<String>, Option<String>) {
    let version = |rel: &str| {
        hearth_core::file_version::file_version(&game_root.join(rel)).map(hearth_core::file_version::to_string)
    };
    (version(&def.executable), def.script_extender.as_deref().and_then(version))
}

/// Facts about the current setup that FOMOD conditions can test.
fn fomod_env(ctx: &AppCtx, active: &ActiveGame) -> FomodEnv {
    let mut env = FomodEnv::default();
    (env.game_version, env.script_extender_version) = installed_versions(&active.install.path, &active.def);
    let manifest = ctx.paths.deploy_manifests().join(format!("{}.json", active.def.id));
    if let Ok(m) = hearth_deploy::Manifest::load(&manifest) {
        let data_prefix = format!("{}/", active.def.mod_dir.to_ascii_lowercase());
        env.installed_files = m
            .files()
            .filter_map(|f| {
                let path = f.rel_path.to_string_lossy().replace('\\', "/").to_lowercase();
                if f.target == hearth_core::DeployTarget::ModDir {
                    Some(path)
                } else if active.def.family == GameFamily::OblivionRemastered {
                    Some(path.strip_prefix(&data_prefix).unwrap_or(&path).to_owned())
                } else {
                    None
                }
            })
            .collect();
    }
    if active.def.family.uses_bethesda_plugins()
        && let Ok(mut pm) = crate::plugins::manager(ctx, active)
            && let Ok(list) = pm.load() {
                env.active_plugins =
                    list.into_iter().filter(|p| p.active).map(|p| p.name.to_lowercase()).collect();
            }
    env
}

fn to_selections(dense: &SelectionsView) -> Selections {
    let mut sel = Selections::default();
    for (s, groups) in dense.iter().enumerate() {
        for (g, opts) in groups.iter().enumerate() {
            sel.set(s, g, opts.iter().copied());
        }
    }
    sel
}

fn to_dense(cfg: &ModuleConfig, sel: &Selections) -> SelectionsView {
    cfg.steps
        .iter()
        .enumerate()
        .map(|(s, step)| {
            (0..step.groups.len())
                .map(|g| sel.group(s, g).map(|set| set.iter().copied().collect()).unwrap_or_default())
                .collect()
        })
        .collect()
}

fn option_state(t: PluginType) -> OptionStateView {
    match t {
        PluginType::Required => OptionStateView::Required,
        PluginType::Optional => OptionStateView::Optional,
        PluginType::Recommended => OptionStateView::Recommended,
        PluginType::NotUsable => OptionStateView::NotUsable,
        PluginType::CouldBeUsable => OptionStateView::CouldBeUsable,
    }
}

fn group_kind(t: GroupType) -> GroupKindView {
    match t {
        GroupType::SelectExactlyOne => GroupKindView::ExactlyOne,
        GroupType::SelectAtMostOne => GroupKindView::AtMostOne,
        GroupType::SelectAtLeastOne => GroupKindView::AtLeastOne,
        GroupType::SelectAll => GroupKindView::All,
        GroupType::SelectAny => GroupKindView::Any,
    }
}

/// Resolves a FOMOD image path (relative to the archive) to a file we can show.
fn image(base: &Path, rel: Option<&str>) -> Option<String> {
    let rel = rel?.replace('\\', "/");
    if rel.split('/').any(|p| p == "..") {
        return None;
    }
    // FOMOD paths are case-insensitive; find the real casing component by component.
    let mut path = base.to_path_buf();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let next = std::fs::read_dir(&path)
            .ok()?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))?
            .path();
        path = next;
    }
    path.is_file().then(|| path.display().to_string())
}

fn fomod_view(session: &str, meta: &InstallMeta, cfg: &ModuleConfig, base: &Path, sel: &Selections, env: &FomodEnv) -> FomodView {
    let steps = cfg
        .steps
        .iter()
        .enumerate()
        .map(|(s, step)| FomodStepView {
            name: step.name.clone(),
            groups: step
                .groups
                .iter()
                .enumerate()
                .map(|(g, group)| FomodGroupView {
                    name: group.name.clone(),
                    kind: group_kind(group.kind),
                    options: group
                        .plugins
                        .iter()
                        .enumerate()
                        .map(|(p, plugin)| FomodOptionView {
                            name: plugin.name.clone(),
                            description: plugin.description.clone(),
                            image: image(base, plugin.image.as_deref()),
                            state: option_state(
                                fomod::plugin_type(cfg, sel, env, s, g, p)
                                    .unwrap_or(plugin.type_descriptor.default_type),
                            ),
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    FomodView {
        session: session.to_string(),
        mod_name: if cfg.module_name.trim().is_empty() { meta.name.clone() } else { cfg.module_name.clone() },
        image: image(base, cfg.module_image.as_ref().and_then(|i| i.path.as_deref())),
        steps,
        visible_steps: fomod::visible_steps(cfg, sel, env),
        selections: to_dense(cfg, sel),
    }
}

/// A cached Nexus category row, when the list has already been fetched.
/// Leaving this empty keeps the mod pending for the gentle backfill.
fn nexus_category_row(ctx: &Ctx, game: &GameId, nexus_id: Option<u64>) -> Option<hearth_core::CategoryId> {
    let nexus_id = nexus_id.filter(|id| *id > 0)?;
    ctx.store().categories(game).ok()?.into_iter().find_map(|category| {
        (category.kind == hearth_core::CategoryKind::Nexus && category.nexus_id == Some(nexus_id)).then_some(category.id)
    })
}

/// Stages a resolved plan and records the mod in the active profile.
async fn finalize(
    ctx: &Ctx,
    active: &ActiveGame,
    mut plan: InstallPlan,
    mut meta: InstallMeta,
    cancel: ExtractCancel<'_>,
) -> CmdResult<ModView> {
    if cancel.is_cancelled() {
        return Err(InstallError::Cancelled.into());
    }
    if plan.files.is_empty() {
        return Err(CmdError::user("Nothing to install: the selected options contain no files."));
    }
    rewrite_placeholders(active, &mut plan, &meta.name);
    if let Some(existing) = meta.reuse.take() {
        if existing.target == plan.target && existing.game == active.def.id {
            let (planned, staged) = (plan.clone(), existing.staging_dir.clone());
            if matches!(blocking(move || Ok(same_files(&planned, &staged)?)).await, Ok(true)) {
                return installed_view(ctx, active, &existing);
            }
        }
        // The files changed: reinstall in place so the mod keeps its place and state.
        meta.replacement = Some(Replacement { original: existing, finished: None, reinstall: false });
    }
    if let Some(replacement) = meta.replacement.take() {
        return replace(ctx, active, plan, meta, replacement).await;
    }
    let mut reserved = reserve_dir(&active.staging_root, &meta.name).map_err(staging_error)?;
    let sink = ctx.progress_sink();
    let target = plan.target;
    let dir2 = reserved.path().to_path_buf();
    let stats = blocking(move || {
        hearth_install::apply_plan(&plan, &dir2, sink)?;
        Ok(crate::mods::measure(&dir2))
    })
    .await?;
    reserved.mark_filled();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    if let Some(collection) = meta.collection.as_mut() {
        collection.tested_version = collection.tested_version.take().or_else(|| meta.version.clone());
    }
    // The store mutex is not reentrant. Resolve the category before insert;
    // doing it inside that call deadlocks when a Nexus category id is set.
    let category_id = nexus_category_row(ctx, &active.def.id, meta.nexus_category_id);
    let store = ctx.store();
    if cancel.is_cancelled() {
        drop(store);
        drop(reserved);
        return Err(InstallError::Cancelled.into());
    }
    let new = NewMod {
        game: active.def.id.clone(),
        name: meta.name.clone(),
        version: meta.version.clone(),
        author: meta.author.clone(),
        source: meta.source.clone(),
        staging_dir: reserved.path().to_path_buf(),
        target,
        installed_at: now,
        category_id,
    };
    let (record, row) = record_staged(&store, reserved, &new, active.profile, &meta)?;
    let categories = store.categories(&active.def.id)?;
    drop(store);
    lock(&ctx.stats).insert(record.id, stats);
    if let Some(id) = meta.download {
        crate::downloads::mark_installed(ctx, id);
    }
    // Health checks never block the install from completing.
    let (c, a, r, md5) = (ctx.clone(), active.clone(), record.clone(), meta.archive_md5.clone());
    tauri::async_runtime::spawn(async move {
        crate::health::check_installed(&c, &a, &r, md5).await;
    });
    // Nexus named the mod's category, but Hearth hadn't fetched the game's
    // category list yet.
    if record.category_id.is_none()
        && let Some(nexus_category) = meta.nexus_category_id.filter(|id| *id > 0)
    {
        crate::categories::after_install(ctx.clone(), active.def.id.clone(), record.id, nexus_category);
    }
    Ok(crate::mods::view(&record, &row, stats, Default::default(), &categories))
}

/// Whether a mod's staging folder holds exactly the files a plan would stage,
/// with the same contents. Folder names compare without case, like Windows.
fn same_files(plan: &InstallPlan, staging: &Path) -> std::io::Result<bool> {
    let mut staged = std::collections::HashMap::new();
    for entry in walkdir::WalkDir::new(staging).follow_links(false) {
        let entry = entry.map_err(std::io::Error::other)?;
        if entry.file_type().is_dir() {
            continue;
        }
        if !entry.file_type().is_file() {
            return Ok(false);
        }
        let relative = entry.path().strip_prefix(staging).map_err(std::io::Error::other)?;
        let key = relative.to_string_lossy().replace('\\', "/").to_lowercase();
        if staged.insert(key, entry.into_path()).is_some() {
            return Ok(false);
        }
    }
    if staged.len() != plan.files.len() {
        return Ok(false);
    }
    for file in &plan.files {
        let key = file.dst.replace('\\', "/").trim_start_matches('/').to_lowercase();
        let Some(old) = staged.remove(&key) else { return Ok(false) };
        if !same_contents(&file.src, &old)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_contents(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    if std::fs::metadata(a)?.len() != std::fs::metadata(b)?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    let (mut left, mut right) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    loop {
        let read = a.read(&mut left)?;
        if read == 0 {
            return Ok(b.read(&mut right[..1])? == 0);
        }
        b.read_exact(&mut right[..read])?;
        if left[..read] != right[..read] {
            return Ok(false);
        }
    }
}

/// The view of a mod that is already installed and stays as it is.
fn installed_view(ctx: &Ctx, active: &ActiveGame, record: &ModRecord) -> CmdResult<ModView> {
    let (row, categories) = {
        let store = ctx.store();
        let row = store
            .profile_mods(active.profile)?
            .into_iter()
            .find(|row| row.mod_id == record.id)
            .ok_or_else(|| CmdError::user("This mod is missing from the active profile."))?;
        (row, store.categories(&active.def.id)?)
    };
    let stats = lock(&ctx.stats)
        .get(&record.id)
        .copied()
        .unwrap_or_else(|| crate::mods::measure(&record.staging_dir));
    let conflicts = lock(&ctx.conflicts).get(&record.id).copied().unwrap_or_default();
    Ok(crate::mods::view(record, &row, stats, conflicts, &categories))
}

/// Saves the record for a staged mod. The folder stays reserved until the
/// record is committed, so a database error removes the staged files instead
/// of leaving them in the staging folder with nothing tracking them.
fn record_staged(
    store: &hearth_core::store::Store,
    reserved: ReservedDir,
    new: &NewMod,
    profile: hearth_core::ProfileId,
    meta: &InstallMeta,
) -> hearth_core::Result<(hearth_core::ModRecord, hearth_core::ProfileMod)> {
    let saved = store.insert_mod_for_profiles(new, profile, meta.fomod_choices.as_ref(), meta.collection.as_ref())?;
    reserved.keep();
    Ok(saved)
}

fn rewrite_placeholders(active: &ActiveGame, plan: &mut InstallPlan, name: &str) {
    rewrite_elden_placeholder(active, plan, name);
    rewrite_hogwarts_placeholder(active, plan, name);
}

fn rewrite_hogwarts_placeholder(active: &ActiveGame, plan: &mut InstallPlan, name: &str) {
    if active.def.family != GameFamily::HogwartsLegacy {
        return;
    }
    let id = hearth_core::hogwarts::sanitize_mod_id(name);
    let id = if id.is_empty() { "mod".to_string() } else { id };
    const PAK: &str = "Phoenix/Content/Paks/~mods/__hearth_mod__/";
    const LUA: &str = "Phoenix/Binaries/Win64/Mods/__hearth_mod__/";
    for file in &mut plan.files {
        let dst = file.dst.replace('\\', "/");
        if let Some(rest) = dst.strip_prefix(PAK) {
            file.dst = format!("Phoenix/Content/Paks/~mods/{id}/{rest}");
        } else if let Some(rest) = dst.strip_prefix(LUA) {
            file.dst = format!("Phoenix/Binaries/Win64/Mods/{id}/{rest}");
        }
    }
}

fn rewrite_elden_placeholder(active: &ActiveGame, plan: &mut InstallPlan, name: &str) {
    if active.def.family != GameFamily::EldenRing {
        return;
    }
    let id = hearth_core::elden::sanitize_mod_id(name);
    let id = if id.is_empty() { "mod".to_string() } else { id };
    const PREFIX: &str = "Game/modengine2/mod/__hearth_mod__/";
    for file in &mut plan.files {
        let dst = file.dst.replace('\\', "/");
        if let Some(rest) = dst.strip_prefix(PREFIX) {
            file.dst = format!("Game/modengine2/mod/{id}/{rest}");
        }
    }
}

async fn replace(
    ctx: &Ctx, active: &ActiveGame, mut plan: InstallPlan, meta: InstallMeta, replacement: Replacement,
) -> CmdResult<ModView> {
    rewrite_placeholders(active, &mut plan, &meta.name);
    let _guard = ctx.deploy_lock.lock().await;
    let current = ctx.active()?;
    let expected = &replacement.original;
    if current.def.id != expected.game || current.install.path != active.install.path
        || current.staging_root != active.staging_root
    {
        return Err(CmdError::user("The active game changed. Switch back before updating this mod."));
    }
    let active = current;
    let (old, row, categories) = {
        let store = ctx.store();
        let old = store.mod_by_id(expected.id)?
            .filter(|m| m.game == expected.game && m.source == expected.source && m.staging_dir == expected.staging_dir)
            .ok_or_else(|| CmdError::user("This mod changed while the update was downloading. Check for updates again."))?;
        let row = store.profile_mods(active.profile)?.into_iter().find(|row| row.mod_id == old.id)
            .ok_or_else(|| CmdError::user("This mod is missing from the active profile."))?;
        (old, row, store.categories(&active.def.id)?)
    };
    let reserved =
        reserve_dir(&active.staging_root, &format!(".hearth-update-{}", old.id)).map_err(staging_error)?;
    let target = plan.target;
    let sink = ctx.progress_sink();
    let staged = reserved.path().to_path_buf();
    let stats = blocking(move || {
        hearth_install::apply_plan(&plan, &staged, sink)?;
        Ok(crate::mods::measure(&staged))
    }).await?;
    let dir = reserved.keep();
    let mut new = old.clone();
    new.version = meta.version;
    new.author = meta.author.or(new.author);
    new.source = meta.source;
    new.staging_dir = dir.clone();
    new.target = target;

    let result = match crate::deploy::run_locked(ctx, &active, Some(&new)).await {
        Ok(_) => {
            let store = ctx.store();
            // A rename may have arrived during deployment.
            if let Ok(Some(latest)) = store.mod_by_id(new.id) {
                new.name = latest.name;
            }
            store.replace_mod(&new, meta.fomod_choices.as_ref()).map_err(CmdError::from)
        }
        Err(e) => Err(e),
    };
    if let Err(error) = result {
        if let Err(restore_error) = crate::deploy::run_locked(ctx, &active, None).await {
            tracing::error!(%restore_error, "couldn't redeploy previous mod version");
            return Err(CmdError::user(format!(
                "The previous version is still installed, but Firefellow couldn't redeploy it. {error}"
            )));
        }
        cleanup(dir);
        return Err(error);
    }

    if old.staging_dir.starts_with(&active.staging_root) && old.staging_dir != active.staging_root {
        cleanup(old.staging_dir);
    }
    lock(&ctx.stats).insert(new.id, stats);
    if let Some(id) = meta.download {
        crate::downloads::mark_installed(ctx, id);
    }
    ctx.emit("mods-changed", ());
    ctx.emit("mod-updates-changed", ());
    ctx.emit("plugins-changed", ());
    let (c, a, record, md5) = (ctx.clone(), active.clone(), new.clone(), meta.archive_md5);
    tauri::async_runtime::spawn(async move {
        crate::health::check_setup(&c).await;
        crate::health::check_installed(&c, &a, &record, md5).await;
    });
    if let Some(finished) = replacement.finished {
        let _ = finished.send(UpdateOutcome::Updated { version: new.version.clone(), enabled: row.enabled });
    } else {
        let done = if replacement.reinstall { "Reinstalled" } else { "Updated" };
        ctx.toast("ok", format!("{done} {}", new.name), new.version.clone());
    }
    let conflicts = lock(&ctx.conflicts).get(&new.id).copied().unwrap_or_default();
    Ok(crate::mods::view(&new, &row, stats, conflicts, &categories))
}

/// Removes an install's extraction folder and its asset access.
fn cleanup_work(ctx: &AppCtx, work_dir: PathBuf) {
    // Each install allowed its own folder in the asset scope for FOMOD images.
    // Tauri has no way to drop an allowed path, so forbid it: the folder name
    // is unique, and a forbidden path wins over an allowed one.
    if let Err(e) = ctx.app.asset_protocol_scope().forbid_directory(&work_dir, true) {
        tracing::warn!(error = %e, "couldn't revoke asset access to work folder");
    }
    cleanup(work_dir);
}

fn cleanup(work_dir: PathBuf) {
    std::thread::spawn(move || {
        if let Err(e) = std::fs::remove_dir_all(&work_dir) {
            tracing::warn!(path = %work_dir.display(), error = %e, "couldn't remove work folder");
        }
    });
}

/// Directory choices for the manual-root picker, derived from the file list.
fn dir_tree(files: &[String]) -> Vec<String> {
    let mut dirs = BTreeSet::new();
    for f in files {
        let parts: Vec<&str> = f.split('/').collect();
        for i in 1..parts.len() {
            dirs.insert(format!("{}/", parts[..i].join("/")));
        }
    }
    dirs.into_iter().collect()
}

/// How to handle a FOMOD when installing without the wizard.
pub enum Unattended {
    /// Show the wizard (normal manual install).
    No,
    /// Use the installer's defaults.
    Defaults,
    /// A collection author's choices, recorded by step/group/option name.
    Named(hearth_collections::FomodChoices),
}

/// Maps a collection's recorded FOMOD choices (names, with the author's
/// original indices as fallback) onto this installer. Groups the author
/// didn't record keep the installer's defaults.
fn selections_from_names(cfg: &ModuleConfig, choices: &hearth_collections::FomodChoices, env: &FomodEnv) -> Selections {
    let mut sel = fomod::default_selections(cfg, env);
    let eq = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    for (cs_pos, cstep) in choices.steps.iter().enumerate() {
        let Some(s) = cfg.steps.iter().position(|st| eq(&st.name, &cstep.name)).or(
            // Unnamed/renamed steps: fall back to position.
            (cs_pos < cfg.steps.len()).then_some(cs_pos),
        ) else {
            continue;
        };
        for (cg_pos, cgroup) in cstep.groups.iter().enumerate() {
            let groups = &cfg.steps[s].groups;
            let Some(g) = groups.iter().position(|gr| eq(&gr.name, &cgroup.name)).or((cg_pos < groups.len()).then_some(cg_pos)) else {
                continue;
            };
            let plugins = &groups[g].plugins;
            let picked: Vec<usize> = cgroup
                .options
                .iter()
                .zip(cgroup.indices.iter().chain(std::iter::repeat(&None)))
                .filter_map(|(name, idx)| {
                    plugins
                        .iter()
                        .position(|p| eq(&p.name, name))
                        .or_else(|| idx.map(|i| i as usize).filter(|i| *i < plugins.len()))
                })
                .collect();
            sel.set(s, g, picked);
        }
    }
    sel
}

/// Record visible choices by name, independent of the installer's ordering.
fn recorded_choices(cfg: &ModuleConfig, sel: &Selections, env: &FomodEnv) -> Option<FomodChoices> {
    let key = |s: &str| s.trim().to_ascii_lowercase();
    let mut steps = Vec::new();
    for s in fomod::visible_steps(cfg, sel, env) {
        let step = &cfg.steps[s];
        let mut groups = Vec::new();
        for (g, group) in step.groups.iter().enumerate() {
            let mut options = Vec::new();
            for &p in sel.group(s, g).into_iter().flatten() {
                let name = key(&group.plugins.get(p)?.name);
                if group.plugins.iter().filter(|p| key(&p.name) == name).count() != 1 {
                    return None;
                }
                options.push(name);
            }
            options.sort();
            groups.push(FomodGroup { name: key(&group.name), options, indices: Vec::new() });
        }
        groups.sort_by(|a, b| a.name.cmp(&b.name));
        if groups.windows(2).any(|pair| pair[0].name == pair[1].name) {
            return None;
        }
        steps.push(FomodStep { name: key(&step.name), groups });
    }
    steps.sort_by(|a, b| a.name.cmp(&b.name));
    if steps.windows(2).any(|pair| pair[0].name == pair[1].name) {
        return None;
    }
    Some(FomodChoices { steps })
}

/// Vortex installs straight away when an installer has no step to show (only
/// required files, or every step hidden by its conditions): the wizard would
/// be empty, with no way to finish.
fn shows_no_steps(cfg: &ModuleConfig, defaults: &Selections, env: &FomodEnv) -> bool {
    fomod::visible_steps(cfg, defaults, env).is_empty()
}

/// Full install pipeline used by manual installs, downloads and collections.
pub async fn install_for(ctx: Ctx, active: ActiveGame, archive: PathBuf, meta: InstallMeta, unattended: Unattended) -> CmdResult<InstallOutcome> {
    let game = active.def.clone();
    let outcome = install_for_with_cancel(ctx.clone(), active, archive, meta, unattended, None).await?;
    if matches!(outcome, InstallOutcome::Installed { .. }) {
        deploy_if_switched_away(&ctx, &game).await;
    }
    Ok(outcome)
}

/// The interface deploys the game that's active when an install ends. If the
/// player switched games while the archive extracted, deploy the install's
/// own game here, or its new mod shows as on but isn't in the game folder.
/// Collections deploy their own game, phase by phase, so they don't come here.
async fn deploy_if_switched_away(ctx: &Ctx, game: &hearth_core::GameDef) {
    if ctx.active_game_id().ok().flatten().as_ref() == Some(&game.id) {
        return;
    }
    let result = match ctx.active_for(&game.id) {
        Ok(active) => crate::deploy::run_for(ctx.clone(), active).await.map(drop),
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        ctx.toast(
            "error",
            format!("Couldn't add the new mod to {}", game.name),
            Some(format!("{error} Switch to {} and press Deploy now in Settings.", game.name)),
        );
    }
}

pub(crate) async fn install_for_with_cancel(
    ctx: Ctx,
    active: ActiveGame,
    archive: PathBuf,
    meta: InstallMeta,
    unattended: Unattended,
    session_cancel: Option<Arc<AtomicBool>>,
) -> CmdResult<InstallOutcome> {
    if meta.replacement.as_ref().is_some_and(|update| update.original.game != active.def.id) {
        return Err(CmdError::user("Switch back to this mod's game before updating it."));
    }
    std::fs::create_dir_all(&active.staging_root)?;
    let session = ctx.next_id("install");
    let work_dir = active.staging_root.join(".hearth-tmp").join(uuid::Uuid::new_v4().to_string());
    let extracted = work_dir.join("x");
    std::fs::create_dir_all(&work_dir)?;
    // FOMOD images are shown straight from the extraction folder.
    if let Err(e) = ctx.app.asset_protocol_scope().allow_directory(&work_dir, true) {
        tracing::warn!(error = %e, "couldn't allow asset access to work folder");
    }

    let sink = ctx.progress_sink();
    let def = active.def.clone();
    let (archive2, extracted2) = (archive.clone(), extracted.clone());
    let state = ctx.clone();
    let extraction_cancel = session_cancel.clone();
    let analysis = blocking(move || {
        let cancel = ExtractCancel::new(&state.extraction_cancelled, extraction_cancel.as_deref());
        let report = hearth_install::extract_for_game_with_cancel(
            &archive2, &extracted2, sink, cancel, &def,
        )?;
        if cancel.is_cancelled() {
            return Err(InstallError::Cancelled.into());
        }
        for w in &report.warnings {
            tracing::warn!(archive = %archive2.display(), "{w}");
        }
        let analysis = hearth_install::analyze(&extracted2, &def)?;
        // A folder picker where no choice installs anything can't help.
        if let Analysis::NeedsManual { tree } = &analysis
            && !hearth_install::has_installable_folder(&extracted2, tree, &def)
        {
            return Err(InstallError::NotForGame { game: def.name.clone() }.into());
        }
        Ok(analysis)
    })
    .await;
    let analysis = match analysis {
        Ok(a) => a,
        Err(e) => {
            cleanup_work(&ctx, work_dir);
            return Err(e);
        }
    };

    let cancel = ExtractCancel::new(&ctx.extraction_cancelled, session_cancel.as_deref());
    if cancel.is_cancelled() {
        cleanup_work(&ctx, work_dir);
        return Err(InstallError::Cancelled.into());
    }

    let mut meta = meta;
    // The installer's own name and version identify the mod better than a file name.
    if let Analysis::Fomod { config, .. } = &analysis {
        meta.enrich_from_fomod(config);
    }
    if meta.duplicates == Duplicates::Ask && meta.replacement.is_none() {
        let mods = match ctx.store().mods_for_game(&active.def.id) {
            Ok(mods) => mods,
            Err(error) => {
                cleanup_work(&ctx, work_dir);
                return Err(error.into());
            }
        };
        if let Some(existing) = find_duplicate(&mods, &meta) {
            let outcome = InstallOutcome::Duplicate {
                session: session.clone(),
                name: meta.name.clone(),
                version: meta.version.clone(),
                existing: DuplicateModView {
                    id: existing.id,
                    name: existing.name.clone(),
                    version: existing.version.clone(),
                },
                copy: copy_name(&meta.name, &mods),
            };
            let kind = SessionKind::Duplicate { analysis: Box::new(analysis), existing: existing.id };
            lock(&ctx.installs).insert(
                session,
                InstallSession { game: active.def.id.clone(), work_dir, extracted, meta, kind },
            );
            return Ok(outcome);
        }
    }
    continue_install(&ctx, &active, session, Work { dir: work_dir, extracted }, meta, analysis, unattended, cancel).await
}

/// An install's private working folder and the archive extracted into it.
struct Work {
    dir: PathBuf,
    extracted: PathBuf,
}

/// Installs an extracted archive, or opens the wizard or folder choice it needs.
#[allow(clippy::too_many_arguments)]
async fn continue_install(
    ctx: &Ctx,
    active: &ActiveGame,
    session: String,
    work: Work,
    mut meta: InstallMeta,
    analysis: Analysis,
    unattended: Unattended,
    cancel: ExtractCancel<'_>,
) -> CmdResult<InstallOutcome> {
    let Work { dir: work_dir, extracted } = work;
    match analysis {
        Analysis::Simple { plan } => {
            let res = finalize(ctx, active, plan, meta, cancel).await;
            cleanup_work(ctx, work_dir);
            Ok(InstallOutcome::Installed { r#mod: res? })
        }
        Analysis::Fomod { config, base } => {
            let env = fomod_env(ctx, active);
            let defaults = fomod::default_selections(&config, &env);
            let no_steps = shows_no_steps(&config, &defaults, &env);
            // The choices the installed mod was set up with, when they still fit this installer.
            let saved = match (&unattended, &meta.replacement) {
                (Unattended::No, Some(update)) => match ctx.store().fomod_choices::<FomodChoices>(update.original.id) {
                    Ok(saved) => saved,
                    Err(error) => {
                        cleanup_work(ctx, work_dir);
                        return Err(error.into());
                    }
                },
                _ => None,
            }
            .and_then(|saved| {
                let sel = selections_from_names(&config, &saved, &env);
                (recorded_choices(&config, &sel, &env).as_ref() == Some(&saved)).then_some(sel)
            });
            // A reinstall shows the wizard again, starting from the earlier choices.
            let reinstall = meta.replacement.as_ref().is_some_and(|r| r.reinstall);
            let selections = match unattended {
                Unattended::No if reinstall => no_steps.then(|| defaults.clone()),
                Unattended::No => saved.clone().or_else(|| no_steps.then(|| defaults.clone())),
                Unattended::Defaults => Some(defaults.clone()),
                Unattended::Named(c) => Some(selections_from_names(&config, &c, &env)),
            };
            if let Some(sel) = selections {
                match fomod::resolve_for_game(&config, &base, &sel, &env, &active.def) {
                    Ok(plan) => {
                        meta.fomod_choices = recorded_choices(&config, &sel, &env);
                        let res = finalize(ctx, active, plan, meta, cancel).await;
                        cleanup_work(ctx, work_dir);
                        return Ok(InstallOutcome::Installed { r#mod: res? });
                    }
                    // An installer with no steps has nothing to ask, so a wizard can't help either.
                    Err(e) if meta.replacement.is_none() || no_steps => {
                        cleanup_work(ctx, work_dir);
                        return Err(e.into());
                    }
                    Err(_) => {}
                }
            }
            let start = if reinstall { saved.unwrap_or(defaults) } else { defaults };
            let view = fomod_view(&session, &meta, &config, &base, &start, &env);
            lock(&ctx.installs).insert(
                session,
                InstallSession {
                    game: active.def.id.clone(),
                    work_dir,
                    extracted,
                    meta,
                    kind: SessionKind::Fomod { config: Box::new(config), base, env },
                },
            );
            Ok(InstallOutcome::Fomod { fomod: view })
        }
        Analysis::NeedsManual { tree } => {
            let name = meta.name.clone();
            lock(&ctx.installs).insert(
                session.clone(),
                InstallSession { game: active.def.id.clone(), work_dir, extracted, meta, kind: SessionKind::Manual },
            );
            Ok(InstallOutcome::NeedsRoot { session, name, tree: dir_tree(&tree) })
        }
    }
}

/// What the player chose for an install that duplicates an installed mod.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DuplicateChoice {
    /// Reinstall over the installed mod, keeping its place, state and category.
    Replace,
    /// Install alongside it under a "(copy N)" name.
    Copy,
}

/// Continues an install that stopped because the mod is already installed.
/// Cancelling uses `cancel_install`, like the other install dialogs.
#[tauri::command]
pub async fn install_resolve_duplicate(
    ctx: State<'_, Ctx>,
    session: String,
    choice: DuplicateChoice,
) -> CmdResult<InstallOutcome> {
    let ctx = ctx.inner().clone();
    let s = take_session(&ctx, &session)?;
    let SessionKind::Duplicate { analysis, existing } = s.kind else {
        cleanup_work(&ctx, s.work_dir);
        return Err(CmdError::user("That install is no longer waiting for a choice."));
    };
    let active = match ctx.active() {
        Ok(active) if active.def.id == s.game => active,
        Ok(_) => {
            cleanup_work(&ctx, s.work_dir);
            return Err(CmdError::user("The active game changed during the install. Install the file again."));
        }
        Err(error) => {
            cleanup_work(&ctx, s.work_dir);
            return Err(error);
        }
    };
    let mut meta = s.meta;
    meta.duplicates = Duplicates::Allow;
    let found = {
        let store = ctx.store();
        store.mods_for_game(&active.def.id).map(|mods| {
            let original = mods.iter().find(|m| m.id == existing).cloned();
            (original, copy_name(&meta.name, &mods))
        })
    };
    let (original, copy) = match found {
        Ok(found) => found,
        Err(error) => {
            cleanup_work(&ctx, s.work_dir);
            return Err(error.into());
        }
    };
    match (choice, original) {
        (DuplicateChoice::Replace, Some(original)) => {
            meta.replacement = Some(Replacement { original, finished: None, reinstall: true });
        }
        // The installed copy was removed meanwhile: this is a plain install now.
        (DuplicateChoice::Replace, None) => {}
        (DuplicateChoice::Copy, _) => {
            meta.name = copy;
            meta.name_is_guess = false;
        }
    }
    let work = Work { dir: s.work_dir, extracted: s.extracted };
    continue_install(&ctx, &active, session, work, meta, *analysis, Unattended::No, (&ctx.extraction_cancelled).into()).await
}

fn take_session(ctx: &AppCtx, session: &str) -> CmdResult<InstallSession> {
    lock(&ctx.installs)
        .remove(session)
        .ok_or_else(|| CmdError::user("That install is no longer active."))
}

#[tauri::command]
pub async fn install_archive(ctx: State<'_, Ctx>, path: String) -> CmdResult<InstallOutcome> {
    let ctx = ctx.inner().clone();
    let active = ctx.active()?;
    let archive = PathBuf::from(path);
    let mut meta = meta_from_filename(&archive, &active.def.nexus_domain);
    meta.duplicates = Duplicates::Ask;
    install_for(ctx, active, archive, meta, Unattended::No).await
}

#[tauri::command]
pub fn fomod_update(ctx: State<'_, Ctx>, session: String, selections: SelectionsView) -> CmdResult<FomodView> {
    let installs = lock(&ctx.installs);
    let s = installs.get(&session).ok_or_else(|| CmdError::user("That install is no longer active."))?;
    let SessionKind::Fomod { config, base, env } = &s.kind else {
        return Err(CmdError::user("Not a FOMOD install."));
    };
    Ok(fomod_view(&session, &s.meta, config, base, &to_selections(&selections), env))
}

#[tauri::command]
pub async fn fomod_finish(ctx: State<'_, Ctx>, session: String, selections: SelectionsView) -> CmdResult<ModView> {
    let ctx = ctx.inner().clone();
    let s = take_session(&ctx, &session)?;
    let active = ctx.active()?;
    if active.def.id != s.game {
        cleanup_work(&ctx, s.work_dir);
        return Err(CmdError::user("The active game changed during the install."));
    }
    let SessionKind::Fomod { config, base, env } = s.kind else {
        cleanup_work(&ctx, s.work_dir);
        return Err(CmdError::user("Not a FOMOD install."));
    };
    let sel = to_selections(&selections);
    let problems = fomod::validate(&config, &sel, &env);
    if let Some(first) = problems.first() {
        // Put the session back so the user can fix their choices.
        let msg = first.clone();
        lock(&ctx.installs).insert(
            session,
            InstallSession { game: s.game, work_dir: s.work_dir, extracted: s.extracted, meta: s.meta, kind: SessionKind::Fomod { config, base, env } },
        );
        return Err(CmdError::user(msg));
    }
    let res = match fomod::resolve_for_game(&config, &base, &sel, &env, &active.def) {
        Ok(plan) => {
            let mut meta = s.meta;
            meta.fomod_choices = recorded_choices(&config, &sel, &env);
            finalize(&ctx, &active, plan, meta, (&ctx.extraction_cancelled).into()).await
        }
        Err(e) => Err(e.into()),
    };
    cleanup_work(&ctx, s.work_dir);
    res
}

#[tauri::command]
pub async fn install_with_root(ctx: State<'_, Ctx>, session: String, root: String) -> CmdResult<ModView> {
    let ctx = ctx.inner().clone();
    let active = ctx.active()?;
    install_root(&ctx, &active, &session, &root, (&ctx.extraction_cancelled).into()).await
}

/// Installs a root-picker session from the chosen folder. A folder with
/// nothing to install keeps the session, so the player can pick another one.
pub(crate) async fn install_root(
    ctx: &Ctx,
    active: &ActiveGame,
    session: &str,
    root: &str,
    cancel: ExtractCancel<'_>,
) -> CmdResult<ModView> {
    let s = take_session(ctx, session)?;
    if active.def.id != s.game {
        cleanup_work(ctx, s.work_dir);
        return Err(CmdError::user("The active game changed during the install."));
    }
    if !matches!(s.kind, SessionKind::Manual) {
        lock(&ctx.installs).insert(session.to_string(), s);
        return Err(CmdError::user("This install isn't waiting for a folder choice."));
    }
    let root_path = s.extracted.join(root.trim_end_matches('/'));
    let plan = match hearth_install::try_plan_from_root(&s.extracted, &root_path, &active.def) {
        Ok(plan) if plan.files.is_empty() => {
            lock(&ctx.installs).insert(session.to_string(), s);
            return Err(CmdError::user(format!(
                "Nothing in that folder goes where {} loads mods. Pick another folder, or cancel and check the mod's installation instructions.",
                active.def.name
            )));
        }
        Ok(plan) => plan,
        Err(error) => {
            lock(&ctx.installs).insert(session.to_string(), s);
            return Err(error.into());
        }
    };
    let res = finalize(ctx, active, plan, s.meta, cancel).await;
    cleanup_work(ctx, s.work_dir);
    res
}

/// True while an install waits for the player's wizard or folder choice.
pub(crate) fn session_waiting(ctx: &AppCtx, session: &str) -> bool {
    lock(&ctx.installs).contains_key(session)
}

/// Ends a waiting install and removes its extraction folder.
pub(crate) fn discard_session(ctx: &AppCtx, session: &str) {
    let removed = lock(&ctx.installs).remove(session);
    if let Some(s) = removed {
        if let Some(finished) = s.meta.replacement.and_then(|r| r.finished) {
            let _ = finished.send(UpdateOutcome::Cancelled);
        }
        cleanup_work(ctx, s.work_dir);
    }
}

#[tauri::command]
pub fn cancel_install(ctx: State<'_, Ctx>, session: String) -> CmdResult<()> {
    discard_session(&ctx, &session);
    Ok(())
}

#[cfg(test)]
mod folder_name_tests {
    use super::*;
    use hearth_core::store::{GameInstall, Store};
    #[cfg(windows)]
    use hearth_core::DeployTarget;
    use hearth_core::GameStore;

    #[test]
    fn an_unsupported_active_game_moves_to_a_supported_one() {
        let store = Store::open_in_memory().unwrap();
        let install = |id: &str| GameInstall {
            game: hearth_core::GameId::new(id),
            path: std::path::PathBuf::from(id),
            store: GameStore::Steam,
            staging_dir: None,
            active_profile: None,
        };
        let unsupported = GameId::new(if cfg!(target_os = "linux") {
            "coralisland"
        } else {
            "unregistered-game"
        });
        let skyrim = GameId::new("skyrimse");
        store.upsert_install(&install(unsupported.as_str())).unwrap();
        store.set_setting("active_game", &unsupported).unwrap();
        repair_active_game(&store);
        assert_eq!(store.get_setting::<hearth_core::GameId>("active_game").unwrap(), None);

        store.upsert_install(&install(skyrim.as_str())).unwrap();
        store.set_setting("active_game", &unsupported).unwrap();
        repair_active_game(&store);
        assert_eq!(
            store.get_setting::<hearth_core::GameId>("active_game").unwrap(),
            Some(skyrim.clone())
        );

        // The other managed game sorts first, so a fallback would change the selection.
        store.upsert_install(&install("baldursgate3")).unwrap();
        store.set_setting("active_game", &skyrim).unwrap();
        repair_active_game(&store);
        assert_eq!(
            store.get_setting::<hearth_core::GameId>("active_game").unwrap(),
            Some(skyrim)
        );
    }

    #[test]
    fn a_cut_never_leaves_a_trailing_space_or_dot() {
        // The real name that hit this: the 80th character was a space.
        let long = "Hidden Melee Weapons Pack (Fire and Psycho axes - Broken Bottle - Screwdriver - Long Sword)";
        let name = folder_name(long);
        assert!(name.chars().count() <= 80);
        assert!(!name.ends_with(' ') && !name.ends_with('.'), "{name:?}");
        assert!(name.starts_with("Hidden Melee Weapons Pack"));
        let dotted = format!("{}.{}", "a".repeat(79), "rest");
        assert!(!folder_name(&dotted).ends_with('.'));
    }

    #[test]
    fn reserved_windows_names_get_a_prefix() {
        assert_eq!(folder_name("CON"), "_CON");
        assert_eq!(folder_name("nul.txt"), "_nul.txt");
        assert_eq!(folder_name("COM1"), "_COM1");
        assert_eq!(folder_name("Console Tweaks"), "Console Tweaks");
        assert_eq!(folder_name("COMET"), "COMET");
        assert_eq!(folder_name("  ...  "), "mod");
    }

    #[cfg(windows)]
    #[test]
    fn startup_repair_points_old_records_at_the_real_folder() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mods");
        let real = root.join("Weapons Pack -");
        std::fs::create_dir_all(&real).unwrap();
        let store = Store::open_in_memory().unwrap();
        let game = GameId::new("cyberpunk2077");
        store.upsert_install(&GameInstall {
            game: game.clone(),
            path: temp.path().join("game"),
            store: GameStore::Steam,
            staging_dir: None,
            active_profile: None,
        }).unwrap();
        let add = |dir: std::path::PathBuf| store.insert_mod(&NewMod {
            game: game.clone(),
            name: "Weapons Pack".into(),
            version: None,
            author: None,
            source: None,
            staging_dir: dir,
            target: DeployTarget::ModDir,
            installed_at: 1,
            category_id: None,
        }).unwrap().id;
        let broken = add(root.join("Weapons Pack - "));
        let fine = add(root.join("Other"));

        repair_staging_names(&store);

        assert_eq!(store.mod_by_id(broken).unwrap().unwrap().staging_dir, real);
        assert_eq!(store.mod_by_id(fine).unwrap().unwrap().staging_dir, root.join("Other"));
    }

    #[test]
    fn concurrent_reservations_of_one_name_get_distinct_folders() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mods");
        let barrier = std::sync::Barrier::new(8);
        let reserved: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        reserve_dir(&root, "Same Mod").unwrap().keep()
                    })
                })
                .collect();
            handles.into_iter().map(|handle| handle.join().unwrap()).collect()
        });
        let unique: BTreeSet<_> = reserved.iter().collect();
        assert_eq!(unique.len(), 8);
        assert!(reserved.iter().all(|dir| dir.is_dir()));
        assert!(unique.contains(&root.join("Same Mod")));
        assert!(unique.contains(&root.join("Same Mod (8)")));
    }

    #[test]
    fn a_reservation_is_published_into_and_removed_when_unused() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mods");
        let source = temp.path().join("mod.esp");
        std::fs::write(&source, b"plugin").unwrap();
        let plan = |dst: &str| InstallPlan {
            files: vec![hearth_install::PlannedFile { src: source.clone(), dst: dst.into() }],
            target: hearth_core::DeployTarget::ModDir,
        };
        let sink: hearth_core::ProgressSink = Arc::new(|_| {});

        let failed = reserve_dir(&root, "Mod").unwrap();
        let failed_path = failed.path().to_path_buf();
        assert!(hearth_install::apply_plan(&plan("../escape.esp"), failed.path(), sink.clone()).is_err());
        drop(failed);
        assert!(!failed_path.exists());

        let reserved = reserve_dir(&root, "Mod").unwrap();
        assert_eq!(reserved.path(), root.join("Mod"));
        hearth_install::apply_plan(&plan("mod.esp"), reserved.path(), sink).unwrap();
        let dir = reserved.keep();
        assert_eq!(std::fs::read(dir.join("mod.esp")).unwrap(), b"plugin");

        // Dropping never deletes a folder that already holds files.
        std::fs::write(root.join("Other"), b"").unwrap();
        let populated = reserve_dir(&root, "Other").unwrap();
        assert_eq!(populated.path(), root.join("Other (2)"));
        std::fs::write(populated.path().join("kept.txt"), b"").unwrap();
        let populated_path = populated.path().to_path_buf();
        drop(populated);
        assert!(populated_path.join("kept.txt").is_file());
    }
}

#[cfg(test)]
mod fomod_tests {
    use super::*;

    /// FOMOD images get asset access per install: allowed for its own work
    /// folder, forbidden again when it ends. A static scope in the config
    /// would leave folders readable by the window for the whole session.
    #[test]
    fn asset_access_comes_only_from_installs() {
        let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let scope = &config["app"]["security"]["assetProtocol"]["scope"];
        assert!(scope.as_array().is_some_and(Vec::is_empty), "static asset scope: {scope}");
    }

    const HIDDEN_STEP: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <moduleName>Hidden Step</moduleName>
  <requiredInstallFiles><file source="Core.esp" /></requiredInstallFiles>
  <installSteps order="Explicit">
    <installStep name="Style">
      <optionalFileGroups order="Explicit">
        <group name="Style" type="SelectExactlyOne">
          <plugins order="Explicit">
            <plugin name="Plain">
              <description />
              <typeDescriptor><type name="Recommended" /></typeDescriptor>
            </plugin>
            <plugin name="Fancy">
              <description />
              <conditionFlags><flag name="fancy">on</flag></conditionFlags>
              <typeDescriptor><type name="Optional" /></typeDescriptor>
            </plugin>
          </plugins>
        </group>
      </optionalFileGroups>
    </installStep>
    <installStep name="Fancy options">
      <visible><flagDependency flag="fancy" value="on" /></visible>
      <optionalFileGroups order="Explicit">
        <group name="Colour" type="SelectExactlyOne">
          <plugins order="Explicit">
            <plugin name="Red">
              <description />
              <files><file source="Red.esp" /></files>
              <typeDescriptor><type name="Optional" /></typeDescriptor>
            </plugin>
          </plugins>
        </group>
        <group name="Extras" type="SelectAtLeastOne">
          <plugins order="Explicit">
            <plugin name="Glow">
              <description />
              <files><file source="Glow.esp" /></files>
              <typeDescriptor><type name="Optional" /></typeDescriptor>
            </plugin>
          </plugins>
        </group>
      </optionalFileGroups>
    </installStep>
  </installSteps>
</config>"#;

    fn package(config: &str) -> (tempfile::TempDir, ModuleConfig) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("fomod")).unwrap();
        std::fs::write(temp.path().join("fomod/ModuleConfig.xml"), config).unwrap();
        for file in ["Core.esp", "Red.esp", "Glow.esp"] {
            std::fs::write(temp.path().join(file), file).unwrap();
        }
        let cfg = fomod::parse(temp.path()).unwrap();
        (temp, cfg)
    }

    fn planned(cfg: &ModuleConfig, base: &Path, sel: &Selections, env: &FomodEnv) -> Vec<String> {
        let mut files: Vec<_> =
            fomod::resolve(cfg, base, sel, env).unwrap().files.into_iter().map(|f| f.dst).collect();
        files.sort();
        files
    }

    #[test]
    fn a_hidden_step_survives_the_wizard_round_trip() {
        let (temp, cfg) = package(HIDDEN_STEP);
        let env = FomodEnv::default();
        let defaults = fomod::default_selections(&cfg, &env);
        assert_eq!(fomod::visible_steps(&cfg, &defaults, &env), [0]);

        // The wizard answers every group, including the hidden step's, with a list.
        let dense = to_dense(&cfg, &defaults);
        assert_eq!(dense[1], vec![Vec::<usize>::new(), Vec::new()]);
        let sel = to_selections(&dense);
        assert_eq!(fomod::validate(&cfg, &sel, &env), Vec::<String>::new());
        assert_eq!(planned(&cfg, temp.path(), &sel, &env), ["Core.esp"]);

        // Once the step shows, its groups need answers again.
        let mut fancy = dense.clone();
        fancy[0][0] = vec![1];
        let sel = to_selections(&fancy);
        assert_eq!(fomod::visible_steps(&cfg, &sel, &env), [0, 1]);
        assert_eq!(fomod::validate(&cfg, &sel, &env).len(), 2);
        fancy[1] = vec![vec![0], vec![0]];
        let sel = to_selections(&fancy);
        assert!(fomod::validate(&cfg, &sel, &env).is_empty());
        assert_eq!(planned(&cfg, temp.path(), &sel, &env), ["Core.esp", "Glow.esp", "Red.esp"]);
    }

    #[test]
    fn installers_with_no_visible_step_skip_the_wizard() {
        let env = FomodEnv::default();
        let (_temp, cfg) = package(HIDDEN_STEP);
        assert!(!shows_no_steps(&cfg, &fomod::default_selections(&cfg, &env), &env));

        // Only required files.
        let start = HIDDEN_STEP.find("<installSteps").unwrap();
        let end = HIDDEN_STEP.find("</installSteps>").unwrap() + "</installSteps>".len();
        let required_only = format!("{}{}", &HIDDEN_STEP[..start], &HIDDEN_STEP[end..]);
        let (temp, cfg) = package(&required_only);
        let defaults = fomod::default_selections(&cfg, &env);
        assert!(shows_no_steps(&cfg, &defaults, &env));
        assert_eq!(planned(&cfg, temp.path(), &defaults, &env), ["Core.esp"]);

        // Every step hidden by its conditions.
        let all_hidden = HIDDEN_STEP.replace(
            r#"<installStep name="Style">"#,
            r#"<installStep name="Style"><visible><flagDependency flag="never" value="set" /></visible>"#,
        );
        let (temp, cfg) = package(&all_hidden);
        let defaults = fomod::default_selections(&cfg, &env);
        assert!(shows_no_steps(&cfg, &defaults, &env));
        assert_eq!(planned(&cfg, temp.path(), &defaults, &env), ["Core.esp"]);
    }

    #[cfg(windows)]
    #[test]
    fn versions_come_from_the_game_and_extender_executables() {
        let temp = tempfile::tempdir().unwrap();
        let mut def = hearth_games::find_game(&GameId::new("skyrimse")).unwrap();
        assert_eq!(installed_versions(temp.path(), &def), (None, None));

        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let exe = windows.join("System32/notepad.exe");
        let game_exe = temp.path().join(&def.executable);
        std::fs::copy(&exe, &game_exe).unwrap();
        // Windows reports a different version for the System32 original, so read the copy.
        let expected = hearth_core::file_version::file_version(&game_exe).map(hearth_core::file_version::to_string);
        assert!(expected.is_some());
        assert_eq!(installed_versions(temp.path(), &def), (expected.clone(), None));
        let loader = def.script_extender.clone().unwrap();
        std::fs::copy(&exe, temp.path().join(&loader)).unwrap();
        assert_eq!(installed_versions(temp.path(), &def), (expected.clone(), expected));
        def.script_extender = None;
        assert_eq!(installed_versions(temp.path(), &def).1, None);
    }

    #[test]
    fn a_failed_record_removes_the_staged_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mods");
        let store = hearth_core::store::Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        store
            .upsert_install(&hearth_core::store::GameInstall {
                game: game.clone(),
                path: temp.path().join("game"),
                store: hearth_core::GameStore::Steam,
                staging_dir: None,
                active_profile: None,
            })
            .unwrap();
        let stage = |name: &str| {
            let mut reserved = reserve_dir(&root, name).unwrap();
            std::fs::write(reserved.path().join("mod.esp"), b"plugin").unwrap();
            reserved.mark_filled();
            let new = NewMod {
                game: game.clone(),
                name: name.into(),
                version: None,
                author: None,
                source: None,
                staging_dir: reserved.path().to_path_buf(),
                target: hearth_core::DeployTarget::ModDir,
                installed_at: 1,
                category_id: None,
            };
            (reserved, new)
        };

        // No such profile: the insert fails and rolls back.
        let (reserved, new) = stage("Broken");
        assert!(record_staged(&store, reserved, &new, 999_999, &InstallMeta::default()).is_err());
        assert!(store.mods_for_game(&game).unwrap().is_empty());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while new.staging_dir.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!new.staging_dir.exists(), "the staged folder was left behind");

        let profile = store.create_profile(&game, "Default").unwrap();
        let (reserved, new) = stage("Saved");
        let (record, _) = record_staged(&store, reserved, &new, profile.id, &InstallMeta::default()).unwrap();
        assert_eq!(record.staging_dir, new.staging_dir);
        assert!(new.staging_dir.join("mod.esp").is_file());
    }
}

#[cfg(test)]
mod duplicate_tests {
    use super::*;
    use hearth_core::DeployTarget;

    fn record(id: i64, name: &str, version: Option<&str>, source: Option<ModSource>) -> ModRecord {
        ModRecord {
            id,
            game: GameId::new("skyrimse"),
            name: name.into(),
            version: version.map(str::to_owned),
            author: None,
            source,
            staging_dir: PathBuf::from(format!("staging/{id}")),
            target: DeployTarget::ModDir,
            installed_at: 1,
            category_id: None,
        }
    }

    fn nexus(mod_id: u64, file_id: Option<u64>) -> Option<ModSource> {
        Some(ModSource::Nexus(NexusRef { domain: "skyrimspecialedition".into(), mod_id, file_id }))
    }

    fn archive(path: &str) -> Option<ModSource> {
        Some(ModSource::Archive { path: PathBuf::from(path) })
    }

    fn meta(name: &str, version: Option<&str>, source: Option<ModSource>) -> InstallMeta {
        InstallMeta { name: name.into(), version: version.map(str::to_owned), source, ..Default::default() }
    }

    #[test]
    fn the_same_nexus_file_is_a_duplicate_and_another_file_is_not() {
        let mods = [record(7, "Better Armor", Some("1.0"), nexus(1234, Some(11)))];
        let again = meta("Better Armor", Some("1.0"), Some(ModSource::Nexus(NexusRef {
            domain: "SkyrimSpecialEdition".into(), mod_id: 1234, file_id: Some(11),
        })));
        assert_eq!(find_duplicate(&mods, &again).map(|m| m.id), Some(7));
        // A renamed mod is still the same Nexus file.
        let renamed = [record(7, "My armor", Some("1.0"), nexus(1234, Some(11)))];
        assert_eq!(find_duplicate(&renamed, &again).map(|m| m.id), Some(7));
        // Another file of the same mod (an optional file, or a newer version) is not.
        assert!(find_duplicate(&mods, &meta("Better Armor", Some("1.0"), nexus(1234, Some(12)))).is_none());
        assert!(find_duplicate(&mods, &meta("Better Armor", Some("1.0"), nexus(999, Some(11)))).is_none());
    }

    #[test]
    fn a_nexus_archive_name_matches_by_name_and_version() {
        let path = Path::new("C:/mods/Better Armor-1234-1-0-1700000000.zip");
        let guessed = meta_from_filename(path, "skyrimspecialedition");
        let from_link = [record(3, "Better Armor", Some("1.0"), nexus(1234, Some(11)))];
        assert_eq!(find_duplicate(&from_link, &guessed).map(|m| m.id), Some(3));
        let from_file = [record(4, "Better Armor", Some("1.0"), nexus(1234, None))];
        assert_eq!(find_duplicate(&from_file, &guessed).map(|m| m.id), Some(4));
        let older = [record(5, "Better Armor", Some("0.9"), nexus(1234, None))];
        assert!(find_duplicate(&older, &guessed).is_none());
    }

    #[test]
    fn a_game_without_a_nexus_page_keeps_the_file_as_the_source() {
        let file = Path::new("C:/Downloads/Better Armor-1234-1-0-1700000000.zip");
        let meta = meta_from_filename(file, "");
        assert_eq!((meta.name.as_str(), meta.version.as_deref()), ("Better Armor", Some("1.0")));
        assert_eq!(meta.source, archive("C:/Downloads/Better Armor-1234-1-0-1700000000.zip"));
        assert_eq!(meta_from_filename(file, "skyrimspecialedition").source, nexus(1234, None));
    }

    #[test]
    fn a_local_archive_matches_by_file_name_or_installer_name_and_version() {
        let mods = [
            record(1, "Quick Toggle A", None, archive("C:/Downloads/Quick Toggle A.zip")),
            record(2, "Seasons", Some("1.0"), archive("C:/Downloads/Seasons FOMOD.zip")),
        ];
        // The same file, even from another folder.
        let again = meta("Quick Toggle A", None, archive("D:/Other/quick toggle a.ZIP"));
        assert_eq!(find_duplicate(&mods, &again).map(|m| m.id), Some(1));
        // A renamed copy of a FOMOD, named by its installer.
        let renamed = meta("Seasons", Some("1.0"), archive("D:/Seasons (1).zip"));
        assert_eq!(find_duplicate(&mods, &renamed).map(|m| m.id), Some(2));
        // Without a version, a name alone isn't enough.
        assert!(find_duplicate(&mods, &meta("Quick Toggle A", None, archive("C:/B/Toggle.zip"))).is_none());
        assert!(find_duplicate(&mods, &meta("Quick Toggle B", None, archive("C:/Quick Toggle B.zip"))).is_none());
    }

    #[test]
    fn the_oldest_copy_is_the_one_offered_for_replacing() {
        let mods = [
            record(9, "Better Armor (copy 2)", Some("1.0"), nexus(1234, Some(11))),
            record(4, "Better Armor", Some("1.0"), nexus(1234, Some(11))),
        ];
        assert_eq!(find_duplicate(&mods, &meta("Better Armor", Some("1.0"), nexus(1234, Some(11)))).map(|m| m.id), Some(4));
    }

    #[test]
    fn copies_get_the_first_free_number() {
        let mods = [
            record(1, "Better Armor", None, None),
            record(2, "Better Armor (copy 2)", None, None),
            record(3, "better armor (COPY 3)", None, None),
        ];
        assert_eq!(copy_name("Better Armor", &mods), "Better Armor (copy 4)");
        assert_eq!(copy_name(" Seasons ", &mods), "Seasons (copy 2)");
    }

    #[test]
    fn staged_files_match_a_plan_only_with_the_same_paths_and_contents() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("x");
        std::fs::create_dir_all(source.join("textures")).unwrap();
        std::fs::write(source.join("Tweaks.esp"), b"plugin").unwrap();
        std::fs::write(source.join("textures/t.dds"), b"tweak").unwrap();
        let plan = InstallPlan {
            files: vec![
                hearth_install::PlannedFile { src: source.join("Tweaks.esp"), dst: "Tweaks.esp".into() },
                hearth_install::PlannedFile { src: source.join("textures/t.dds"), dst: "Textures/T.dds".into() },
            ],
            target: DeployTarget::ModDir,
        };
        let staged = temp.path().join("staged");
        let sink: hearth_core::ProgressSink = Arc::new(|_| {});
        hearth_install::apply_plan(&plan, &staged, sink).unwrap();
        assert!(same_files(&plan, &staged).unwrap());

        // A second extraction has its own files. Break the staging hard link
        // before simulating a same-size change in the new archive.
        std::fs::remove_file(source.join("textures/t.dds")).unwrap();
        std::fs::write(source.join("textures/t.dds"), b"TWEAK").unwrap();
        assert!(!same_files(&plan, &staged).unwrap());
        std::fs::write(source.join("textures/t.dds"), b"tweak").unwrap();
        // A file the plan no longer has.
        std::fs::write(staged.join("extra.txt"), b"").unwrap();
        assert!(!same_files(&plan, &staged).unwrap());
        std::fs::remove_file(staged.join("extra.txt")).unwrap();
        // A file the plan adds.
        std::fs::write(source.join("New.esp"), b"new").unwrap();
        let mut grown = plan.clone();
        grown.files.push(hearth_install::PlannedFile { src: source.join("New.esp"), dst: "New.esp".into() });
        assert!(!same_files(&grown, &staged).unwrap());
    }
}
