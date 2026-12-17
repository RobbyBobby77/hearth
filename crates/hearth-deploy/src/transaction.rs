use crate::case_paths::CasePaths;
use crate::filesystem::{self as disk, Observed, ParentGuards, Stamp};
use crate::{
    DeployError, DeployMethod, DeployOptions, FileIdentity, Manifest, ManifestFile, PlannedFile,
    PurgeReport, Result, StateVersion, io, load_optional, save_json,
};
use hearth_core::{Progress, ProgressSink};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Slot {
    pub(crate) path: PathBuf,
    pub(crate) file: Option<ManifestFile>,
    pub(crate) protected: bool,
    backup: Option<Backup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Backup {
    /// Relative to the originals directory.
    path: PathBuf,
    stamp: Stamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OwnedDir {
    path: PathBuf,
    identity: FileIdentity,
}

#[derive(Serialize, Deserialize)]
struct Journal {
    #[serde(deserialize_with = "journal_version")]
    format_version: StateVersion<3>,
    game_root: PathBuf,
    root_identity: FileIdentity,
    game_scratch: PathBuf,
    game_scratch_id: Option<FileIdentity>,
    backup_scratch: OwnedDir,
    ready: Option<Batch>,
}

fn journal_version<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<StateVersion<3>, D::Error> {
    match u32::deserialize(deserializer)? {
        2 => Ok(StateVersion),
        version => version.try_into().map_err(serde::de::Error::custom),
    }
}

#[derive(Serialize, Deserialize)]
struct Batch {
    jobs: Vec<Job>,
    #[serde(default)]
    retained_slots: Vec<Slot>,
    existing_dirs: Vec<OwnedDir>,
    new_dirs: Vec<OwnedDir>,
}

#[derive(Serialize, Deserialize)]
struct Job {
    before: Slot,
    change: JobChange,
}

#[derive(Serialize, Deserialize)]
struct JobChange {
    index: usize,
    /// Prepared candidate named deploy-N, or the source stamp for a direct link.
    desired: Option<ManifestFile>,
    /// Staging root for a hardlink that has yet to be created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direct: Option<PathBuf>,
    /// The game's original and its prepared backup (backup-N).
    new_backup: Option<(Stamp, Stamp)>,
    /// Prepared original to restore (restore-N).
    restore: Option<Stamp>,
}

pub(crate) fn run(
    root: &Path,
    wanted: Vec<(PathBuf, &PlannedFile)>,
    previous: Option<&Manifest>,
    backup_dir: &Path,
    progress: ProgressSink,
    options: DeployOptions,
) -> Result<(Manifest, PurgeReport)> {
    let root_id = disk::directory_id(root)?;
    let backup = backup_root(backup_dir, root)?;
    let _lock = lock_deployment(&backup)?;
    let state_path = backup.join("manifest.json");
    recover(root, root_id, &backup, &progress)?;
    // A clean purge can leave an empty checkpoint. With no caller manifest
    // and no owned files, backups or directories, it is safe to use a new
    // installation. Recovery above still requires the original root.
    let mut before = load_optional::<Manifest>(&state_path)?
        .filter(|state| previous.is_some() || !state.slots.is_empty() || !state.directories.is_empty())
        .or_else(|| previous.cloned())
        .unwrap_or_else(|| Manifest {
            format_version: StateVersion,
            game_root: root.into(),
            root_identity: root_id,
            slots: Vec::new(),
            directories: Vec::new(),
        });
    check_game(root, root_id, &before.game_root, before.root_identity)?;

    // A winner can move between a leaf and an ancestor directory. Retire the
    // affected managed paths first so case resolution sees the new layout.
    let retained = retirement_keys(&before, &wanted);
    if !retained.is_empty() {
        let (retiring, retained): (Vec<_>, Vec<_>) = before
            .slots
            .into_iter()
            .partition(|slot| retained.contains(&disk::key(&slot.path)));
        before.slots = retiring;
        before = work(root, &backup, before, &[], retained, &progress, options)?.0;
    }
    work(
        root,
        &backup,
        before,
        &wanted,
        Vec::new(),
        &progress,
        options,
    )
}

/// Finishes a batch an earlier run left in `pending.json`, so `manifest.json`
/// is current before anything reads or rewrites it. The caller holds the
/// deployment lock.
fn recover(root: &Path, root_id: FileIdentity, backup: &Path, progress: &ProgressSink) -> Result<()> {
    let journal_path = backup.join("pending.json");
    let Some(mut journal) = load_optional::<Journal>(&journal_path)? else {
        return Ok(());
    };
    check_game(root, root_id, &journal.game_root, journal.root_identity)?;
    if journal.ready.is_some() {
        let (manifest, _) = execute(&mut journal, backup, progress, true)?;
        manifest.save(&backup.join("manifest.json"))?;
    }
    finish(&journal, backup, &journal_path)
}

/// Finishes an interrupted batch without planning a new deployment, so a
/// purge the player chose stays purged.
pub(crate) fn recover_only(root: &Path, backup_dir: &Path, progress: ProgressSink) -> Result<()> {
    let root_id = disk::directory_id(root)?;
    let backup = backup_root(backup_dir, root)?;
    let _lock = lock_deployment(&backup)?;
    recover(root, root_id, &backup, &progress)
}

fn lock_deployment(backup: &Path) -> Result<File> {
    let path = backup.join("deployment.lock");
    if disk::metadata(&path)?.is_some_and(|info| disk::reparse(&info) || !info.is_file()) {
        return Err(DeployError::UnsafePath(path));
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| io(&path, error))?;
    fs4::FileExt::lock(&lock).map_err(|error| io(&path, error))?;
    Ok(lock)
}

pub(crate) fn record_plugin_timestamps<T>(
    root: &Path,
    data: &Path,
    backup_dir: &Path,
    operation: impl FnOnce() -> T,
) -> Result<T> {
    let backup = backup_root(backup_dir, root)?;
    let _lock = lock_deployment(&backup)?;
    // A later replay of an unfinished batch would overwrite the dates
    // recorded here, so finish that batch first.
    recover(root, disk::directory_id(root)?, &backup, &hearth_core::noop_sink())?;
    let state_path = backup.join("manifest.json");
    let Some(mut manifest) = load_optional::<Manifest>(&state_path)? else {
        return Ok(operation());
    };
    check_game(
        root,
        disk::directory_id(root)?,
        &manifest.game_root,
        manifest.root_identity,
    )?;
    manifest.record_plugin_timestamps(&state_path, data, operation)
}

fn retirement_keys(before: &Manifest, wanted: &[(PathBuf, &PlannedFile)]) -> BTreeSet<String> {
    let leaves: BTreeSet<_> = wanted.iter().map(|(path, _)| disk::key(path)).collect();
    let parents: BTreeSet<_> = wanted
        .iter()
        .flat_map(|(path, _)| path.ancestors().skip(1))
        .map(disk::key)
        .collect();
    before
        .slots
        .iter()
        .filter_map(|slot| {
            let key = disk::key(&slot.path);
            (parents.contains(&key)
                || slot
                    .path
                    .ancestors()
                    .skip(1)
                    .any(|path| leaves.contains(&disk::key(path))))
            .then_some(key)
        })
        .collect()
}

fn work(
    root: &Path,
    backup: &Path,
    before: Manifest,
    wanted: &[(PathBuf, &PlannedFile)],
    retained_slots: Vec<Slot>,
    progress: &ProgressSink,
    options: DeployOptions,
) -> Result<(Manifest, PurgeReport)> {
    let journal_path = backup.join("pending.json");
    let state_path = backup.join("manifest.json");
    let backup_temp = tempfile::Builder::new()
        .prefix(".hearth-deploy-")
        .tempdir_in(backup)
        .map_err(|error| io(backup, error))?;
    let backup_scratch = owned_scratch(backup_temp.path())?;
    let game_work = root.join(&backup_scratch.path);
    if disk::metadata(&game_work)?.is_some() {
        return Err(DeployError::PathCollision(game_work));
    }
    let mut journal = Journal {
        format_version: StateVersion,
        game_root: root.into(),
        root_identity: before.root_identity,
        game_scratch: backup_scratch.path.clone(),
        game_scratch_id: None,
        backup_scratch,
        ready: None,
    };
    // Persist the work directory name before creating anything under the game root.
    save_json(&journal_path, &journal)?;
    let _ = backup_temp.keep();
    fs::create_dir(&game_work).map_err(|error| io(&game_work, error))?;
    journal.game_scratch_id = Some(disk::directory_id(&game_work)?);
    save_json(&journal_path, &journal)?;
    let mut batch = prepare(&journal, backup, before, wanted, options, progress)?;
    batch.retained_slots.extend(retained_slots);
    // Empty directory cleanup can run again from the previous checkpoint.
    let has_jobs = !batch.jobs.is_empty() || !batch.new_dirs.is_empty();
    flush_copies(&batch, &game_work, backup, progress)?;
    journal.ready = Some(batch);
    if has_jobs {
        save_json(&journal_path, &journal)?;
    }
    let (manifest, report) = execute(&mut journal, backup, progress, false)?;
    manifest.save(&state_path)?;
    journal.ready = None;
    if has_jobs {
        save_json(&journal_path, &journal)?;
    }
    finish(&journal, backup, &journal_path)?;
    Ok((manifest, report))
}

impl Batch {
    /// Whether preparing this batch copied files onto the game's filesystem
    /// (mod files and restored originals) and onto the backup folder's
    /// (backups of originals). A hard link keeps its source's stamp; a copy
    /// is a new file with its own.
    fn copied(&self) -> (bool, bool) {
        let mut game = false;
        let mut backups = false;
        for job in &self.jobs {
            let change = &job.change;
            game |= change
                .desired
                .as_ref()
                .is_some_and(|file| file.method == DeployMethod::Copy);
            game |= change.restore.is_some_and(|restore| {
                job.before
                    .backup
                    .as_ref()
                    .is_none_or(|backup| backup.stamp != restore)
            });
            backups |= change
                .new_backup
                .is_some_and(|(original, saved)| original != saved);
        }
        (game, backups)
    }
}

/// Linux copies skip their own flush (`disk::COPIES_FLUSH_THEMSELVES`), so
/// flush each filesystem that received one before the journal names them.
/// After a power cut, recovery must never publish a half-written copy or
/// remove an original whose backup never reached the disk.
fn flush_copies(
    batch: &Batch,
    game_work: &Path,
    backup: &Path,
    progress: &ProgressSink,
) -> Result<()> {
    if disk::COPIES_FLUSH_THEMSELVES {
        return Ok(());
    }
    let (game, backups) = batch.copied();
    let filesystems: Vec<_> = [(game, game_work), (backups, backup)]
        .into_iter()
        .filter_map(|(copied, dir)| copied.then_some(dir))
        .collect();
    if filesystems.is_empty() {
        return Ok(());
    }
    progress(Progress {
        op: "deploy".into(),
        stage: "Saving copies to disk".into(),
        done: 0,
        total: None,
        detail: None,
    });
    for dir in filesystems {
        disk::flush_filesystem(dir)?;
    }
    Ok(())
}

fn check_game(
    root: &Path,
    identity: FileIdentity,
    recorded: &Path,
    recorded_id: FileIdentity,
) -> Result<()> {
    if disk::key(root) != disk::key(recorded) || identity != recorded_id {
        return Err(DeployError::WrongGame(recorded.into()));
    }
    Ok(())
}

fn backup_root(path: &Path, game: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path).map_err(|error| io(path, error))?;
    let ancestor = absolute
        .ancestors()
        .find(|item| item.exists())
        .ok_or_else(|| DeployError::UnsafePath(absolute.clone()))?;
    let base = fs::canonicalize(ancestor).map_err(|error| io(ancestor, error))?;
    let suffix = absolute
        .strip_prefix(ancestor)
        .map_err(|_| DeployError::UnsafePath(absolute.clone()))?;
    disk::validate_relative(suffix)?;
    let intended = base.join(suffix);
    let game_key = disk::key(game);
    let backup_key = disk::key(&intended);
    if game_key == backup_key
        || backup_key.starts_with(&format!("{game_key}/"))
        || game_key.starts_with(&format!("{backup_key}/"))
    {
        return Err(DeployError::UnsafePath(intended));
    }
    fs::create_dir_all(&intended).map_err(|error| io(&intended, error))?;
    Ok(intended)
}

fn owned_scratch(path: &Path) -> Result<OwnedDir> {
    let name = path
        .file_name()
        .ok_or_else(|| DeployError::UnsafePath(path.into()))?;
    Ok(OwnedDir {
        path: name.into(),
        identity: disk::directory_id(path)?,
    })
}

fn scratch(root: &Path, dir: &OwnedDir) -> Result<PathBuf> {
    let path = scratch_path(root, &dir.path)?;
    if disk::metadata(&path)?.is_some() && disk::directory_id(&path)? != dir.identity {
        return Err(DeployError::RecoveryFileChanged(path));
    }
    Ok(path)
}

fn scratch_path(root: &Path, relative: &Path) -> Result<PathBuf> {
    disk::validate_relative(relative)?;
    if relative.components().count() != 1
        || !relative.to_string_lossy().starts_with(".hearth-deploy-")
    {
        return Err(DeployError::UnsafePath(relative.into()));
    }
    Ok(root.join(relative))
}

fn game_scratch(journal: &Journal) -> Result<PathBuf> {
    let path = scratch_path(&journal.game_root, &journal.game_scratch)?;
    if disk::metadata(&path)?.is_some()
        && Some(disk::directory_id(&path)?) != journal.game_scratch_id
    {
        return Err(DeployError::RecoveryFileChanged(path));
    }
    Ok(path)
}

fn finish(journal: &Journal, backup: &Path, journal_path: &Path) -> Result<()> {
    let mut owned = vec![scratch(backup, &journal.backup_scratch)?];
    if journal.game_scratch_id.is_some() {
        owned.push(game_scratch(journal)?);
    } else {
        // Preparation records the directory identity before it can put files here.
        let path = scratch_path(&journal.game_root, &journal.game_scratch)?;
        if disk::metadata(&path)?.is_some_and(|info| info.is_dir() && !disk::reparse(&info)) {
            let identity = disk::directory_id(&path)?;
            disk::remove_dir(&path, identity)?;
        }
    }
    for path in owned {
        // This randomly named, identity-checked directory is reserved for scratch artifacts.
        match remove_scratch(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(io(&path, error)),
        }
    }
    fs::remove_file(journal_path).map_err(|error| io(journal_path, error))
}

/// Removes a scratch directory this engine created. On FAT32 and exFAT,
/// Windows cannot delete a read-only file, and a read-only `restore-N` copy
/// would leave `pending.json` behind so every later run fails in recovery.
/// Only files inside `path` lose the attribute, and only after a refusal.
fn remove_scratch(path: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(path) {
        #[cfg(windows)]
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            clear_readonly(path)?;
            fs::remove_dir_all(path)
        }
        other => other,
    }
}

/// Clears the read-only attribute below `dir` without following links or
/// junctions out of it.
#[cfg(windows)]
fn clear_readonly(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let info = fs::symlink_metadata(&path)?;
        if disk::reparse(&info) {
            continue;
        }
        if info.is_dir() {
            clear_readonly(&path)?;
        }
        let mut permissions = info.permissions();
        if permissions.readonly() {
            // On Windows this clears FILE_ATTRIBUTE_READONLY only.
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            fs::set_permissions(&path, permissions)?;
        }
    }
    Ok(())
}

fn prepare(
    journal: &Journal,
    backup: &Path,
    before: Manifest,
    wanted: &[(PathBuf, &PlannedFile)],
    options: DeployOptions,
    progress: &ProgressSink,
) -> Result<Batch> {
    let root = &journal.game_root;
    let game_work = game_scratch(journal)?;
    let backup_work = scratch(backup, &journal.backup_scratch)?;
    let guards = JobGuards::default();
    let mut paths = CasePaths::default();
    let mut all = BTreeMap::new();
    for slot in before.slots {
        validate_entry(&slot.path)?;
        if all.insert(disk::key(&slot.path), (slot, None)).is_some() {
            return Err(DeployError::UnsafePath(root.into()));
        }
    }
    for (path, file) in wanted {
        let wanted = &mut all
            .entry(disk::key(path))
            .or_insert_with(|| {
                (
                    Slot {
                        path: path.clone(),
                        file: None,
                        protected: false,
                        backup: None,
                    },
                    None,
                )
            })
            .1;
        // A plan has one winner per path. A second one would silently replace it.
        if wanted.replace(*file).is_some() {
            return Err(DeployError::PathCollision(path.clone()));
        }
    }
    let mut entries = Vec::with_capacity(all.len());
    for (_, (mut slot, wanted)) in all {
        // A restore needs its folder as much as a new file does: a game
        // repair or update can delete a folder that held a replaced original.
        let need_parents = wanted.is_some() || slot.backup.is_some();
        let resolved = paths.resolve(root, &slot.path, need_parents, &guards.game);
        match resolved {
            Ok(path) => {
                slot.path = path;
                let parent_missing = cfg!(windows)
                    && paths
                        .missing
                        .contains_key(&disk::key(slot.path.parent().unwrap_or(Path::new(""))));
                entries.push((slot, wanted, parent_missing));
            }
            Err(DeployError::UnsafePath(_)) => {
                slot.protected = true;
                entries.push((slot, None, false));
            }
            Err(error) => return Err(error),
        }
    }

    let mut new_dirs = Vec::new();
    for (_, path) in paths.missing {
        let prepared = game_work.join(format!("dir-{}", new_dirs.len()));
        fs::create_dir(&prepared).map_err(|error| io(&prepared, error))?;
        new_dirs.push(OwnedDir {
            path,
            identity: disk::directory_id(&prepared)?,
        });
    }
    let tracker = Reporter::new(progress, "Preparing deployment", entries.len());
    let jobs: Vec<_> = entries
        .into_par_iter()
        .enumerate()
        .map(|(index, (mut slot, wanted, parent_missing))| {
            let paths = JobPaths {
                root,
                backup,
                game_work: &game_work,
                backup_work: &backup_work,
                guards: &guards,
                index,
            };
            let result = prep_job(
                paths,
                &mut slot,
                wanted,
                options,
                parent_missing,
                journal.root_identity.volume,
            );
            tracker.advance();
            (slot, result)
        })
        .collect();
    tracker.finish();
    let mut batch = Batch {
        jobs: Vec::new(),
        retained_slots: Vec::new(),
        existing_dirs: before.directories,
        new_dirs,
    };
    for (slot, result) in jobs {
        match result? {
            None => batch.retained_slots.push(slot),
            Some(change) => batch.jobs.push(Job {
                before: slot,
                change,
            }),
        }
    }
    Ok(batch)
}

#[derive(Default)]
struct JobGuards {
    game: ParentGuards,
    backup: ParentGuards,
    staging: ParentGuards,
}

#[derive(Clone, Copy)]
struct JobPaths<'a> {
    root: &'a Path,
    backup: &'a Path,
    game_work: &'a Path,
    backup_work: &'a Path,
    guards: &'a JobGuards,
    index: usize,
}

impl JobPaths<'_> {
    fn game_artifact(&self, label: &str) -> PathBuf {
        self.game_work.join(format!("{label}-{}", self.index))
    }

    fn backup_artifact(&self) -> PathBuf {
        self.backup_work.join(format!("backup-{}", self.index))
    }
}

fn prep_job(
    paths: JobPaths<'_>,
    slot: &mut Slot,
    wanted: Option<&PlannedFile>,
    options: DeployOptions,
    parent_missing: bool,
    game_volume: u64,
) -> Result<Option<JobChange>> {
    let destination = paths.root.join(&slot.path);
    let mut change = JobChange {
        index: paths.index,
        desired: None,
        direct: None,
        new_backup: None,
        restore: None,
    };
    let _guards;
    let current = if cfg!(windows) && parent_missing && slot.file.is_none() && slot.backup.is_none()
    {
        Observed::Missing
    } else {
        _guards = match paths.guards.game.guard(paths.root, &slot.path) {
            Ok(guards) => guards,
            Err(DeployError::UnsafePath(_)) if slot.protected => {
                return Ok(Some(change));
            }
            Err(error) => return Err(error),
        };
        disk::observe(&destination)?
    };
    if !matches!(current, Observed::Missing)
        && (slot.protected
            || slot
                .file
                .as_ref()
                .is_some_and(|file| !current.matches(file.stamp()))
            || matches!(current, Observed::Other))
    {
        slot.protected = true;
        return Ok(Some(change));
    }
    if let Some(wanted) = wanted {
        let relative = wanted
            .source
            .strip_prefix(&wanted.staging_root)
            .map_err(|_| DeployError::UnsafePath(wanted.source.clone()))?;
        let _source_guards = paths.guards.staging.guard(&wanted.staging_root, relative)?;
        let source = require_file(&wanted.source)?;
        if let Some(file) = slot.file.as_ref().filter(|file| {
            current.matches(file.stamp())
                && file.mod_id == wanted.mod_id
                && file.source == wanted.source
                && (!options.force_copy || file.method == DeployMethod::Copy)
        }) {
            let unchanged = match file.method {
                DeployMethod::Hardlink => source == file.stamp(),
                DeployMethod::Copy => {
                    source.size == file.size && Some(source.modified) == file.source_modified
                }
            };
            if unchanged {
                return Ok(None);
            }
        }
        let (stamp, linked) = if cfg!(windows)
            && !options.force_copy
            && source.identity.volume == game_volume
            && matches!(current, Observed::Missing)
            && slot.file.is_none()
            && slot.backup.is_none()
            && !slot.protected
        {
            change.direct = Some(wanted.staging_root.clone());
            (source, true)
        } else {
            let _source_guards = paths
                .guards
                .staging
                .guard_for_write(&wanted.staging_root, relative)?;
            disk::prepare_file(
                &wanted.source,
                &paths.game_artifact("deploy"),
                source,
                !options.force_copy,
            )?
        };
        change.desired = Some(ManifestFile {
            rel_path: wanted.rel_path.clone(),
            target: wanted.target,
            mod_id: wanted.mod_id,
            source: wanted.source.clone(),
            method: if linked {
                DeployMethod::Hardlink
            } else {
                DeployMethod::Copy
            },
            size: stamp.size,
            identity: stamp.identity,
            modified: stamp.modified,
            source_modified: (!linked).then_some(source.modified),
        });
        if let Observed::File(original) = current
            && slot.file.is_none()
            && slot.backup.is_none()
        {
            let _guards = paths.guards.game.guard_for_write(paths.root, &slot.path)?;
            let (backup, _) =
                disk::prepare_file(&destination, &paths.backup_artifact(), original, true)?;
            change.new_backup = Some((original, backup));
        }
    } else if let Some(backup) = &slot.backup {
        validate_entry(&backup.path)?;
        let relative = PathBuf::from("originals").join(&backup.path);
        let source = paths.backup.join(&relative);
        let _backup_guards = paths
            .guards
            .backup
            .guard_for_write(paths.backup, &relative)?;
        let (restore, _) =
            disk::prepare_file(&source, &paths.game_artifact("restore"), backup.stamp, true)?;
        change.restore = Some(restore);
    }
    Ok(Some(change))
}

fn require_file(path: &Path) -> Result<Stamp> {
    if let Observed::File(file) = disk::observe(path)? {
        Ok(file)
    } else {
        Err(DeployError::UnsafePath(path.into()))
    }
}

fn validate_entry(path: &Path) -> Result<()> {
    disk::validate_relative(path)?;
    if path.as_os_str().is_empty() {
        return Err(DeployError::UnsafePath(path.into()));
    }
    Ok(())
}

fn execute(
    journal: &mut Journal,
    backup: &Path,
    progress: &ProgressSink,
    _replaying: bool,
) -> Result<(Manifest, PurgeReport)> {
    let batch = journal.ready.as_ref().expect("prepared batch");
    let root = &journal.game_root;
    let game_work = game_scratch(journal)?;
    let backup_work = scratch(backup, &journal.backup_scratch)?;
    let guards = JobGuards::default();
    let mut directories = batch.existing_dirs.clone();
    for (index, dir) in batch.new_dirs.iter().enumerate() {
        validate_entry(&dir.path)?;
        let _guards = guards.game.guard_for_write(root, &dir.path)?;
        let destination = root.join(&dir.path);
        let candidate = game_work.join(format!("dir-{index}"));
        if disk::metadata(&destination)?.is_none() && disk::metadata(&candidate)?.is_some() {
            if disk::directory_id(&candidate)? != dir.identity {
                return Err(DeployError::RecoveryFileChanged(candidate));
            }
            disk::publish(&candidate, &destination)?;
        }
        if disk::metadata(&destination)?.is_some_and(|info| info.is_dir() && !disk::reparse(&info))
            && disk::directory_id(&destination)? == dir.identity
        {
            directories.retain(|existing| disk::key(&existing.path) != disk::key(&dir.path));
            directories.push(dir.clone());
        }
    }
    let tracker = Reporter::new(progress, "Updating game files", batch.jobs.len());
    let results: Vec<_> = batch
        .jobs
        .par_iter()
        .map(|job| {
            let paths = JobPaths {
                root,
                backup,
                game_work: &game_work,
                backup_work: &backup_work,
                guards: &guards,
                index: job.change.index,
            };
            let result = apply_job(paths, job, _replaying);
            tracker.advance();
            result
        })
        .collect();
    let results = results.into_iter().collect::<Result<Vec<_>>>()?;
    #[cfg(windows)]
    let results =
        publish_fallback_copies(journal, backup, &game_work, &backup_work, &guards, results)?;
    #[cfg(unix)]
    let results = results.into_iter().map(|JobOutcome::Applied(job)| job);
    tracker.finish();
    #[cfg(windows)]
    drop(guards);
    let root = &journal.game_root;
    let mut report = PurgeReport {
        removed: Vec::new(),
        restored: Vec::new(),
        preserved: Vec::new(),
    };
    let mut slots = journal
        .ready
        .as_ref()
        .expect("prepared batch")
        .retained_slots
        .clone();
    for AppliedJob(slot, removed, restored) in results {
        if removed {
            report.removed.push(slot.path.clone());
        }
        if restored {
            report.restored.push(slot.path.clone());
        }
        if slot.protected {
            report.preserved.push(slot.path.clone());
        }
        if slot.file.is_some() || slot.backup.is_some() || slot.protected {
            slots.push(slot);
        }
    }
    slots.sort_by_cached_key(|slot| disk::key(&slot.path));

    let mut occupied = HashSet::new();
    for slot in slots
        .iter()
        .filter(|slot| !slot.protected && slot.file.is_some())
    {
        for parent in slot.path.ancestors().skip(1) {
            if !occupied.insert(parent) {
                break;
            }
        }
    }
    let occupied: HashSet<_> = occupied.into_iter().map(disk::key).collect();
    directories.sort_by_key(|dir| std::cmp::Reverse(dir.path.components().count()));
    let mut retained = Vec::new();
    for dir in directories {
        validate_entry(&dir.path)?;
        if occupied.contains(&disk::key(&dir.path)) {
            retained.push(dir);
            continue;
        }
        match disk::guard_parents(root, &dir.path) {
            Ok(_guards) if disk::remove_dir(&root.join(&dir.path), dir.identity)? => {}
            Ok(_) | Err(DeployError::UnsafePath(_)) => retained.push(dir),
            Err(error) => return Err(error),
        }
    }
    Ok((
        Manifest {
            format_version: StateVersion,
            game_root: root.clone(),
            root_identity: journal.root_identity,
            slots,
            directories: retained,
        },
        report,
    ))
}

enum JobOutcome {
    Applied(AppliedJob),
    #[cfg(windows)]
    NeedsCopy(ManifestFile),
}

struct AppliedJob(Slot, bool, bool);

fn apply_job(paths: JobPaths<'_>, job: &Job, _replaying: bool) -> Result<JobOutcome> {
    #[cfg(windows)]
    if let Some(staging_root) = &job.change.direct {
        return execute_direct_link(paths, job, staging_root, _replaying);
    }
    let (slot, removed, restored) = execute_job(paths, job)?;
    Ok(JobOutcome::Applied(AppliedJob(slot, removed, restored)))
}

#[cfg(windows)]
fn execute_direct_link(
    paths: JobPaths<'_>,
    job: &Job,
    staging_root: &Path,
    replaying: bool,
) -> Result<JobOutcome> {
    let mut slot = job.before.clone();
    let destination = paths.root.join(&slot.path);
    let desired = job
        .change
        .desired
        .as_ref()
        .filter(|file| file.method == DeployMethod::Hardlink)
        .ok_or_else(|| DeployError::RecoveryFileChanged(destination.clone()))?;
    validate_entry(&slot.path)?;
    let parent = match paths.guards.game.link_parent(paths.root, &slot.path) {
        Ok(Some(parent)) => parent,
        Ok(None) if replaying => return Ok(JobOutcome::Applied(AppliedJob(slot, false, false))),
        Ok(None) => return Err(DeployError::RecoveryFileChanged(destination)),
        Err(DeployError::UnsafePath(_)) => {
            slot.protected = true;
            return Ok(JobOutcome::Applied(AppliedJob(slot, false, false)));
        }
        Err(error) => return Err(error),
    };
    if replaying {
        match disk::observe(&destination)? {
            Observed::File(stamp) if stamp == desired.stamp() => {
                slot.file = Some(desired.clone());
                return Ok(JobOutcome::Applied(AppliedJob(slot, false, false)));
            }
            Observed::Missing => {}
            _ => {
                slot.protected = true;
                return Ok(JobOutcome::Applied(AppliedJob(slot, false, false)));
            }
        }
    }
    let relative = desired
        .source
        .strip_prefix(staging_root)
        .map_err(|_| DeployError::UnsafePath(desired.source.clone()))?;
    let _source_guards = match paths.guards.staging.guard_for_write(staging_root, relative) {
        Ok(guards) => guards,
        Err(DeployError::UnsafePath(_)) if replaying => {
            return Ok(JobOutcome::Applied(AppliedJob(slot, false, false)));
        }
        Err(error) => return Err(error),
    };
    let Some(source) = disk::open_link_source(&desired.source, desired.stamp())? else {
        if replaying {
            // A subsequent planning pass can use the current staging file.
            return Ok(JobOutcome::Applied(AppliedJob(slot, false, false)));
        }
        return Err(DeployError::RecoveryFileChanged(desired.source.clone()));
    };
    let name = slot.path.file_name().expect("validated destination");
    match disk::link_file(&source, &parent, name) {
        Ok(()) => slot.file = Some(desired.clone()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => slot.protected = true,
        Err(_) if !matches!(disk::observe(&destination)?, Observed::Missing) => {
            slot.protected = true;
        }
        Err(_) => {
            // A filesystem can reject a same-volume link. Prepare the copy
            // privately and record its identity before publishing it.
            let artifact = paths.game_artifact("deploy");
            match disk::observe(&artifact)? {
                Observed::Missing => {}
                Observed::File(stamp) if disk::remove_file(&artifact, stamp)? => {}
                _ => return Err(DeployError::RecoveryFileChanged(artifact)),
            }
            let (stamp, _) =
                disk::prepare_file(&desired.source, &artifact, desired.stamp(), false)?;
            let mut copy = desired.clone();
            copy.method = DeployMethod::Copy;
            copy.source_modified = Some(desired.modified);
            copy.identity = stamp.identity;
            copy.size = stamp.size;
            copy.modified = stamp.modified;
            return Ok(JobOutcome::NeedsCopy(copy));
        }
    }
    Ok(JobOutcome::Applied(AppliedJob(slot, false, false)))
}

#[cfg(windows)]
fn publish_fallback_copies(
    journal: &mut Journal,
    backup: &Path,
    game_work: &Path,
    backup_work: &Path,
    guards: &JobGuards,
    results: Vec<JobOutcome>,
) -> Result<Vec<AppliedJob>> {
    let batch = journal.ready.as_mut().expect("prepared batch");
    let mut has_copies = false;
    for (job, result) in batch.jobs.iter_mut().zip(&results) {
        if let JobOutcome::NeedsCopy(copy) = result {
            job.change.direct = None;
            job.change.desired = Some(copy.clone());
            has_copies = true;
        }
    }
    if has_copies {
        save_json(&backup.join("pending.json"), &*journal)?;
    }
    let batch = journal.ready.as_ref().expect("prepared batch");
    let root = &journal.game_root;
    results
        .into_par_iter()
        .zip(&batch.jobs)
        .map(|(result, job)| match result {
            JobOutcome::Applied(job) => Ok(job),
            JobOutcome::NeedsCopy(_) => {
                let paths = JobPaths {
                    root,
                    backup,
                    game_work,
                    backup_work,
                    guards,
                    index: job.change.index,
                };
                let (slot, removed, restored) = execute_job(paths, job)?;
                Ok(AppliedJob(slot, removed, restored))
            }
        })
        .collect()
}

fn execute_job(paths: JobPaths<'_>, job: &Job) -> Result<(Slot, bool, bool)> {
    let mut slot = job.before.clone();
    let change = &job.change;
    validate_entry(&slot.path)?;
    let _guards = match paths.guards.game.guard_for_write(paths.root, &slot.path) {
        Ok(guards) => guards,
        Err(DeployError::UnsafePath(_)) => {
            slot.protected = true;
            return Ok((slot, false, false));
        }
        Err(error) => return Err(error),
    };
    let path = paths.root.join(&slot.path);
    let mut current = disk::observe(&path)?;
    let backup_path = slot
        .backup
        .as_ref()
        .map_or(&slot.path, |backup| &backup.path);
    validate_entry(backup_path)?;
    let backup_relative = PathBuf::from("originals").join(backup_path);
    let backup = paths.backup.join(&backup_relative);

    if let Some((original, saved)) = change.new_backup {
        if current.matches(original) || matches!(current, Observed::Missing) {
            create_backup_parents(paths.backup, &backup_relative)?;
            let _backup_guards = paths
                .guards
                .backup
                .guard_for_write(paths.backup, &backup_relative)?;
            if !publish_file(&paths.backup_artifact(), &backup, saved)? {
                return Err(DeployError::RecoveryFileChanged(backup));
            }
            slot.backup = Some(Backup {
                path: slot.path.clone(),
                stamp: saved,
            });
        } else {
            let _backup_guards = paths.guards.backup.guard(paths.backup, &backup_relative)?;
            if disk::observe(&backup)?.matches(saved) {
                slot.backup = Some(Backup {
                    path: slot.path.clone(),
                    stamp: saved,
                });
            }
        }
    }
    if let Some(desired) = &change.desired
        && current.matches(desired.stamp())
    {
        slot.file = Some(desired.clone());
        slot.protected = false;
        return Ok((slot, false, false));
    }
    if let Some(restore) = change.restore {
        if current.matches(restore) {
            return finish_restore(paths, slot, &backup_relative, false);
        }
        // A completed restore can move its artifact and consume the backup before a retry.
        let _backup_guards = paths.guards.backup.guard(paths.backup, &backup_relative)?;
        if matches!(disk::observe(&backup)?, Observed::Missing)
            && disk::metadata(&paths.game_artifact("restore"))?.is_none()
        {
            slot.backup = None;
        }
    }

    let mut removed = false;
    if !matches!(current, Observed::Missing) && !slot.protected {
        let prior = slot.file.as_ref().map(ManifestFile::stamp).or_else(|| {
            change
                .new_backup
                .filter(|_| slot.backup.is_some())
                .map(|(original, _)| original)
        });
        if let Some(prior) = prior
            && current.matches(prior)
            && disk::remove_file(&path, prior)?
        {
            current = Observed::Missing;
            removed = slot.file.is_some();
        }
    }
    if !matches!(current, Observed::Missing) {
        slot.protected = true;
        return Ok((slot, removed, false));
    }
    slot.file = None;
    slot.protected = false;
    if let Some(desired) = &change.desired {
        if publish_file(&paths.game_artifact("deploy"), &path, desired.stamp())? {
            slot.file = Some(desired.clone());
        } else {
            slot.protected = !matches!(disk::observe(&path)?, Observed::Missing);
        }
    } else if let Some(restore) = change.restore {
        // Journals written before restores planned their folders can name a
        // folder that is gone. Keep the backup: the next plan recreates the
        // folder through `new_dirs` and restores the original then.
        if slot.backup.is_some() && parent_missing(&path)? {
            return Ok((slot, removed, false));
        }
        if publish_file(&paths.game_artifact("restore"), &path, restore)? {
            return finish_restore(paths, slot, &backup_relative, removed);
        }
        slot.protected = !matches!(disk::observe(&path)?, Observed::Missing);
        // Recovery can see a restore whose destination was removed after its backup was consumed.
        let _backup_guards = paths.guards.backup.guard(paths.backup, &backup_relative)?;
        if matches!(disk::observe(&backup)?, Observed::Missing) {
            slot.backup = None;
        }
    }
    Ok((slot, removed, false))
}

fn finish_restore(
    paths: JobPaths<'_>,
    mut slot: Slot,
    backup: &Path,
    removed: bool,
) -> Result<(Slot, bool, bool)> {
    let _backup_guards = paths.guards.backup.guard_for_write(paths.backup, backup)?;
    if let Some(recorded) = &slot.backup {
        let absolute = paths.backup.join(backup);
        if !disk::remove_file(&absolute, recorded.stamp)? {
            return Err(DeployError::RecoveryFileChanged(absolute));
        }
    }
    slot.file = None;
    slot.backup = None;
    slot.protected = false;
    Ok((slot, removed, true))
}

fn parent_missing(path: &Path) -> Result<bool> {
    Ok(match path.parent() {
        Some(parent) => disk::metadata(parent)?.is_none(),
        None => false,
    })
}

fn publish_file(from: &Path, to: &Path, expected: Stamp) -> Result<bool> {
    match disk::observe(to)? {
        Observed::File(actual) if actual == expected => return Ok(true),
        Observed::Missing => {}
        _ => return Ok(false),
    }
    match disk::observe(from)? {
        Observed::File(actual) if actual == expected => disk::publish(from, to),
        Observed::Missing => Ok(false),
        _ => Err(DeployError::RecoveryFileChanged(from.into())),
    }
}

fn create_backup_parents(root: &Path, relative: &Path) -> Result<()> {
    let parent = relative.parent().unwrap_or(Path::new(""));
    let mut guards = Vec::<File>::new();
    let mut partial = PathBuf::new();
    for component in parent {
        partial.push(component);
        let path = root.join(&partial);
        guards = disk::guard_parents(root, &partial)?;
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io(&path, error)),
        }
        disk::directory_id(&path)?;
    }
    drop(guards);
    Ok(())
}

struct Reporter<'a> {
    sink: &'a ProgressSink,
    stage: &'static str,
    total: usize,
    latest: Mutex<(usize, Instant)>,
}

impl<'a> Reporter<'a> {
    fn new(sink: &'a ProgressSink, stage: &'static str, total: usize) -> Self {
        let reporter = Self {
            sink,
            stage,
            total,
            latest: Mutex::new((0, Instant::now())),
        };
        reporter.emit(0);
        reporter
    }

    fn advance(&self) {
        if let Ok(mut latest) = self.latest.lock() {
            latest.0 += 1;
            if latest.0 < self.total && latest.1.elapsed() >= Duration::from_millis(200) {
                latest.1 = Instant::now();
                self.emit(latest.0);
            }
        }
    }

    fn finish(&self) {
        if self.total != 0 {
            self.emit(self.total);
        }
    }

    fn emit(&self, done: usize) {
        (self.sink)(Progress {
            op: "deploy".into(),
            stage: self.stage.into(),
            done: done as u64,
            total: Some(self.total as u64),
            detail: None,
        });
    }
}

#[cfg(test)]
mod flush_tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn stamp(index: u64) -> Stamp {
        Stamp {
            identity: FileIdentity { volume: 1, index },
            size: 4,
            modified: UNIX_EPOCH.into(),
        }
    }

    fn slot(backup: Option<Stamp>) -> Slot {
        Slot {
            path: "Data/file".into(),
            file: None,
            protected: false,
            backup: backup.map(|stamp| Backup {
                path: "Data/file".into(),
                stamp,
            }),
        }
    }

    fn mod_file(method: DeployMethod) -> ManifestFile {
        let source = stamp(1);
        ManifestFile {
            rel_path: "file".into(),
            target: hearth_core::DeployTarget::ModDir,
            mod_id: 1,
            source: "staging/file".into(),
            method,
            size: source.size,
            identity: source.identity,
            modified: source.modified,
            source_modified: None,
        }
    }

    fn change() -> JobChange {
        JobChange {
            index: 0,
            desired: None,
            direct: None,
            new_backup: None,
            restore: None,
        }
    }

    fn batch(jobs: Vec<(Slot, JobChange)>) -> Batch {
        Batch {
            jobs: jobs
                .into_iter()
                .map(|(before, change)| Job { before, change })
                .collect(),
            retained_slots: Vec::new(),
            existing_dirs: Vec::new(),
            new_dirs: Vec::new(),
        }
    }

    #[test]
    fn only_filesystems_that_received_copies_need_a_flush() {
        let linked = batch(vec![
            (
                slot(None),
                JobChange {
                    desired: Some(mod_file(DeployMethod::Hardlink)),
                    new_backup: Some((stamp(2), stamp(2))),
                    ..change()
                },
            ),
            (
                slot(Some(stamp(3))),
                JobChange {
                    restore: Some(stamp(3)),
                    ..change()
                },
            ),
        ]);
        assert_eq!(linked.copied(), (false, false));
        assert_eq!(batch(Vec::new()).copied(), (false, false));

        let mod_copy = batch(vec![(
            slot(None),
            JobChange {
                desired: Some(mod_file(DeployMethod::Copy)),
                ..change()
            },
        )]);
        assert_eq!(mod_copy.copied(), (true, false));

        let restored_copy = batch(vec![(
            slot(Some(stamp(3))),
            JobChange {
                restore: Some(stamp(4)),
                ..change()
            },
        )]);
        assert_eq!(restored_copy.copied(), (true, false));

        let backup_copy = batch(vec![(
            slot(None),
            JobChange {
                desired: Some(mod_file(DeployMethod::Hardlink)),
                new_backup: Some((stamp(2), stamp(5))),
                ..change()
            },
        )]);
        assert_eq!(backup_copy.copied(), (false, true));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn set_readonly(path: &Path) {
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions).unwrap();
    }

    #[test]
    fn read_only_scratch_files_are_cleared_before_removal() {
        let temp = tempfile::tempdir().unwrap();
        let scratch = temp.path().join(".hearth-deploy-test");
        let restore = scratch.join("restore-0");
        fs::create_dir_all(&restore).unwrap();
        let copy = restore.join("Skyrim.ini");
        fs::write(&copy, "original").unwrap();
        set_readonly(&copy);
        let outside = temp.path().join("Outside.ini");
        fs::write(&outside, "player").unwrap();
        set_readonly(&outside);

        clear_readonly(&scratch).unwrap();
        assert!(!fs::metadata(&copy).unwrap().permissions().readonly());
        assert!(fs::metadata(&outside).unwrap().permissions().readonly());

        set_readonly(&copy);
        remove_scratch(&scratch).unwrap();
        assert!(!scratch.exists());
        assert!(fs::metadata(&outside).unwrap().permissions().readonly());
        let mut permissions = fs::metadata(&outside).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&outside, permissions).unwrap();
    }
}
