//! Incremental filesystem deployment with verified ownership and crash recovery.

mod case_paths;
mod filesystem;
mod transaction;

pub use filesystem::{FileIdentity, Stamp as FileStamp, file_stamp};
use filesystem::{key, validate_relative};
use hearth_core::{ConflictWinner, DeployTarget, ModId, ProgressSink};
use rayon::prelude::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, DeployError>;

#[derive(Debug, thiserror::Error)]
pub enum DeployError {
    #[error("The Unreal files for {0} are incomplete or come from different mods. Disable one package or move the complete set to higher priority.")]
    UnrealSet(PathBuf),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid deployment JSON at {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("unversioned deployment state at {0}; expected format version 2")]
    UnversionedState(PathBuf),
    #[error("could not walk staging folder {path}: {source}")]
    Walk {
        path: PathBuf,
        #[source]
        source: walkdir::Error,
    },
    #[error("unsafe deployment path: {0}")]
    UnsafePath(PathBuf),
    #[error("multiple entries refer to the same game path: {0}")]
    PathCollision(PathBuf),
    #[error("deployment state belongs to a different game folder: {0}")]
    WrongGame(PathBuf),
    #[error("a deployment recovery file changed: {0}")]
    RecoveryFileChanged(PathBuf),
}

#[derive(Debug, Clone, Serialize)]
pub struct DeployMod {
    pub id: ModId,
    pub name: String,
    pub staging_dir: PathBuf,
    pub target: DeployTarget,
}

/// A file Hearth writes itself, such as Cyberpunk's `modlist.txt`.
///
/// Applied after mod files, so it wins that path. It is not a mod conflict.
/// `source` must be a file outside the game folder; its parent is the staging
/// root the deployer links from.
#[derive(Debug, Clone, Serialize)]
pub struct GeneratedFile {
    pub rel_path: PathBuf,
    pub target: DeployTarget,
    pub source: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeployInput {
    pub game_root: PathBuf,
    /// Absolute path within game_root, or a path relative to game_root.
    pub mod_dir: PathBuf,
    /// Enabled mods in order from lowest to highest priority.
    pub mods: Vec<DeployMod>,
    /// Manager-owned files. Omitted entries are removed on the next deploy
    /// when Hearth still owns them.
    pub generated: Vec<GeneratedFile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlannedFile {
    pub rel_path: PathBuf,
    pub target: DeployTarget,
    pub mod_id: ModId,
    pub source: PathBuf,
    staging_root: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeployPlan {
    game_root: PathBuf,
    mod_dir: PathBuf,
    winners: Vec<PlannedFile>,
    conflicts: Vec<ConflictWinner>,
    /// Index into `winners` of each conflict's deployed file.
    conflict_winners: Vec<usize>,
}

mod unreal;

impl DeployPlan {
    pub fn winners(&self) -> &[PlannedFile] {
        &self.winners
    }

    pub fn conflicts(&self) -> &[ConflictWinner] {
        &self.conflicts
    }

    /// Each conflict with the path its winning file lands at, relative to the
    /// game root, in the mod's own spelling. It follows the game-root
    /// redirect and any later [`DeployPlan::prefix_pak_folders`], so it is
    /// the path the player finds in the game folder.
    pub fn conflict_destinations(&self) -> impl Iterator<Item = (&ConflictWinner, PathBuf)> {
        self.conflicts
            .iter()
            .zip(&self.conflict_winners)
            .map(|(conflict, &index)| (conflict, self.destination(&self.winners[index])))
    }

    fn destination(&self, file: &PlannedFile) -> PathBuf {
        match file.target {
            DeployTarget::ModDir => self.mod_dir.join(&file.rel_path),
            DeployTarget::GameRoot => file.rel_path.clone(),
        }
    }

    /// Rewrite Hogwarts `~mods/<id>/` to `~mods/<prefix>-<id>/` after conflicts
    /// are decided. LogicMods and every other path stay put. The install plan
    /// keeps a stable folder so two mods do not collide before the prefix.
    /// A rewritten path that lands on another winner's path is a
    /// [`DeployError::PathCollision`], as it would be in [`plan`].
    pub fn prefix_pak_folders(&mut self, prefixes: &HashMap<String, String>) -> Result<()> {
        const MARKER: &str = "phoenix/content/paks/~mods/";
        for file in &mut self.winners {
            if file.target != DeployTarget::GameRoot {
                continue;
            }
            let rel = file.rel_path.to_string_lossy().replace('\\', "/");
            let lower = rel.to_ascii_lowercase();
            let Some(rest) = lower.strip_prefix(MARKER).map(|_| &rel[MARKER.len()..]) else {
                continue;
            };
            let Some((folder, inside)) = rest.split_once('/') else { continue };
            if inside.is_empty() {
                continue;
            }
            let Some(prefix) = prefixes.get(&folder.to_ascii_lowercase()) else { continue };
            file.rel_path = PathBuf::from(format!(
                "Phoenix/Content/Paks/~mods/{prefix}-{folder}/{inside}"
            ));
        }
        self.check_collisions()
    }

    /// Two winners may not share a destination, and no winner may sit below
    /// another winner's file.
    fn check_collisions(&self) -> Result<()> {
        let mut physical = BTreeSet::new();
        for file in &self.winners {
            let destination = self.destination(file);
            if !physical.insert(key(&destination)) {
                return Err(DeployError::PathCollision(destination));
            }
        }
        for file in &self.winners {
            let destination = self.destination(file);
            if destination
                .ancestors()
                .skip(1)
                .any(|parent| physical.contains(&key(parent)))
            {
                return Err(DeployError::PathCollision(destination));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DeployOptions {
    /// Force copy deployment even if the staging file is on the game's volume.
    pub force_copy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeployMethod {
    Hardlink,
    Copy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFile {
    pub rel_path: PathBuf,
    pub target: DeployTarget,
    pub mod_id: ModId,
    pub source: PathBuf,
    pub method: DeployMethod,
    pub size: u64,
    pub identity: FileIdentity,
    modified: filesystem::FileTime,
    /// The staging file's write time when a separate copy was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_modified: Option<filesystem::FileTime>,
}

impl ManifestFile {
    fn stamp(&self) -> filesystem::Stamp {
        filesystem::Stamp {
            identity: self.identity,
            size: self.size,
            modified: self.modified,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
struct StateVersion<const VERSION: u32 = 2>;

impl<const VERSION: u32> From<StateVersion<VERSION>> for u32 {
    fn from(_: StateVersion<VERSION>) -> Self {
        VERSION
    }
}

impl<const VERSION: u32> TryFrom<u32> for StateVersion<VERSION> {
    type Error = String;

    fn try_from(version: u32) -> std::result::Result<Self, Self::Error> {
        if version == u32::from(Self) {
            Ok(Self)
        } else {
            Err(format!(
                "unsupported deployment format version {version} (expected {VERSION})"
            ))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    format_version: StateVersion,
    game_root: PathBuf,
    root_identity: FileIdentity,
    slots: Vec<transaction::Slot>,
    directories: Vec<transaction::OwnedDir>,
}

/// Metadata differences by mod, with one relative example for each kind.
#[derive(Debug, Default)]
pub struct Audit {
    pub missing: BTreeMap<ModId, (usize, PathBuf)>,
    pub changed: BTreeMap<ModId, (usize, PathBuf)>,
}

impl Manifest {
    pub fn game_root(&self) -> &Path {
        &self.game_root
    }

    pub fn files(&self) -> impl Iterator<Item = &ManifestFile> {
        self.slots
            .iter()
            .filter(|slot| !slot.protected)
            .filter_map(|slot| slot.file.as_ref())
    }

    /// Count missing and changed destinations without touching their contents.
    /// Use the engine's normal ownership checks, including parent guards.
    pub fn audit(&self, root: &Path, audit: &mut Audit) -> Result<()> {
        if filesystem::directory_id(root)? != self.root_identity {
            return Err(DeployError::WrongGame(root.into()));
        }
        let parents = filesystem::ParentGuards::default();
        for slot in &self.slots {
            let Some(file) = slot.file.as_ref().filter(|_| !slot.protected) else { continue };
            let _guards = parents.guard(root, &slot.path)?;
            let group = match filesystem::observe(&root.join(&slot.path))? {
                filesystem::Observed::Missing => &mut audit.missing,
                actual if !actual.matches(file.stamp()) => &mut audit.changed,
                _ => continue,
            };
            group.entry(file.mod_id).or_insert_with(|| (0, slot.path.clone())).0 += 1;
        }
        Ok(())
    }

    /// True when a deployed mod file sits at this game-root-relative path.
    /// Callers that keep their own copy of a game-folder file use this to
    /// leave a mod's file alone. Case-insensitive, like the rest of deploy.
    pub fn owns(&self, relative: &Path) -> bool {
        let wanted = filesystem::key(relative);
        self.slots
            .iter()
            .filter(|slot| !slot.protected && slot.file.is_some())
            .any(|slot| filesystem::key(&slot.path) == wanted)
    }

    /// Game-root-relative paths protected from deployment and purge.
    pub fn preserved(&self) -> impl Iterator<Item = &Path> {
        self.slots
            .iter()
            .filter(|slot| slot.protected)
            .map(|slot| slot.path.as_path())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        save_json(path, self)
    }

    pub fn load(path: &Path) -> Result<Self> {
        load_json(path)
    }

    /// Run an operation that changes the mtimes of top-level mod files.
    /// Record the new timestamps only for files that matched the manifest
    /// before the operation and still have the same identity and bytes.
    fn record_plugin_timestamps<T>(
        &mut self,
        manifest_path: &Path,
        data: &Path,
        operation: impl FnOnce() -> T,
    ) -> Result<T> {
        validate_relative(data)?;
        let data_key = key(data);
        let mut before = Vec::new();
        for (index, slot) in self.slots.iter().enumerate() {
            let Some(file) = slot.file.as_ref().filter(|_| !slot.protected) else {
                continue;
            };
            if slot
                .path
                .parent()
                .is_none_or(|parent| key(parent) != data_key)
                || !slot.path.extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("esp") || ext.eq_ignore_ascii_case("esm")
                })
            {
                continue;
            }
            let path = self.game_root.join(&slot.path);
            if filesystem::observe(&path)?.matches(file.stamp()) {
                let digest = plugin_digest(&path)?;
                before.push((index, path, digest));
            }
        }
        let output = operation();
        let mut changed = false;
        for (index, path, before) in before {
            let Some(file) = self.slots[index].file.as_mut() else {
                continue;
            };
            let filesystem::Observed::File(now) = filesystem::observe(&path)? else {
                continue;
            };
            if now.modified != file.modified
                && now.identity == file.identity
                && now.size == file.size
                && plugin_digest(&path)? == before
            {
                file.modified = now.modified;
                changed = true;
            }
        }
        if changed {
            self.save(manifest_path)?;
        }
        Ok(output)
    }
}

/// Update the durable ownership record around a load-order write that may
/// redate deployed plugins.
pub fn record_plugin_timestamps<T>(
    game_root: &Path,
    data: &Path,
    backup_dir: &Path,
    operation: impl FnOnce() -> T,
) -> Result<T> {
    let root = fs::canonicalize(game_root).map_err(|error| io(game_root, error))?;
    transaction::record_plugin_timestamps(&root, data, backup_dir, operation)
}

fn plugin_digest(path: &Path) -> Result<[u8; 32]> {
    let mut file = fs::File::open(path).map_err(|error| io(path, error))?;
    let mut sha = Sha256::new();
    std::io::copy(&mut file, &mut sha).map_err(|error| io(path, error))?;
    Ok(sha.finalize().into())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgeReport {
    pub removed: Vec<PathBuf>,
    pub restored: Vec<PathBuf>,
    pub preserved: Vec<PathBuf>,
}

pub fn plan(input: &DeployInput) -> Result<DeployPlan> {
    plan_with_game_root_redirect(input, None)
}

/// Redirect a game-root subdirectory before computing conflicts and ownership.
/// The staging tree remains reusable across installations.
pub fn plan_with_game_root_redirect(
    input: &DeployInput,
    redirect: Option<(&Path, &Path)>,
) -> Result<DeployPlan> {
    let game_root =
        fs::canonicalize(&input.game_root).map_err(|error| io(&input.game_root, error))?;
    filesystem::directory_id(&game_root)?;
    let mod_dir = if input.mod_dir.is_absolute() {
        input
            .mod_dir
            .strip_prefix(&input.game_root)
            .or_else(|_| input.mod_dir.strip_prefix(&game_root))
            .map_err(|_| DeployError::UnsafePath(input.mod_dir.clone()))?
    } else {
        &input.mod_dir
    };
    let mod_dir = if mod_dir == Path::new(".") {
        Path::new("")
    } else {
        mod_dir
    };
    validate_relative(mod_dir)?;
    let files: Vec<_> = input
        .mods
        .par_iter()
        .map(|item| staged_files(item, &game_root, redirect))
        .collect();
    let mut candidates = BTreeMap::<_, (PlannedFile, Vec<ModId>)>::new();
    for files in files {
        for (path, file) in files? {
            let target = u8::from(file.target == DeployTarget::ModDir);
            candidates
                .entry((target, path))
                .and_modify(|(winner, losers)| {
                    if winner.mod_id != file.mod_id && !losers.contains(&winner.mod_id) {
                        losers.push(winner.mod_id);
                    }
                    *winner = file.clone();
                })
                .or_insert((file, Vec::new()));
        }
    }
    for item in &input.generated {
        let file = generated_file(item, &game_root)?;
        let target = u8::from(file.target == DeployTarget::ModDir);
        candidates.insert((target, key(&file.rel_path)), (file, Vec::new()));
    }
    let mut plan = DeployPlan {
        game_root,
        mod_dir: mod_dir.into(),
        winners: Vec::new(),
        conflicts: Vec::new(),
        conflict_winners: Vec::new(),
    };
    for ((_, path), (file, mut losers)) in candidates {
        losers.retain(|id| *id != file.mod_id);
        if !losers.is_empty() && file.mod_id != ModId::MIN {
            plan.conflicts.push(ConflictWinner {
                path,
                winner: file.mod_id,
                losers,
            });
            plan.conflict_winners.push(plan.winners.len());
        }
        plan.winners.push(file);
    }
    plan.check_collisions()?;
    Ok(plan)
}

fn generated_file(item: &GeneratedFile, game_root: &Path) -> Result<PlannedFile> {
    validate_relative(&item.rel_path)?;
    let source = fs::canonicalize(&item.source).map_err(|error| io(&item.source, error))?;
    let info = fs::symlink_metadata(&source).map_err(|error| io(&source, error))?;
    if filesystem::reparse(&info) || !info.is_file() {
        return Err(DeployError::UnsafePath(source));
    }
    if source.starts_with(game_root) || game_root.starts_with(&source) {
        return Err(DeployError::UnsafePath(source));
    }
    let staging_root = source
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| DeployError::UnsafePath(source.clone()))?
        .to_path_buf();
    Ok(PlannedFile {
        rel_path: item.rel_path.clone(),
        target: item.target,
        mod_id: ModId::MIN,
        source,
        staging_root,
    })
}

fn staged_files(
    item: &DeployMod,
    game_root: &Path,
    redirect: Option<(&Path, &Path)>,
) -> Result<BTreeMap<String, PlannedFile>> {
    use walkdir::WalkDir;
    let root = fs::canonicalize(&item.staging_dir).map_err(|error| io(&item.staging_dir, error))?;
    filesystem::directory_id(&root)?;
    if root.starts_with(game_root) || game_root.starts_with(&root) {
        return Err(DeployError::UnsafePath(root));
    }
    let mut files = BTreeMap::new();
    for entry in WalkDir::new(&root)
        .min_depth(1)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = entry.map_err(|source| DeployError::Walk {
            path: root.clone(),
            source,
        })?;
        let path = entry.path();
        let info = fs::symlink_metadata(path).map_err(|error| io(path, error))?;
        if filesystem::reparse(&info) || (!info.is_dir() && !info.is_file()) {
            return Err(DeployError::UnsafePath(path.to_path_buf()));
        }
        if info.is_dir() {
            continue;
        }
        let rel_path = path
            .strip_prefix(&root)
            .map_err(|_| DeployError::UnsafePath(path.into()))?;
        let rel_path = match redirect {
            Some((from, to)) if item.target == DeployTarget::GameRoot => rel_path
                .strip_prefix(from)
                .map_or_else(|_| rel_path.to_path_buf(), |rest| to.join(rest)),
            _ => rel_path.to_path_buf(),
        };
        validate_relative(&rel_path)?;
        files.insert(
            key(&rel_path),
            PlannedFile {
                rel_path,
                target: item.target,
                mod_id: item.id,
                source: path.to_path_buf(),
                staging_root: root.clone(),
            },
        );
    }
    Ok(files)
}

/// Apply the plan and return the current deployment manifest.
///
/// Supply the same private backup directory for all deployments and purges
/// of this game. Hearth stores the checkpoint and recovery journal there.
pub fn deploy(
    plan: &DeployPlan,
    previous: Option<&Manifest>,
    backup_dir: &Path,
    progress: ProgressSink,
) -> Result<Manifest> {
    deploy_with_options(
        plan,
        previous,
        backup_dir,
        progress,
        DeployOptions::default(),
    )
}

pub fn deploy_with_options(
    plan: &DeployPlan,
    previous: Option<&Manifest>,
    backup_dir: &Path,
    progress: ProgressSink,
    options: DeployOptions,
) -> Result<Manifest> {
    let wanted = plan
        .winners
        .iter()
        .map(|file| (plan.destination(file), file))
        .collect();
    transaction::run(
        &plan.game_root,
        wanted,
        previous,
        backup_dir,
        progress,
        options,
    )
    .map(|(manifest, _)| manifest)
}

/// Remove unchanged deployed files and restore originals when their paths are free.
pub fn purge(
    manifest: &Manifest,
    backup_dir: &Path,
    progress: ProgressSink,
) -> Result<PurgeReport> {
    transaction::run(
        &manifest.game_root,
        Vec::new(),
        Some(manifest),
        backup_dir,
        progress,
        DeployOptions::default(),
    )
    .map(|(_, report)| report)
}

/// Recover and purge the engine checkpoint when the caller has no manifest.
pub fn purge_state(
    game_root: &Path,
    backup_dir: &Path,
    progress: ProgressSink,
) -> Result<PurgeReport> {
    let root = fs::canonicalize(game_root).map_err(|error| io(game_root, error))?;
    transaction::run(&root, Vec::new(), None, backup_dir, progress, DeployOptions::default())
        .map(|(_, report)| report)
}

pub fn check_same_volume(a: &Path, b: &Path) -> bool {
    filesystem::volume(a).is_some_and(|volume| filesystem::volume(b) == Some(volume))
}

/// Whether a deployment root has committed or interrupted work to reconcile.
pub fn has_state(backup: &Path) -> bool {
    backup.join("manifest.json").exists() || backup.join("pending.json").exists()
}

/// Whether an interrupted batch is waiting in `pending.json`. Cheap: checks
/// one file, so callers can ask before every game launch.
pub fn has_pending(backup: &Path) -> bool {
    backup.join("pending.json").exists()
}

/// Finish an interrupted batch, if any, without deploying anything new.
/// Afterwards the engine checkpoint (`manifest.json` in `backup_dir`)
/// matches the game folder.
pub fn recover(game_root: &Path, backup_dir: &Path, progress: ProgressSink) -> Result<()> {
    let root = fs::canonicalize(game_root).map_err(|error| io(game_root, error))?;
    transaction::recover_only(&root, backup_dir, progress)
}

/// The engine checkpoint for a deployment root, if one exists.
pub fn checkpoint(backup: &Path) -> Result<Option<Manifest>> {
    load_optional(&backup.join("manifest.json"))
}

fn io(path: &Path, source: std::io::Error) -> DeployError {
    DeployError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn load_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path).map_err(|error| io(path, error))?;
    serde_json::from_slice(&bytes).map_err(|source| {
        // A legacy journal may fail to decode a nested job before serde
        // reaches the version field. Check the header on the error path.
        #[derive(Deserialize)]
        struct Header {
            format_version: Option<u32>,
        }
        if serde_json::from_slice::<Header>(&bytes)
            .is_ok_and(|header| header.format_version.is_none())
        {
            DeployError::UnversionedState(path.into())
        } else {
            DeployError::Json {
                path: path.into(),
                source,
            }
        }
    })
}

fn load_optional<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match load_json(path) {
        Ok(value) => Ok(Some(value)),
        Err(DeployError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn save_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|error| io(parent, error))?;
    let mut writer = BufWriter::new(temp.as_file_mut());
    serde_json::to_writer(&mut writer, value).map_err(|source| DeployError::Json {
        path: path.into(),
        source,
    })?;
    writer.flush().map_err(|error| io(path, error))?;
    drop(writer);
    temp.as_file().sync_all().map_err(|error| io(path, error))?;
    temp.persist(path).map_err(|error| io(path, error.error))?;
    #[cfg(unix)]
    fs::File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(|error| io(parent, error))?;
    #[cfg(test)]
    filesystem::note_durable(path.file_name().unwrap_or_default().to_string_lossy());
    Ok(())
}

#[cfg(test)]
mod tests;
