//! Per-profile game INI files.
//!
//! Mod Organizer 2 keeps a profile's INIs authoritative and lets USVFS redirect
//! `Documents\My Games\…` at the game. Vortex stores a per-profile fragment and
//! merges it into the live INI. Hearth has no virtual filesystem, so it swaps
//! copies on disk: the first enable backs up the shared files, every time a
//! profile takes over from the shared files they are copied aside again,
//! switching profiles copies one profile's set in, and turning the feature off
//! puts the latest shared copy back. Every write is a temp file plus a rename,
//! with a journal so a crash between files resumes instead of mixing two
//! profiles.
//!
//! File names follow Vortex's gamebryo `iniFileNames` / MO2's gamebryo INI list
//! and the store folder overlays already in [`crate::store_layout`]. The folder
//! changes per store; the file names do not. See `ARCHITECTURE.md`.

use hearth_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IniPlace {
    MyGames,
    GameRoot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniSpec {
    /// Path under the profile store and the originals backup. Forward slashes.
    pub storage: String,
    pub place: IniPlace,
    /// Path relative to My Games or the game install.
    pub relative: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniListing {
    pub storage: String,
    pub name: String,
}

/// One INI as the editor sees it. `revision` changes whenever the file does,
/// so a save can't overwrite a change made after the editor read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniText {
    pub text: String,
    pub revision: String,
}

type DeployOwned = dyn Fn(&Path) -> bool + Send + Sync;

pub struct ProfileFiles {
    storage: PathBuf,
    my_games: PathBuf,
    game_root: PathBuf,
    specs: Vec<IniSpec>,
    live_layout: Vec<String>,
    /// Files that receive `SLocalSavePath`, highest priority first.
    save_path: Vec<String>,
    default_saves: &'static str,
    local_saves: bool,
    /// Where an earlier Hearth build recorded this game's live INIs, when that
    /// location was wrong. A state file with this layout is migrated, not refused.
    legacy_layout: Option<Vec<String>>,
    /// Says whether a deployed mod owns a game-root-relative path. Hearth never
    /// replaces a mod's file in the game folder; only the deploy engine may.
    deploy_owned: Option<Box<DeployOwned>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct DiskState {
    #[serde(default)]
    live_layout: Vec<String>,
    #[serde(default)]
    originals_secured: bool,
    #[serde(default)]
    live_owner: Option<i64>,
    #[serde(default)]
    previous_save_paths: BTreeMap<String, PathMem>,
    #[serde(default)]
    save_path_overlays: BTreeMap<String, SavePathOverlay>,
    #[serde(default)]
    journal: Option<Journal>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum PathMem {
    Absent,
    Value { text: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavePathOverlay {
    separate: bool,
    value: String,
    originals: BTreeMap<String, Option<Vec<u8>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Journal {
    op: String,
    profile: i64,
    index: usize,
    #[serde(default)]
    next_profile: Option<i64>,
}

pub fn manages_inis(game_id: &str) -> bool {
    catalog(game_id, false).is_some()
}

/// `xbox` is the same flag [`ProfileFiles::open`] takes for this install.
pub fn manages_local_saves(game_id: &str, xbox: bool) -> bool {
    catalog(game_id, xbox).is_some_and(|game| game.local_saves)
}

impl ProfileFiles {
    /// `storage` is under Hearth's data directory, never under Documents.
    /// `my_games` and `game_root` are the live folders the game reads.
    pub fn open(
        game_id: &str,
        xbox: bool,
        storage: PathBuf,
        my_games: PathBuf,
        game_root: PathBuf,
    ) -> Option<Self> {
        let game = catalog(game_id, xbox)?;
        let mut files = Self {
            storage,
            my_games,
            game_root,
            specs: game.specs,
            live_layout: Vec::new(),
            save_path: game.save_path,
            default_saves: game.default_saves,
            local_saves: game.local_saves,
            legacy_layout: None,
            deploy_owned: None,
        };
        // The layout keeps the catalog spelling, so a case-only difference in
        // a Proton prefix never reads as a moved settings folder.
        files.live_layout = files.specs.iter().map(|spec| crate::util::path_key(&files.layout_path(spec))).collect();
        // Builds up to 0.2.19 treated the Oblivion Remastered install as its
        // settings folder. The game reads Documents\My Games\Oblivion Remastered.
        if game_id == "oblivionremastered" {
            files.legacy_layout = Some(
                files.specs.iter().map(|spec| crate::util::path_key(&join(&files.game_root, &spec.relative))).collect(),
            );
        }
        Some(files)
    }

    /// Refuse to replace a game-folder INI while a deployed mod owns it.
    /// `owned` gets the path relative to the game folder.
    #[must_use]
    pub fn with_deploy_owner(mut self, owned: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        self.deploy_owned = Some(Box::new(owned));
        self
    }

    pub fn listings(&self) -> Vec<IniListing> {
        self.specs
            .iter()
            .map(|spec| {
                let name = spec.storage.rsplit(['/', '\\']).next().unwrap_or(&spec.storage);
                IniListing {
                    // Starfield has a Starfield.ini in Documents and one in the game folder.
                    name: match spec.place {
                        IniPlace::MyGames => name.to_string(),
                        IniPlace::GameRoot => format!("{name} (game folder)"),
                    },
                    storage: spec.storage.clone(),
                }
            })
            .collect()
    }

    pub fn allows_local_saves(&self) -> bool {
        self.local_saves
    }

    pub fn owner(&self) -> Result<Option<i64>> {
        Ok(self.load()?.live_owner)
    }

    /// Copy the source INIs, including live edits when it owns them. Strip
    /// Hearth's save-path override so the copy starts from the underlying INIs.
    pub fn copy_profile(
        &self,
        source: i64,
        copy: i64,
        source_saves: &Path,
        copy_saves: Option<&Path>,
    ) -> Result<()> {
        self.recover_atomics()?;
        self.resume()?;
        let state = self.load()?;
        let live = state.live_owner == Some(source);
        let prefix = if live { "live" } else { "profile" };
        let key = source.to_string();
        let overlay = state.save_path_overlays.get(&key);
        let source_save_path = windows_dir(source_saves);
        for spec in &self.specs {
            let from = if live { self.live_path(spec) } else { self.stored(source, spec) };
            let to = self.stored(copy, spec);
            let mut bytes = read_optional(&from)?;
            let had_copy = bytes.is_some() || marker(&from).is_file();
            if self.save_path.contains(&spec.storage)
                && let Some(current) = bytes.as_deref()
            {
                if let Some(overlay) = overlay
                    && let Some(original) = overlay.originals.get(&format!("{prefix}/{}", spec.storage))
                {
                    bytes = without_save_overlay(current, original, self.can_create_save_ini(spec), &overlay.value);
                } else if ini_get(&decode_ini(current), "General", "SLocalSavePath")
                    .is_some_and(|path| path.eq_ignore_ascii_case(&source_save_path))
                {
                    let previous = match state.previous_save_paths.get(&key) {
                        Some(PathMem::Value { text }) => Some(text.as_str()),
                        _ => None,
                    };
                    bytes = edit_save_key(Some(current), false, previous);
                }
            }
            if let Some(bytes) = bytes {
                replace_file(&to, &bytes)?;
            } else if live || had_copy {
                write_bytes(&marker(&to), b"absent")?;
            }
        }
        if let Some(dir) = copy_saves {
            let parent = dir.parent().ok_or_else(|| Error::Other("Missing saves directory parent".into()))?;
            fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
            fs::create_dir(dir).map_err(|e| Error::io(dir, e))?;
        }
        Ok(())
    }

    /// Remove a retired profile's copies and save path bookkeeping after the
    /// live files have switched to another profile or to shared settings.
    pub fn remove_profile(&self, profile: i64) -> Result<()> {
        let mut state = self.load()?;
        if state.live_owner == Some(profile) || state.journal.is_some() {
            return Err(Error::Other("Switch profiles before removing these game settings.".into()));
        }
        let key = profile.to_string();
        let had_previous = state.previous_save_paths.remove(&key).is_some();
        let had_overlay = state.save_path_overlays.remove(&key).is_some();
        if had_previous || had_overlay {
            self.store(&state)?;
        }
        let dir = self.profile_dir(profile);
        match fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::io(dir, error)),
        }
    }

    /// Complete an interrupted swap before checking which profile owns the INIs.
    pub fn recover_owner(&self) -> Result<Option<i64>> {
        self.recover_atomics()?;
        self.resume()?;
        self.owner()
    }

    /// Install the next profile's INIs or restore the shared originals while
    /// retiring the current owner. Its stored copies need no final save-back.
    pub fn replace_owner(&self, owner: i64, next: Option<i64>) -> Result<()> {
        let mut state = self.load()?;
        if state.live_owner != Some(owner) || state.journal.is_some() {
            return Err(Error::Other("The profile no longer owns the live game settings.".into()));
        }
        if let Some(next) = next {
            self.seed(next)?;
        }
        self.check_swap_writable(next)?;
        match next {
            Some(next) => self.install_from(&mut state, next, 0),
            None => self.restore_from(&mut state, 0),
        }
    }

    /// Turn separate settings on: back up the shared files once, copy them
    /// aside again when no profile owns them, seed this profile, and make its
    /// copies the live files.
    pub fn engage(&self, profile: i64) -> Result<()> {
        self.recover_atomics()?;
        self.resume()?;
        self.ensure_originals()?;
        self.snapshot_shared()?;
        self.seed(profile)?;
        if self.load()?.live_owner != Some(profile) {
            self.check_swap_writable(Some(profile))?;
        }
        self.activate(profile)
    }

    /// Turn separate settings off for whoever currently owns the live files.
    /// The latest copy of the shared files is restored. Profile copies are kept.
    pub fn disarm(&self) -> Result<()> {
        self.recover_atomics()?;
        self.resume()?;
        let state = self.load()?;
        if let Some(owner) = state.live_owner {
            self.check_swap_writable(None)?;
            let mut state = self.load()?;
            self.save_owner(&mut state, owner, None)?;
            let mut state = self.load()?;
            self.restore_from(&mut state, 0)?;
        }
        Ok(())
    }

    pub fn read_ini(&self, profile: i64, separate: bool, storage: &str) -> Result<IniText> {
        self.recover_atomics()?;
        self.resume()?;
        let spec = self.spec(storage)?;
        let bytes = editor_bytes(&self.editor_path(profile, separate, spec)?)?;
        Ok(IniText {
            text: bytes.as_deref().map(decode_ini).unwrap_or_default(),
            revision: revision_of(profile, separate, storage, bytes.as_deref()),
        })
    }

    /// Save the editor's text. `revision` comes from [`Self::read_ini`]; if
    /// the game or another program changed the file since, nothing is
    /// written. Returns the file's new revision for the next save.
    pub fn write_ini(&self, profile: i64, separate: bool, storage: &str, revision: &str, text: &str) -> Result<String> {
        validate_ini(text).map_err(|e| Error::Other(format!("line {}: {}", e.line, e.message)))?;
        self.recover_atomics()?;
        self.resume()?;
        let spec = self.spec(storage)?.clone();
        let source = self.editor_path(profile, separate, &spec)?;
        if revision != revision_of(profile, separate, storage, editor_bytes(&source)?.as_deref()) {
            let name = spec.relative.rsplit(['/', '\\']).next().unwrap_or(&spec.relative);
            return Err(Error::Other(format!(
                "{name} changed outside Firefellow after you opened it, so Firefellow didn't save. Select it again to load the new version, then redo your edit."
            )));
        }
        let state = self.load()?;
        let original = read_optional(&source)?;
        let bytes = ini_encoding(original.as_deref().unwrap_or_default()).encode(text);
        let writes_live = !separate || state.live_owner == Some(profile) || state.live_owner.is_none();
        if writes_live {
            self.guard_game_root(&spec, Some(&bytes))?;
        }
        if separate {
            let dest = self.stored(profile, &spec);
            replace_file(&dest, &bytes)?;
            let _ = fs::remove_file(marker(&dest));
        }
        if writes_live {
            replace_file(&self.live_path(&spec), &bytes)?;
        }
        // The source is always one of the files just written.
        Ok(revision_of(profile, separate, storage, Some(&bytes)))
    }

    /// The file the editor shows and saves: the live one, unless this profile
    /// keeps its own copy and another profile's files are live.
    fn editor_path(&self, profile: i64, separate: bool, spec: &IniSpec) -> Result<PathBuf> {
        let owner = self.load()?.live_owner;
        Ok(if !separate || owner == Some(profile) { self.live_path(spec) } else { self.stored(profile, spec) })
    }

    /// Point `SLocalSavePath` at `absolute` (with a trailing backslash), or put
    /// the previous value back. The previous value is remembered once, so a
    /// second enable does not forget what the user had.
    pub fn set_local_saves(&self, profile: i64, separate: bool, enabled: bool, absolute: &Path) -> Result<()> {
        if !self.local_saves {
            return Err(Error::Other("this game has no per-profile save folder setting".into()));
        }
        self.recover_atomics()?;
        self.resume()?;
        let mut state = self.load()?;
        let key = profile.to_string();
        if enabled {
            let value = windows_dir(absolute);
            if !state.previous_save_paths.contains_key(&key)
                && let std::collections::btree_map::Entry::Vacant(entry) = state.save_path_overlays.entry(key)
            {
                let originals = self.save_key_paths(profile, separate, state.live_owner)
                    .into_iter()
                    .map(|(key, path, _)| Ok((key, read_optional(&path)?)))
                    .collect::<Result<_>>()?;
                entry.insert(SavePathOverlay { separate, value: value.clone(), originals });
                self.store(&state)?;
            }
            self.write_save_key(profile, separate, Some(&value))?;
        } else if let Some(overlay) = state.save_path_overlays.get(&key) {
            self.restore_save_overlay(profile, overlay, state.live_owner)?;
            state.save_path_overlays.remove(&key);
            self.store(&state)?;
        } else if let Some(previous) = state.previous_save_paths.get(&key) {
            let value = match previous {
                PathMem::Absent => None,
                PathMem::Value { text } => Some(text.as_str()),
            };
            self.write_save_key(profile, separate, value)?;
            state.previous_save_paths.remove(&key);
            self.store(&state)?;
        }
        Ok(())
    }

    /// Remove the current overlay before changing which set of INIs is live.
    /// When this install has no per-profile save folders (Starfield from the
    /// Xbox app), every overlay comes off, including one an earlier build
    /// wrote for `profile`.
    pub fn prepare_local_saves(&self, profile: i64, separate: bool) -> Result<()> {
        self.recover_atomics()?;
        self.resume()?;
        let mut state = self.load()?;
        let target = profile.to_string();
        let mut restored = Vec::new();
        for (key, overlay) in &state.save_path_overlays {
            if self.local_saves && key == &target && overlay.separate == separate {
                continue;
            }
            let owner = key.parse().map_err(|error| Error::Other(format!("invalid save path owner: {error}")))?;
            self.restore_save_overlay(owner, overlay, state.live_owner)?;
            restored.push(key.clone());
        }
        if !restored.is_empty() {
            for key in restored {
                state.save_path_overlays.remove(&key);
            }
            self.store(&state)?;
        }
        Ok(())
    }

    /// Put the remembered shared path back into the live INIs without forgetting it.
    /// Used when another profile is about to be shown. Toggle-off still uses
    /// [`Self::set_local_saves`], which drops the memory.
    pub fn hide_local_save(&self, profile: i64) -> Result<()> {
        if !self.local_saves {
            return Ok(());
        }
        self.recover_atomics()?;
        self.resume()?;
        let state = self.load()?;
        if let Some(overlay) = state.save_path_overlays.get(&profile.to_string()) {
            return self.restore_save_overlay(profile, overlay, state.live_owner);
        }
        let Some(previous) = state.previous_save_paths.get(&profile.to_string()).cloned() else {
            return Ok(());
        };
        let value = match previous {
            PathMem::Absent => None,
            PathMem::Value { text } => Some(text),
        };
        self.write_save_key(profile, false, value.as_deref())
    }

    /// Directory the active profile's saves are listed from.
    /// An absolute `SLocalSavePath` wins over the default `Saves` folder.
    /// `local_override` is the folder Hearth itself set while local saves are on.
    pub fn saves_directory(&self, profile: i64, separate: bool, local_override: Option<&Path>) -> PathBuf {
        if let Some(dir) = local_override {
            return dir.to_path_buf();
        }
        if let Ok(PathMem::Value { text }) = self.current_save_path(profile, separate) {
            return resolve_save_path(&self.my_games, &text);
        }
        live_join(&self.my_games, self.default_saves)
    }

    fn activate(&self, profile: i64) -> Result<()> {
        let mut state = self.load()?;
        if state.live_owner == Some(profile) {
            return self.save_owner(&mut state, profile, None);
        }
        if let Some(owner) = state.live_owner {
            return self.save_owner(&mut state, owner, Some(profile));
        }
        self.install_from(&mut state, profile, 0)
    }

    fn ensure_originals(&self) -> Result<()> {
        let mut state = self.load()?;
        if state.originals_secured {
            return Ok(());
        }
        let start = match &state.journal {
            Some(journal) if journal.op == "secure" => journal.index,
            _ => 0,
        };
        self.secure_from(&mut state, start)
    }

    fn secure_from(&self, state: &mut DiskState, start: usize) -> Result<()> {
        state.journal = Some(Journal { op: "secure".into(), profile: 0, index: start, next_profile: None });
        self.store(state)?;
        for spec in self.specs.iter().skip(start) {
            self.secure_one(spec)?;
        }
        state.originals_secured = true;
        state.journal = None;
        self.store(state)
    }

    fn secure_one(&self, spec: &IniSpec) -> Result<()> {
        let dest = self.original(spec);
        if dest.is_file() || marker(&dest).is_file() {
            return Ok(());
        }
        if let Some(bytes) = read_optional(&self.live_path(spec))? {
            replace_file(&dest, &bytes)
        } else {
            write_bytes(&marker(&dest), b"absent")
        }
    }

    /// While no profile owns the live files they are the shared settings, and
    /// the player or the game may have changed them since the first enable.
    /// Copy them aside before a profile takes over, so turning separate
    /// settings off, or switching to a profile without them, brings back these
    /// and not the first-enable backup. That backup itself never changes.
    ///
    /// The copy is read only once a profile owns the live files, and the next
    /// engage copies everything again before it lets a profile take over, so
    /// an interrupted copy needs no journal.
    fn snapshot_shared(&self) -> Result<()> {
        if self.load()?.live_owner.is_some() {
            return Ok(());
        }
        for spec in &self.specs {
            self.snapshot_one(spec)?;
        }
        Ok(())
    }

    fn snapshot_one(&self, spec: &IniSpec) -> Result<()> {
        let dest = self.shared_copy(spec);
        match read_optional(&self.live_path(spec))? {
            Some(bytes) => {
                replace_file(&dest, &bytes)?;
                remove_file(&marker(&dest))
            }
            None => {
                write_bytes(&marker(&dest), b"absent")?;
                remove_file(&dest)
            }
        }
    }

    /// The shared settings to put back: the copy taken when a profile last
    /// took over from them, or the first-enable backup before there is one.
    fn shared_ini(&self, spec: &IniSpec) -> Result<Option<Vec<u8>>> {
        let copy = self.shared_copy(spec);
        let bytes = read_optional(&copy)?;
        if bytes.is_some() || marker(&copy).is_file() {
            return Ok(bytes);
        }
        read_optional(&self.original(spec))
    }

    fn seed(&self, profile: i64) -> Result<()> {
        let state = self.load()?;
        let from_shared = state.live_owner.is_some_and(|owner| owner != profile);
        for spec in &self.specs {
            let dest = self.stored(profile, spec);
            if dest.is_file() || marker(&dest).is_file() {
                continue;
            }
            if from_shared {
                match self.shared_ini(spec)? {
                    Some(bytes) => replace_file(&dest, &bytes)?,
                    None => write_bytes(&marker(&dest), b"absent")?,
                }
            } else {
                self.save_one(profile, spec)?;
            }
        }
        Ok(())
    }

    fn save_owner(&self, state: &mut DiskState, profile: i64, next: Option<i64>) -> Result<()> {
        self.save_from(state, profile, 0, next)?;
        if let Some(next) = next {
            self.install_from(state, next, 0)
        } else {
            state.journal = None;
            self.store(state)
        }
    }

    fn save_from(&self, state: &mut DiskState, profile: i64, start: usize, next: Option<i64>) -> Result<()> {
        state.journal = Some(Journal { op: "save".into(), profile, index: start, next_profile: next });
        self.store(state)?;
        for spec in self.specs.iter().skip(start) {
            self.save_one(profile, spec)?;
        }
        Ok(())
    }

    fn save_one(&self, profile: i64, spec: &IniSpec) -> Result<()> {
        let dest = self.stored(profile, spec);
        if let Some(bytes) = read_optional(&self.live_path(spec))? {
            replace_file(&dest, &bytes)?;
            let _ = fs::remove_file(marker(&dest));
        } else {
            if dest.is_file() {
                fs::remove_file(&dest).map_err(|e| Error::io(&dest, e))?;
            }
            write_bytes(&marker(&dest), b"absent")?;
        }
        Ok(())
    }

    fn install_from(&self, state: &mut DiskState, profile: i64, start: usize) -> Result<()> {
        state.journal = Some(Journal { op: "install".into(), profile, index: start, next_profile: None });
        self.store(state)?;
        for spec in self.specs.iter().skip(start) {
            self.install_one(profile, spec, state.live_owner)?;
        }
        state.live_owner = Some(profile);
        state.journal = None;
        self.store(state)
    }

    fn install_one(&self, profile: i64, spec: &IniSpec, saved_owner: Option<i64>) -> Result<()> {
        let live = self.live_path(spec);
        let incoming = self.incoming_ini(Some(profile), spec)?;
        self.guard_game_root(spec, incoming.as_deref())?;
        self.keep_divergent(spec, incoming.as_deref(), saved_owner)?;
        match incoming {
            Some(bytes) => replace_file(&live, &bytes),
            None => remove_file(&live),
        }
    }

    fn incoming_ini(&self, profile: Option<i64>, spec: &IniSpec) -> Result<Option<Vec<u8>>> {
        if let Some(profile) = profile {
            let stored = self.stored(profile, spec);
            let bytes = read_optional(&stored)?;
            if bytes.is_some() || marker(&stored).is_file() {
                return Ok(bytes);
            }
        }
        self.shared_ini(spec)
    }

    fn check_swap_writable(&self, profile: Option<i64>) -> Result<()> {
        for spec in &self.specs {
            let live = self.live_path(spec);
            if let Err(error) = check_writable(&live)
                && read_optional(&live)? != self.incoming_ini(profile, spec)?
            {
                return Err(error);
            }
            self.guard_game_root(spec, self.incoming_ini(profile, spec)?.as_deref())?;
        }
        Ok(())
    }

    fn owned_by_deploy(&self, spec: &IniSpec) -> bool {
        spec.place == IniPlace::GameRoot
            && self.deploy_owned.as_ref().is_some_and(|owned| owned(&join(Path::new(""), &spec.relative)))
    }

    /// A game-folder INI that a deployed mod owns may only stay as it is.
    fn guard_game_root(&self, spec: &IniSpec, incoming: Option<&[u8]>) -> Result<()> {
        if !self.owned_by_deploy(spec) || read_optional(&self.live_path(spec))?.as_deref() == incoming {
            return Ok(());
        }
        Err(Error::Other(format!(
            "{} in the game folder belongs to a deployed mod, so Firefellow won't change it. Disable that mod, let Firefellow deploy, then try again.",
            spec.relative
        )))
    }

    fn restore_from(&self, state: &mut DiskState, start: usize) -> Result<()> {
        state.journal = Some(Journal {
            op: "restore".into(),
            profile: state.live_owner.unwrap_or(0),
            index: start,
            next_profile: None,
        });
        self.store(state)?;
        for spec in self.specs.iter().skip(start) {
            self.restore_one(spec, state.live_owner)?;
        }
        state.live_owner = None;
        state.journal = None;
        self.store(state)
    }

    fn restore_one(&self, spec: &IniSpec, saved_owner: Option<i64>) -> Result<()> {
        let live = self.live_path(spec);
        let incoming = self.shared_ini(spec)?;
        self.guard_game_root(spec, incoming.as_deref())?;
        self.keep_divergent(spec, incoming.as_deref(), saved_owner)?;
        match incoming {
            Some(bytes) => replace_file(&live, &bytes),
            None => remove_file(&live),
        }
    }

    /// Keep a live file that matches neither the incoming file, the saved
    /// outgoing copy, nor a backup of the shared files, so an edit that Hearth
    /// has no other copy of is not thrown away.
    fn keep_divergent(&self, spec: &IniSpec, incoming: Option<&[u8]>, saved_owner: Option<i64>) -> Result<()> {
        let live = self.live_path(spec);
        if !live.is_file() {
            return Ok(());
        }
        let live_bytes = fs::read(&live).map_err(|e| Error::io(&live, e))?;
        if incoming.is_some_and(|bytes| bytes == live_bytes) {
            return Ok(());
        }
        if let Some(owner) = saved_owner
            && read_optional(&self.stored(owner, spec))?.as_deref() == Some(&live_bytes)
        {
            return Ok(());
        }
        if self.shared_ini(spec)?.as_deref() == Some(&live_bytes) {
            return Ok(());
        }
        let orig = self.original(spec);
        if orig.is_file() {
            let orig_bytes = fs::read(&orig).map_err(|e| Error::io(&orig, e))?;
            if orig_bytes == live_bytes {
                return Ok(());
            }
        }
        let name = format!(
            "{}-{}",
            stamp(),
            spec.storage.replace(['/', '\\'], "_")
        );
        replace_file(&self.storage.join("kept").join(name), &live_bytes)
    }

    fn resume(&self) -> Result<()> {
        let mut state = self.load()?;
        let Some(journal) = state.journal.clone() else {
            return Ok(());
        };
        match journal.op.as_str() {
            "secure" => self.secure_from(&mut state, journal.index),
            "save" => {
                self.save_from(&mut state, journal.profile, journal.index, journal.next_profile)?;
                if let Some(next) = journal.next_profile {
                    self.install_from(&mut state, next, 0)
                } else {
                    state.journal = None;
                    self.store(&state)
                }
            }
            "install" => self.install_from(&mut state, journal.profile, journal.index),
            "restore" => self.restore_from(&mut state, journal.index),
            _ => {
                state.journal = None;
                self.store(&state)
            }
        }
    }

    fn recover_atomics(&self) -> Result<()> {
        recover_file(&self.state_path())?;
        // Check the INI layout before touching any live replacements left by
        // an earlier run. Documents redirection or a store change can move it.
        self.load()?;
        for spec in &self.specs {
            recover_file(&self.live_path(spec))?;
            recover_file(&self.original(spec))?;
            recover_file(&self.shared_copy(spec))?;
        }
        let profiles = self.storage.join("profiles");
        if let Ok(entries) = fs::read_dir(&profiles) {
            for entry in entries.flatten() {
                if !entry.path().is_dir() {
                    continue;
                }
                for spec in &self.specs {
                    recover_file(&join(&entry.path(), &spec.storage))?;
                }
            }
        }
        self.retire_stale_save_keys()
    }

    fn current_save_path(&self, profile: i64, separate: bool) -> Result<PathMem> {
        let state = self.load()?;
        let from_live = !separate || state.live_owner == Some(profile) || state.live_owner.is_none();
        for storage in &self.save_path {
            let Some(spec) = self.specs.iter().find(|spec| &spec.storage == storage) else {
                continue;
            };
            let path = if from_live { self.live_path(spec) } else { self.stored(profile, spec) };
            if !path.is_file() {
                continue;
            }
            let text = decode_ini(&fs::read(&path).map_err(|e| Error::io(&path, e))?);
            if let Some(value) = ini_get(&text, "General", "SLocalSavePath") {
                return Ok(PathMem::Value { text: value });
            }
        }
        Ok(PathMem::Absent)
    }

    fn write_save_key(&self, profile: i64, separate: bool, value: Option<&str>) -> Result<()> {
        let state = self.load()?;
        for (_, path, creatable) in self.save_key_paths(profile, separate, state.live_owner) {
            let current = read_optional(&path)?;
            if let Some(updated) = edit_save_key(current.as_deref(), creatable, value) {
                replace_file(&path, &updated)?;
            }
        }
        Ok(())
    }

    fn save_key_paths(&self, profile: i64, separate: bool, owner: Option<i64>) -> Vec<(String, PathBuf, bool)> {
        let mut paths = Vec::new();
        for spec in self.specs.iter().filter(|spec| self.save_path.contains(&spec.storage)) {
            let creatable = self.can_create_save_ini(spec);
            if separate {
                paths.push((format!("profile/{}", spec.storage), self.stored(profile, spec), creatable));
            }
            if !separate || owner.is_none() || owner == Some(profile) {
                paths.push((format!("live/{}", spec.storage), self.live_path(spec), creatable));
            }
        }
        paths
    }

    fn can_create_save_ini(&self, spec: &IniSpec) -> bool {
        spec.storage.to_ascii_lowercase().contains("custom") || self.save_path.len() == 1
    }

    fn restore_save_overlay(&self, profile: i64, overlay: &SavePathOverlay, owner: Option<i64>) -> Result<()> {
        for (key, path, creatable) in self.save_key_paths(profile, overlay.separate, owner) {
            let Some(original) = overlay.originals.get(&key) else { continue };
            let Some(current) = read_optional(&path)? else { continue };
            let restored = without_save_overlay(&current, original, creatable, &overlay.value);
            if restored.as_deref() == Some(&current) {
                continue;
            }
            match restored {
                Some(bytes) => replace_file(&path, &bytes)?,
                None => remove_file(&path)?,
            }
        }
        Ok(())
    }

    fn spec(&self, storage: &str) -> Result<&IniSpec> {
        self.specs.iter().find(|spec| spec.storage == storage).ok_or_else(|| {
            Error::Other(format!("this game has no settings file named {storage}"))
        })
    }

    /// The file the game reads. Under Proton an existing file keeps its own
    /// case, so a lower-case `skyrimcustom.ini` is used, not shadowed.
    fn live_path(&self, spec: &IniSpec) -> PathBuf {
        match spec.place {
            IniPlace::MyGames => live_join(&self.my_games, &spec.relative),
            IniPlace::GameRoot => live_join(&self.game_root, &spec.relative),
        }
    }

    /// The catalog spelling of [`Self::live_path`], for the recorded layout.
    fn layout_path(&self, spec: &IniSpec) -> PathBuf {
        match spec.place {
            IniPlace::MyGames => join(&self.my_games, &spec.relative),
            IniPlace::GameRoot => join(&self.game_root, &spec.relative),
        }
    }

    fn stored(&self, profile: i64, spec: &IniSpec) -> PathBuf {
        join(&self.profile_dir(profile), &spec.storage)
    }

    fn profile_dir(&self, profile: i64) -> PathBuf {
        self.storage.join("profiles").join(profile.to_string())
    }

    fn original(&self, spec: &IniSpec) -> PathBuf {
        join(&self.storage.join("originals"), &spec.storage)
    }

    /// The shared files as they were when a profile last took over from them.
    fn shared_copy(&self, spec: &IniSpec) -> PathBuf {
        join(&self.storage.join("shared"), &spec.storage)
    }

    fn state_path(&self) -> PathBuf {
        self.storage.join("state.json")
    }

    fn load(&self) -> Result<DiskState> {
        let path = self.state_path();
        let mut state: DiskState = match read_optional(&path)? {
            Some(bytes) => serde_json::from_slice(&bytes)?,
            None => DiskState::default(),
        };
        if state.live_layout.is_empty() {
            state.live_layout.clone_from(&self.live_layout);
        } else if state.live_layout != self.live_layout && self.legacy_layout.as_ref() == Some(&state.live_layout) {
            return self.migrate_legacy_layout(state);
        } else if state.live_layout != self.live_layout {
            return Err(Error::Other(
                "The game settings folder changed. Restore the previous location before changing profiles or playing through Firefellow.".into(),
            ));
        }
        Ok(state)
    }

    /// The recorded files were in the wrong folder, which the game never read.
    /// Set aside the backups of that folder so they are never restored over the
    /// real files, and drop "file was absent" markers that described it.
    /// Profile copies with contents stay. Nothing in the game folder changes.
    /// The next profile switch or Play secures the real files and re-engages.
    fn migrate_legacy_layout(&self, old: DiskState) -> Result<DiskState> {
        let aside = self.storage.join(format!("install-folder-layout-{}", stamp()));
        for folder in ["originals", "shared"] {
            let backup = self.storage.join(folder);
            if backup.exists() {
                fs::create_dir_all(&aside).map_err(|e| Error::io(&aside, e))?;
                fs::rename(&backup, aside.join(folder)).map_err(|e| Error::io(&backup, e))?;
            }
        }
        if let Ok(entries) = fs::read_dir(self.storage.join("profiles")) {
            for entry in entries.flatten() {
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                for spec in &self.specs {
                    let absent = marker(&join(&dir, &spec.storage));
                    if !absent.is_file() {
                        continue;
                    }
                    let kept = marker(&join(&aside.join("profiles").join(entry.file_name()), &spec.storage));
                    if let Some(parent) = kept.parent() {
                        fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
                    }
                    fs::rename(&absent, &kept).map_err(|e| Error::io(&absent, e))?;
                }
            }
        }
        let state = DiskState {
            live_layout: self.live_layout.clone(),
            originals_secured: false,
            live_owner: None,
            previous_save_paths: old.previous_save_paths,
            save_path_overlays: old.save_path_overlays,
            journal: None,
        };
        self.store(&state)?;
        tracing::info!(
            set_aside = %aside.display(),
            "Game settings now use the Documents folder the game reads. Firefellow set aside its earlier copies from the game folder; profile edits are kept and apply at the next profile switch or Play."
        );
        Ok(state)
    }

    /// Builds up to 0.2.19 also wrote Hearth's save folder into Starfield.ini
    /// in the game folder. Take back only that key, where it is still Hearth's
    /// value. A file a deployed mod owns waits until the mod is gone.
    fn retire_stale_save_keys(&self) -> Result<()> {
        let mut state = self.load()?;
        let live_owner = state.live_owner;
        let mut changed = false;
        for (owner_key, overlay) in &mut state.save_path_overlays {
            let Ok(owner) = owner_key.parse::<i64>() else { continue };
            let stale: Vec<String> = overlay
                .originals
                .keys()
                .filter(|key| key.split_once('/').is_some_and(|(_, storage)| !self.save_path.iter().any(|path| path == storage)))
                .cloned()
                .collect();
            for key in stale {
                let Some((prefix, storage)) = key.split_once('/') else { continue };
                let live = prefix == "live";
                let path = match self.spec(storage) {
                    Ok(spec) if live && self.owned_by_deploy(spec) => {
                        tracing::warn!(file = %spec.relative, "a deployed mod owns this game-folder INI; Hearth will remove its save folder setting later");
                        continue;
                    }
                    // Only while this overlay's profile is the one whose files are live.
                    Ok(spec) if live && (!overlay.separate || live_owner.is_none() || live_owner == Some(owner)) => Some(self.live_path(spec)),
                    Ok(spec) if !live => Some(self.stored(owner, spec)),
                    _ => None,
                };
                if let Some(path) = path
                    && let Some(current) = read_optional(&path)?
                    && ini_get(&decode_ini(&current), "General", "SLocalSavePath")
                        .is_some_and(|value| value.eq_ignore_ascii_case(&overlay.value))
                    && let Some(restored) = without_save_overlay(&current, &overlay.originals[&key], false, &overlay.value)
                    && restored != current
                {
                    replace_file(&path, &restored)?;
                }
                overlay.originals.remove(&key);
                changed = true;
            }
        }
        if changed {
            self.store(&state)?;
        }
        Ok(())
    }

    fn store(&self, state: &DiskState) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(state)?;
        replace_file(&self.state_path(), &bytes)
    }
}

struct GameCatalog {
    specs: Vec<IniSpec>,
    save_path: Vec<String>,
    default_saves: &'static str,
    local_saves: bool,
}

fn catalog(game_id: &str, xbox: bool) -> Option<GameCatalog> {
    let my = |name: &str| IniSpec {
        storage: name.to_string(),
        place: IniPlace::MyGames,
        relative: name.to_string(),
    };
    let named = |names: &[&str]| names.iter().copied().map(my).collect::<Vec<_>>();
    let game = match game_id {
        "skyrim" => GameCatalog {
            specs: named(&["Skyrim.ini", "SkyrimPrefs.ini"]),
            save_path: vec!["Skyrim.ini".into()],
            default_saves: "Saves",
            local_saves: true,
        },
        "skyrimse" => GameCatalog {
            specs: named(&["Skyrim.ini", "SkyrimPrefs.ini", "SkyrimCustom.ini"]),
            save_path: vec!["SkyrimCustom.ini".into(), "Skyrim.ini".into()],
            default_saves: "Saves",
            local_saves: true,
        },
        "skyrimvr" => GameCatalog {
            specs: named(&["SkyrimVR.ini", "SkyrimPrefs.ini", "SkyrimCustom.ini"]),
            save_path: vec!["SkyrimCustom.ini".into(), "SkyrimVR.ini".into()],
            default_saves: "Saves",
            local_saves: true,
        },
        "enderalse" => GameCatalog {
            specs: named(&["Enderal.ini", "EnderalPrefs.ini", "EnderalCustom.ini"]),
            save_path: vec!["EnderalCustom.ini".into(), "Enderal.ini".into()],
            default_saves: "Saves",
            local_saves: true,
        },
        "fallout3" => GameCatalog {
            specs: named(&["Fallout.ini", "FalloutPrefs.ini"]),
            save_path: vec!["Fallout.ini".into()],
            default_saves: "Saves",
            local_saves: true,
        },
        "falloutnv" => GameCatalog {
            specs: named(&["Fallout.ini", "FalloutPrefs.ini", "FalloutCustom.ini"]),
            save_path: vec!["FalloutCustom.ini".into(), "Fallout.ini".into()],
            default_saves: "Saves",
            local_saves: true,
        },
        "fallout4" => GameCatalog {
            specs: named(&["Fallout4.ini", "Fallout4Prefs.ini", "Fallout4Custom.ini"]),
            save_path: vec!["Fallout4Custom.ini".into(), "Fallout4.ini".into()],
            default_saves: "Saves",
            local_saves: true,
        },
        "fallout4vr" => GameCatalog {
            specs: named(&["Fallout4.ini", "Fallout4Prefs.ini", "Fallout4Custom.ini", "Fallout4VRCustom.ini"]),
            save_path: vec!["Fallout4VRCustom.ini".into(), "Fallout4Custom.ini".into(), "Fallout4.ini".into()],
            default_saves: "Saves",
            local_saves: true,
        },
        "oblivion" => GameCatalog {
            specs: named(&["Oblivion.ini"]),
            save_path: vec!["Oblivion.ini".into()],
            default_saves: "Saves",
            local_saves: true,
        },
        "starfield" => {
            let mut specs = named(&["StarfieldPrefs.ini", "StarfieldCustom.ini", "Starfield.ini"]);
            specs.push(IniSpec {
                storage: "game-root/Starfield.ini".into(),
                place: IniPlace::GameRoot,
                relative: "Starfield.ini".into(),
            });
            GameCatalog {
                specs,
                // The game-folder Starfield.ini is swapped per profile but never
                // gets the save folder: StarfieldCustom.ini in Documents wins
                // over it, and the game folder belongs to the deploy engine.
                save_path: vec!["StarfieldCustom.ini".into(), "Starfield.ini".into()],
                default_saves: "Saves",
                // The Xbox app version keeps its saves in the app's own
                // storage (`Packages\…\SystemAppData\wgs`), not in a folder
                // that `SLocalSavePath` can move.
                local_saves: !xbox,
            }
        }
        "oblivionremastered" => {
            let folder = if xbox { "WinGDK" } else { "Windows" };
            let names = ["Game.ini", "Engine.ini", "GameUserSettings.ini", "Input.ini"];
            let specs = names
                .iter()
                .map(|name| IniSpec {
                    storage: format!("Saved/Config/{folder}/{name}"),
                    place: IniPlace::MyGames,
                    relative: format!("Saved/Config/{folder}/{name}"),
                })
                .collect();
            GameCatalog { specs, save_path: Vec::new(), default_saves: "Saved/SaveGames", local_saves: false }
        }
        _ => return None,
    };
    Some(game)
}

#[derive(Clone, Copy)]
enum IniEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    SingleByte,
}

impl IniEncoding {
    fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8Bom => &[0xef, 0xbb, 0xbf],
            Self::Utf16Le => &[0xff, 0xfe],
            Self::Utf16Be => &[0xfe, 0xff],
            _ => &[],
        }
    }

    fn encode(self, text: &str) -> Vec<u8> {
        let mut bytes = self.bom().to_vec();
        match self {
            Self::Utf16Le => bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes)),
            Self::Utf16Be => bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes)),
            Self::SingleByte if text.chars().all(|ch| u8::try_from(ch).is_ok()) => {
                bytes.extend(text.chars().map(|ch| ch as u8));
            }
            Self::SingleByte => return Self::Utf16Le.encode(text),
            _ => bytes.extend_from_slice(text.as_bytes()),
        }
        bytes
    }
}

fn ini_encoding(bytes: &[u8]) -> IniEncoding {
    for encoding in [IniEncoding::Utf16Le, IniEncoding::Utf16Be] {
        if bytes.starts_with(encoding.bom()) {
            return encoding;
        }
    }
    if let Some(body) = bytes.strip_prefix(IniEncoding::Utf8Bom.bom())
        && std::str::from_utf8(body).is_ok()
    {
        return IniEncoding::Utf8Bom;
    }
    if std::str::from_utf8(bytes).is_ok() { IniEncoding::Utf8 } else { IniEncoding::SingleByte }
}

pub fn decode_ini(bytes: &[u8]) -> String {
    let encoding = ini_encoding(bytes);
    let bytes = &bytes[encoding.bom().len()..];
    match encoding {
        IniEncoding::Utf16Le | IniEncoding::Utf16Be => {
            let words = bytes.as_chunks::<2>().0.iter().copied().map(|pair| {
                match encoding {
                    IniEncoding::Utf16Le => u16::from_le_bytes(pair),
                    _ => u16::from_be_bytes(pair),
                }
            });
            char::decode_utf16(words).map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
        }
        IniEncoding::SingleByte => bytes.iter().map(|&byte| char::from(byte)).collect(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniFault {
    pub line: usize,
    pub message: String,
}

pub fn validate_ini(text: &str) -> std::result::Result<(), IniFault> {
    for (number, line) in ini_lines(text) {
        let trimmed = line.trim();
        if trimmed.is_empty() || is_comment(trimmed) {
            continue;
        }
        if trimmed.starts_with('[') {
            if section_name(trimmed).is_none() {
                return Err(IniFault { line: number, message: "section heading is not closed".into() });
            }
            continue;
        }
        if split_kv(trimmed).is_none() {
            return Err(IniFault { line: number, message: "expected key=value".into() });
        }
    }
    Ok(())
}

pub fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current = String::new();
    let mut found = None;
    for (_, line) in ini_lines(text) {
        let trimmed = line.trim();
        if let Some(name) = section_name(trimmed) {
            current = name;
            continue;
        }
        if !current.eq_ignore_ascii_case(section) {
            continue;
        }
        if let Some((name, value)) = split_kv(trimmed)
            && name.eq_ignore_ascii_case(key)
        {
            found = Some(value);
        }
    }
    found
}

/// Set or remove `key` inside `section`, leaving every other line as it was.
/// `value: None` removes the key. A missing section is appended.
pub fn ini_set(text: &str, section: &str, key: &str, value: Option<&str>) -> String {
    let text = text.trim_start_matches('\u{feff}');
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing = text.ends_with('\n') || text.is_empty();
    let mut lines: Vec<String> = text.split('\n').map(|line| line.trim_end_matches('\r').to_string()).collect();
    if text.ends_with('\n') && lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let mut section_at = None;
    let mut section_end = lines.len();
    let mut current: Option<String> = None;
    let mut hits = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if let Some(name) = section_name(line.trim()) {
            if current.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(section)) && section_at.is_some() {
                section_end = index;
            }
            current = Some(name);
            if current.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(section)) && section_at.is_none() {
                section_at = Some(index);
                section_end = lines.len();
            }
            continue;
        }
        if current.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(section))
            && let Some((name, _)) = split_kv(line.trim())
            && name.eq_ignore_ascii_case(key)
        {
            hits.push(index);
        }
    }
    if section_at.is_some() {
        match value {
            Some(value) if hits.is_empty() => lines.insert(section_end, format!("{key}={value}")),
            Some(value) => {
                lines[hits[0]] = format!("{key}={value}");
                for index in hits.iter().skip(1).rev() {
                    lines.remove(*index);
                }
            }
            None => {
                for index in hits.iter().rev() {
                    lines.remove(*index);
                }
            }
        }
    } else if let Some(value) = value {
        if lines.last().is_some_and(|line| !line.is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("[{section}]"));
        lines.push(format!("{key}={value}"));
    }
    let mut out = lines.join(nl);
    if trailing && !out.is_empty() && !out.ends_with(nl) {
        out.push_str(nl);
    }
    out
}

fn ini_lines(text: &str) -> Vec<(usize, &str)> {
    let text = text.trim_start_matches('\u{feff}');
    text.split('\n').enumerate().map(|(index, line)| (index + 1, line.trim_end_matches('\r'))).collect()
}

fn is_comment(trimmed: &str) -> bool {
    trimmed.starts_with(';') || trimmed.starts_with('#') || trimmed.starts_with("//")
}

fn section_name(trimmed: &str) -> Option<String> {
    if !trimmed.starts_with('[') {
        return None;
    }
    let end = trimmed.find(']')?;
    let suffix = trimmed[end + 1..].trim();
    if (suffix.is_empty() || is_comment(suffix)) && end > 1 {
        let name = trimmed[1..end].trim();
        if name.is_empty() { None } else { Some(name.to_string()) }
    } else {
        None
    }
}

fn split_kv(trimmed: &str) -> Option<(String, String)> {
    if is_comment(trimmed) || trimmed.starts_with('[') {
        return None;
    }
    let (key, value) = trimmed.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    Some((key.to_string(), value.trim().to_string()))
}

/// On Linux the game runs under Proton and reads Windows paths, while Hearth
/// works with the native folders behind them.
const PROTON: bool = cfg!(target_os = "linux");

fn resolve_save_path(my_games: &Path, value: &str) -> PathBuf {
    resolve_save_path_for(my_games, value, PROTON)
}

/// The native folder an `SLocalSavePath` value names. Under Proton, `Z:` is
/// the Linux root, `C:` (and a path with no drive, which Windows resolves
/// against the current drive) is the prefix's `drive_c`, and other letters
/// go through the prefix's `dosdevices` links.
fn resolve_save_path_for(my_games: &Path, value: &str, proton: bool) -> PathBuf {
    let trimmed = value.trim().trim_matches('"').trim();
    let bare = trimmed.trim_end_matches(['\\', '/']);
    if bare.is_empty() {
        return live_join(my_games, "Saves");
    }
    let bytes = bare.as_bytes();
    let drive = (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/'))
        .then(|| bytes[0].to_ascii_lowercase());
    if proton {
        if drive == Some(b'z') {
            return join(Path::new("/"), &bare[2..]);
        }
        if let Some(drive_c) = proton_drive_c(my_games) {
            match drive {
                Some(b'c') => return join(&drive_c, &bare[2..]),
                Some(letter) => {
                    let device = drive_c.with_file_name("dosdevices").join(format!("{}:", letter as char));
                    return join(&device, &bare[2..]);
                }
                // A rooted path without a drive, as older Hearth test builds wrote.
                None if bare.starts_with('\\') && !bare.starts_with("\\\\") => return join(&drive_c, bare),
                None => {}
            }
        }
    }
    let absolute = bare.starts_with("\\\\") || bare.starts_with('/') || drive.is_some();
    if absolute {
        PathBuf::from(bare)
    } else {
        live_join(my_games, bare)
    }
}

/// The prefix's `drive_c` above a folder inside it, such as the game's
/// `.../pfx/drive_c/users/steamuser/Documents/My Games/<game>`.
fn proton_drive_c(inside: &Path) -> Option<PathBuf> {
    inside
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name.eq_ignore_ascii_case("drive_c")))
        .map(Path::to_path_buf)
}

fn windows_dir(path: &Path) -> String {
    windows_dir_for(path, PROTON)
}

/// The Windows form of a native folder. Under Proton a Linux path is only
/// reachable through `Z:`, which Wine maps to `/`; without the drive letter
/// Windows would resolve it against `C:` inside the prefix instead.
fn windows_dir_for(path: &Path, proton: bool) -> String {
    let native = path.display().to_string();
    let mut text = if proton && native.starts_with('/') {
        format!("Z:{}", native.replace('/', "\\"))
    } else {
        native.replace('/', "\\")
    };
    if !text.ends_with('\\') {
        text.push('\\');
    }
    text
}

fn join(base: &Path, rel: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." || part == ".." {
            continue;
        }
        path.push(part);
    }
    path
}

/// [`join`], then match the case of existing entries on Linux.
fn live_join(base: &Path, rel: &str) -> PathBuf {
    hearth_core::paths::game_path(base, join(Path::new(""), rel))
}

fn marker(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".absent");
    path.with_file_name(name)
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

fn stamp() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{millis}-{}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
    }
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).open(path).map_err(|e| Error::io(path, e))?;
    file.write_all(bytes).map_err(|e| Error::io(path, e))?;
    file.sync_all().map_err(|e| Error::io(path, e))?;
    Ok(())
}

/// What the editor reads: a missing file, or a folder in its place, is empty.
fn editor_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    if !path.is_file() {
        return Ok(None);
    }
    fs::read(path).map(Some).map_err(|e| Error::io(path, e))
}

/// Names one file's contents as one profile's editor saw them. Revisions are
/// only compared within one run of the app, so the std hasher, whose output
/// may change between Rust releases, is enough.
fn revision_of(profile: i64, separate: bool, storage: &str, bytes: Option<&[u8]>) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    (profile, separate, storage, bytes).hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::io(path, error)),
    }
}

fn check_writable(path: &Path) -> Result<()> {
    match fs::metadata(path) {
        Ok(meta) if meta.permissions().readonly() => Err(Error::io(path, std::io::Error::new(
            std::io::ErrorKind::PermissionDenied, "the INI file is read-only",
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::io(path, error)),
    }
}

fn edit_save_key(original: Option<&[u8]>, creatable: bool, value: Option<&str>) -> Option<Vec<u8>> {
    if original.is_none() && (!creatable || value.is_none()) {
        return None;
    }
    let bytes = original.unwrap_or_default();
    let text = ini_set(&decode_ini(bytes), "General", "SLocalSavePath", value);
    Some(ini_encoding(bytes).encode(&text))
}

fn without_save_overlay(
    current: &[u8],
    original: &Option<Vec<u8>>,
    creatable: bool,
    value: &str,
) -> Option<Vec<u8>> {
    if original.as_deref() == Some(current)
        || edit_save_key(original.as_deref(), creatable, Some(value)).as_deref() == Some(current)
    {
        return original.clone();
    }
    let old_value = original.as_deref().and_then(|bytes| ini_get(&decode_ini(bytes), "General", "SLocalSavePath"));
    edit_save_key(Some(current), creatable, old_value.as_deref())
}

/// Sync a sibling file before renaming it over the destination. Rust's rename
/// replaces an existing file on both Unix and Windows. If interrupted before
/// the rename, the old file is still live and the journal can retry the phase.
fn replace_file(dest: &Path, bytes: &[u8]) -> Result<()> {
    recover_file(dest)?;
    if read_optional(dest)?.as_deref() == Some(bytes) {
        return Ok(());
    }
    check_writable(dest)?;
    let tmp = sibling(dest, ".hearth-tmp");
    write_bytes(&tmp, bytes)?;
    fs::rename(&tmp, dest).map_err(|source| Error::io(dest, source))
}

// Older builds used a second rename and a ready marker. Finish their pending
// replacements before writing with the single-rename scheme.
fn recover_file(dest: &Path) -> Result<()> {
    let tmp = sibling(dest, ".hearth-tmp");
    let ready = sibling(dest, ".hearth-ready");
    let prev = sibling(dest, ".hearth-prev");
    if tmp.is_file() && !ready.is_file() {
        fs::remove_file(&tmp).map_err(|e| Error::io(&tmp, e))?;
    }
    if ready.is_file() && tmp.is_file() && dest.is_file() {
        check_writable(dest)?;
        if prev.is_file() {
            fs::remove_file(&prev).map_err(|e| Error::io(&prev, e))?;
        }
        fs::rename(dest, &prev).map_err(|e| Error::io(dest, e))?;
        fs::rename(&tmp, dest).map_err(|e| Error::io(dest, e))?;
        let _ = fs::remove_file(&prev);
        let _ = fs::remove_file(&ready);
        return Ok(());
    }
    if ready.is_file() && tmp.is_file() && !dest.is_file() {
        fs::rename(&tmp, dest).map_err(|e| Error::io(dest, e))?;
        let _ = fs::remove_file(&prev);
        let _ = fs::remove_file(&ready);
        return Ok(());
    }
    if prev.is_file() && !dest.is_file() {
        fs::rename(&prev, dest).map_err(|e| Error::io(dest, e))?;
        let _ = fs::remove_file(&ready);
        return Ok(());
    }
    if prev.is_file() && dest.is_file() {
        let _ = fs::remove_file(&prev);
    }
    if ready.is_file() {
        let _ = fs::remove_file(&ready);
    }
    Ok(())
}

fn remove_file(path: &Path) -> Result<()> {
    recover_file(path)?;
    if path.exists() {
        check_writable(path)?;
        fs::remove_file(path).map_err(|e| Error::io(path, e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox() -> (tempfile::TempDir, ProfileFiles) {
        let dir = tempfile::tempdir().unwrap();
        let my = dir.path().join("docs").join("My Games").join("Skyrim Special Edition");
        fs::create_dir_all(&my).unwrap();
        fs::write(my.join("Skyrim.ini"), "[General]\r\nsTest=shared\r\n").unwrap();
        fs::write(my.join("SkyrimPrefs.ini"), "[Display]\r\niSize W=1920\r\n").unwrap();
        let files = ProfileFiles::open(
            "skyrimse",
            false,
            dir.path().join("settings"),
            my,
            dir.path().join("game"),
        )
        .unwrap();
        (dir, files)
    }

    fn live(dir: &tempfile::TempDir, name: &str) -> String {
        fs::read_to_string(dir.path().join("docs").join("My Games").join("Skyrim Special Edition").join(name)).unwrap()
    }

    /// Save the way the editor does: with the revision of a fresh read.
    fn edit(files: &ProfileFiles, profile: i64, separate: bool, storage: &str, text: &str) {
        let revision = files.read_ini(profile, separate, storage).unwrap().revision;
        files.write_ini(profile, separate, storage, &revision, text).unwrap();
    }

    #[test]
    fn the_editor_never_saves_over_a_change_made_after_it_read_the_file() {
        let (dir, files) = sandbox();
        let opened = files.read_ini(1, false, "Skyrim.ini").unwrap();
        let path = files.my_games.join("Skyrim.ini");
        fs::write(&path, "[General]\r\nsTest=from the game\r\n").unwrap();
        let error = files.write_ini(1, false, "Skyrim.ini", &opened.revision, "[General]\nsTest=edited\n").unwrap_err();
        assert!(error.to_string().starts_with("Skyrim.ini changed outside Firefellow"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "[General]\r\nsTest=from the game\r\n");

        let fresh = files.read_ini(1, false, "Skyrim.ini").unwrap();
        assert!(fresh.text.contains("from the game"));
        let saved = files.write_ini(1, false, "Skyrim.ini", &fresh.revision, "[General]\nsTest=edited\n").unwrap();
        assert!(live(&dir, "Skyrim.ini").contains("sTest=edited"));
        assert_eq!(saved, files.read_ini(1, false, "Skyrim.ini").unwrap().revision);
        // The next save needs the revision this save returned.
        assert!(files.write_ini(1, false, "Skyrim.ini", &fresh.revision, "[General]\nsTest=again\n").is_err());
        files.write_ini(1, false, "Skyrim.ini", &saved, "[General]\nsTest=again\n").unwrap();
    }

    #[test]
    fn a_revision_only_fits_the_file_and_profile_it_was_read_for() {
        let (_dir, files) = sandbox();
        files.engage(1).unwrap();
        let revision = files.read_ini(1, true, "Skyrim.ini").unwrap().revision;
        assert!(files.write_ini(1, true, "SkyrimPrefs.ini", &revision, "[Display]\n").is_err());
        assert!(files.write_ini(2, true, "Skyrim.ini", &revision, "[General]\n").is_err());
        // A file that appears after the editor found none is not overwritten either.
        let absent = files.read_ini(1, true, "SkyrimCustom.ini").unwrap();
        assert!(absent.text.is_empty());
        fs::write(files.my_games.join("SkyrimCustom.ini"), "[General]\r\nsMine=yes\r\n").unwrap();
        assert!(files.write_ini(1, true, "SkyrimCustom.ini", &absent.revision, "[General]\n").is_err());
    }

    #[test]
    fn copying_an_ini_owner_keeps_its_edits_and_uses_a_new_empty_save_folder() {
        let (dir, files) = sandbox();
        let from = dir.path().join("saves").join("1");
        let to = dir.path().join("saves").join("2");
        fs::create_dir_all(&from).unwrap();
        fs::write(from.join("First.ess"), b"fixture").unwrap();
        files.engage(1).unwrap();
        edit(&files, 1, true, "Skyrim.ini", "[General]\nsTest=first\n");
        files.set_local_saves(1, true, true, &from).unwrap();
        fs::OpenOptions::new().append(true).open(files.my_games.join("Skyrim.ini"))
            .unwrap().write_all(b"sEditedInGame=yes\n").unwrap();

        files.copy_profile(1, 2, &from, Some(&to)).unwrap();

        assert_eq!(files.owner().unwrap(), Some(1));
        assert!(live(&dir, "SkyrimCustom.ini").contains(&windows_dir(&from)));
        let copy = files.read_ini(2, true, "Skyrim.ini").unwrap().text;
        assert!(copy.contains("sTest=first") && copy.contains("sEditedInGame=yes"));
        assert!(!copy.contains("SLocalSavePath"));
        assert!(to.is_dir() && fs::read_dir(&to).unwrap().next().is_none());
        assert!(from.join("First.ess").is_file());

        files.prepare_local_saves(2, true).unwrap();
        files.engage(2).unwrap();
        files.set_local_saves(2, true, true, &to).unwrap();
        assert_eq!(files.owner().unwrap(), Some(2));
        assert!(live(&dir, "SkyrimCustom.ini").contains(&windows_dir(&to)));
    }

    #[test]
    fn removing_a_profile_clears_only_its_inis_and_save_path_state() {
        let (dir, files) = sandbox();
        let saves = dir.path().join("saves").join("1");
        fs::create_dir_all(&saves).unwrap();
        fs::write(saves.join("First.ess"), b"fixture").unwrap();
        fs::write(saves.join("First.skse"), b"co-save").unwrap();
        files.engage(2).unwrap();
        edit(&files, 2, true, "Skyrim.ini", "[General]\nsTest=second\n");
        files.engage(1).unwrap();
        files.set_local_saves(1, true, true, &saves).unwrap();
        assert!(files.remove_profile(1).is_err());

        files.prepare_local_saves(2, true).unwrap();
        files.replace_owner(1, Some(2)).unwrap();
        let mut state = files.load().unwrap();
        state.previous_save_paths.insert("1".into(), PathMem::Absent);
        files.store(&state).unwrap();
        files.remove_profile(1).unwrap();

        assert_eq!(files.owner().unwrap(), Some(2));
        assert!(live(&dir, "Skyrim.ini").contains("sTest=second"));
        assert!(!files.profile_dir(1).exists());
        assert!(!files.load().unwrap().previous_save_paths.contains_key("1"));
        assert!(!files.load().unwrap().save_path_overlays.contains_key("1"));
        assert_eq!(fs::read(saves.join("First.ess")).unwrap(), b"fixture");
        assert_eq!(fs::read(saves.join("First.skse")).unwrap(), b"co-save");
    }

    #[test]
    fn changing_the_live_folder_cannot_restore_another_folders_originals() {
        let (dir, files) = sandbox();
        files.engage(1).unwrap();
        let redirected = dir.path().join("Redirected Documents \u{5c71}");
        fs::create_dir(&redirected).unwrap();
        let ini = redirected.join("Skyrim.ini");
        let contents = b"[General]\r\nsTest=redirected\r\n";
        fs::write(&ini, contents).unwrap();
        let relocated = ProfileFiles::open("skyrimse", false, files.storage, redirected, files.game_root).unwrap();
        let result = relocated.disarm();
        assert_eq!(fs::read(ini).unwrap(), contents);
        assert!(result.is_err());
    }

    #[test]
    fn resuming_an_interrupted_seed_copies_the_remaining_shared_edits() {
        let (_dir, files) = sandbox();
        files.engage(1).unwrap();
        files.disarm().unwrap();
        let primary = files.spec("Skyrim.ini").unwrap();
        let prefs = files.spec("SkyrimPrefs.ini").unwrap();
        let edited = b"[Display]\r\niSize W=1600\r\n";
        fs::write(files.live_path(prefs), edited).unwrap();
        files.save_one(2, primary).unwrap();
        files.engage(2).unwrap();
        assert_eq!(fs::read(files.live_path(prefs)).unwrap(), edited);
        assert_eq!(fs::read(files.stored(2, prefs)).unwrap(), edited);
    }

    #[test]
    fn a_non_file_in_place_of_a_live_ini_does_not_erase_the_profile_copy() {
        let (_dir, files) = sandbox();
        files.engage(1).unwrap();
        let spec = files.spec("Skyrim.ini").unwrap();
        let live = files.live_path(spec);
        let saved = fs::read(files.stored(1, spec)).unwrap();
        fs::remove_file(&live).unwrap();
        fs::create_dir(&live).unwrap();
        assert!(files.engage(1).is_err());
        assert_eq!(fs::read(files.stored(1, spec)).unwrap(), saved);
    }

    #[test]
    fn measure_normal_profile_ini_switch() {
        let (_dir, files) = sandbox();
        let body = "; standard game settings\r\n".repeat(460);
        for spec in &files.specs {
            fs::write(files.live_path(spec), format!("[General]\r\nsProfile=one\r\n{body}")).unwrap();
        }
        files.engage(1).unwrap();
        files.engage(2).unwrap();
        for spec in &files.specs {
            edit(&files, 2, true, &spec.storage, &format!("[General]\r\nsProfile=two\r\n{body}"));
        }
        let mut switches = Vec::new();
        for profile in [1, 2].into_iter().cycle().take(30) {
            let start = std::time::Instant::now();
            files.prepare_local_saves(profile, true).unwrap();
            files.engage(profile).unwrap();
            switches.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        switches.sort_by(f64::total_cmp);
        eprintln!("INI-only switch, 30 samples, three 12 KiB INIs: median {:.2} ms, p95 {:.2} ms, max {:.2} ms",
            (switches[14] + switches[15]) / 2.0, switches[28], switches[29]);
        assert_eq!(files.owner().unwrap(), Some(2));
    }

    #[test]
    fn read_only_ini_stops_the_swap_before_another_ini_changes() {
        let (_dir, files) = sandbox();
        files.engage(1).unwrap();
        files.engage(2).unwrap();
        edit(&files, 2, true, "SkyrimPrefs.ini", "[Display]\niSize W=800\n");
        edit(&files, 2, true, "Skyrim.ini", "[General]\nsTest=two\n");
        files.engage(1).unwrap();
        let prefs = files.my_games.join("SkyrimPrefs.ini");
        let original_permissions = fs::metadata(&prefs).unwrap().permissions();
        let mut read_only = original_permissions.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&prefs, read_only).unwrap();
        let result = files.engage(2);
        fs::set_permissions(&prefs, original_permissions).unwrap();
        assert!(result.is_err());
        assert_eq!(files.owner().unwrap(), Some(1));
        assert_eq!(fs::read(files.my_games.join("Skyrim.ini")).unwrap(), b"[General]\r\nsTest=shared\r\n");
        assert!(files.load().unwrap().journal.is_none());
    }

    #[test]
    fn switching_back_preserves_a_deleted_profile_ini() {
        let (_dir, files) = sandbox();
        files.engage(1).unwrap();
        let path = files.my_games.join("Skyrim.ini");
        fs::remove_file(&path).unwrap();
        files.engage(2).unwrap();
        assert!(path.is_file());
        files.engage(1).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn resuming_restore_keeps_an_edit_made_since_save_back() {
        let (_dir, files) = sandbox();
        files.engage(1).unwrap();
        let spec = files.spec("Skyrim.ini").unwrap();
        let mut state = files.load().unwrap();
        files.save_owner(&mut state, 1, None).unwrap();
        state.journal = Some(Journal { op: "restore".into(), profile: 1, index: 0, next_profile: None });
        files.store(&state).unwrap();
        let changed = b"[General]\r\nsTest=after-crash\r\n";
        fs::write(files.live_path(spec), changed).unwrap();
        files.disarm().unwrap();
        assert_eq!(fs::read(files.live_path(spec)).unwrap(), b"[General]\r\nsTest=shared\r\n");
        let kept = fs::read_dir(files.storage.join("kept")).unwrap();
        assert!(kept.map(|entry| fs::read(entry.unwrap().path()).unwrap()).any(|bytes| bytes == changed));
    }

    #[test]
    fn local_saves_restore_each_ini_and_remove_the_created_override() {
        let (dir, files) = sandbox();
        let primary = files.my_games.join("Skyrim.ini");
        let custom = files.my_games.join("SkyrimCustom.ini");
        let original = b"[General]\r\nSLocalSavePath=SharedSaves\\\r\n";
        fs::write(&primary, original).unwrap();
        let saves = dir.path().join("Sauvegardes").join("\u{5c71}");
        files.set_local_saves(1, false, true, &saves).unwrap();
        assert!(custom.is_file());
        files.set_local_saves(1, false, false, &saves).unwrap();
        assert_eq!(fs::read(&primary).unwrap(), original);
        assert!(!custom.exists());
        let other = b"[General]\r\nSLocalSavePath=CustomSaves\\\r\n";
        fs::write(&custom, other).unwrap();
        files.set_local_saves(1, false, true, &saves).unwrap();
        files.set_local_saves(1, false, false, &saves).unwrap();
        assert_eq!(fs::read(&primary).unwrap(), original);
        assert_eq!(fs::read(&custom).unwrap(), other);
    }

    #[test]
    fn editor_accepts_ini_spacing_comments_and_bom() {
        assert!(validate_ini("\u{feff}[General] ; options\r\niSize W = 1920 ; pixels\r\nsEmpty=\r\n").is_ok());
        assert!(validate_ini("[Unclosed\nsEmpty=").is_err());
    }

    #[test]
    fn editing_an_ini_preserves_utf16_and_unrelated_unicode() {
        let (_dir, files) = sandbox();
        let path = files.my_games.join("Skyrim.ini");
        let text = "[General]\r\nsName=\u{5c71}\r\nsTest=shared\r\n";
        let utf16 = |text: &str| {
            [0xff, 0xfe].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<_>>()
        };
        fs::write(&path, utf16(text)).unwrap();
        let edited = files.read_ini(1, false, "Skyrim.ini").unwrap().text.replace("shared", "edited");
        assert_eq!(edited, text.replace("shared", "edited"));
        edit(&files, 1, false, "Skyrim.ini", &edited);
        assert_eq!(fs::read(path).unwrap(), utf16(&edited));
    }

    #[test]
    fn separate_settings_round_trip_restores_the_originals() {
        let (dir, files) = sandbox();
        files.engage(1).unwrap();
        let backup = fs::read(dir.path().join("settings").join("originals").join("Skyrim.ini")).unwrap();
        assert_eq!(backup, b"[General]\r\nsTest=shared\r\n");
        assert_eq!(files.owner().unwrap(), Some(1));

        edit(&files, 1, true, "Skyrim.ini", "[General]\r\nsTest=alpha\r\n");
        files.engage(1).unwrap();
        let stored = dir.path().join("settings").join("profiles").join("1").join("Skyrim.ini");
        assert_eq!(fs::read_to_string(&stored).unwrap(), "[General]\r\nsTest=alpha\r\n");

        files.engage(2).unwrap();
        assert!(live(&dir, "Skyrim.ini").contains("sTest=shared"), "profile 2 is seeded from the backup");
        assert_eq!(fs::read_to_string(&stored).unwrap(), "[General]\r\nsTest=alpha\r\n");

        files.engage(1).unwrap();
        assert!(live(&dir, "Skyrim.ini").contains("sTest=alpha"));
        files.disarm().unwrap();
        assert!(live(&dir, "Skyrim.ini").contains("sTest=shared"));
        assert_eq!(fs::read_to_string(&stored).unwrap(), "[General]\r\nsTest=alpha\r\n");
        assert_eq!(files.owner().unwrap(), None);
    }

    #[test]
    fn edits_made_while_off_come_back_when_separate_settings_turn_off() {
        let (dir, files) = sandbox();
        files.engage(1).unwrap();
        files.disarm().unwrap();
        let ini = dir.path().join("docs").join("My Games").join("Skyrim Special Edition").join("Skyrim.ini");
        fs::write(&ini, "[General]\r\nsTest=tweaked\r\n").unwrap();
        files.engage(1).unwrap();
        assert!(live(&dir, "Skyrim.ini").contains("sTest=shared"), "profile 1 keeps its own copy");

        files.disarm().unwrap();
        assert!(live(&dir, "Skyrim.ini").contains("sTest=tweaked"));
        let backup = fs::read(dir.path().join("settings").join("originals").join("Skyrim.ini")).unwrap();
        assert_eq!(backup, b"[General]\r\nsTest=shared\r\n", "the first-enable backup never changes");
        // The edit is in the shared copy, so nothing piles up in kept/ on each switch.
        files.engage(1).unwrap();
        files.disarm().unwrap();
        assert!(!dir.path().join("settings").join("kept").exists());
    }

    #[test]
    fn a_profile_seeded_while_another_owns_the_files_gets_the_latest_shared_settings() {
        let (dir, files) = sandbox();
        files.engage(1).unwrap();
        files.disarm().unwrap();
        let ini = dir.path().join("docs").join("My Games").join("Skyrim Special Edition").join("Skyrim.ini");
        fs::write(&ini, "[General]\r\nsTest=tweaked\r\n").unwrap();
        files.engage(1).unwrap();
        files.engage(2).unwrap();
        assert_eq!(files.owner().unwrap(), Some(2));
        assert!(live(&dir, "Skyrim.ini").contains("sTest=tweaked"));
    }

    #[test]
    fn a_shared_save_folder_set_while_off_survives_a_separate_settings_round_trip() {
        let (dir, files) = sandbox();
        let saves = dir.path().join("saves").join("1");
        let ini = files.my_games.join("Skyrim.ini");
        let round_trip = || {
            // The order apply_profile_files uses: on with local saves, then off.
            files.prepare_local_saves(1, true).unwrap();
            files.engage(1).unwrap();
            files.set_local_saves(1, true, true, &saves).unwrap();
            files.prepare_local_saves(1, false).unwrap();
            files.disarm().unwrap();
        };
        round_trip();
        let shared = b"[General]\r\nSLocalSavePath=SharedCustomSave\\\r\n";
        fs::write(&ini, shared).unwrap();
        round_trip();
        assert_eq!(fs::read(&ini).unwrap(), shared);
        assert!(!files.my_games.join("SkyrimCustom.ini").exists());
    }

    #[test]
    fn journal_resumes_a_half_finished_install() {
        let (dir, files) = sandbox();
        files.engage(1).unwrap();
        edit(&files, 1, true, "Skyrim.ini", "[General]\r\nsTest=alpha\r\n");
        edit(&files, 1, true, "SkyrimPrefs.ini", "[Display]\r\niSize W=800\r\n");
        files.engage(1).unwrap();

        let p2 = dir.path().join("settings").join("profiles").join("2");
        fs::create_dir_all(&p2).unwrap();
        fs::write(p2.join("Skyrim.ini"), "[General]\r\nsTest=beta\r\n").unwrap();
        fs::write(p2.join("SkyrimPrefs.ini"), "[Display]\r\niSize W=1024\r\n").unwrap();
        // File 0 of profile 2 is already live. File 1 is still profile 1. The journal
        // says the install of profile 2 still has to do index 1.
        fs::write(
            dir.path().join("docs").join("My Games").join("Skyrim Special Edition").join("Skyrim.ini"),
            "[General]\r\nsTest=beta\r\n",
        )
        .unwrap();
        let state = DiskState {
            live_layout: files.live_layout.clone(),
            originals_secured: true,
            live_owner: Some(1),
            previous_save_paths: BTreeMap::new(),
            save_path_overlays: BTreeMap::new(),
            journal: Some(Journal { op: "install".into(), profile: 2, index: 1, next_profile: None }),
        };
        fs::write(dir.path().join("settings").join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();

        files.engage(2).unwrap();
        assert!(live(&dir, "SkyrimPrefs.ini").contains("1024"));
        assert!(live(&dir, "Skyrim.ini").contains("sTest=beta"));
        let p1 = fs::read_to_string(dir.path().join("settings").join("profiles").join("1").join("Skyrim.ini")).unwrap();
        assert!(p1.contains("sTest=alpha"), "resuming must not save the mixed live files over profile 1");
        assert_eq!(files.owner().unwrap(), Some(2));
    }

    #[test]
    fn atomic_replace_recovers_each_crash_window() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("Skyrim.ini");
        fs::write(&dest, b"live").unwrap();

        let tmp = sibling(&dest, ".hearth-tmp");
        fs::write(&tmp, b"partial").unwrap();
        recover_file(&dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"live");
        assert!(!tmp.exists());

        fs::write(&tmp, b"new").unwrap();
        fs::write(sibling(&dest, ".hearth-ready"), b"ready").unwrap();
        recover_file(&dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new");
        assert!(!tmp.exists());
        assert!(!sibling(&dest, ".hearth-prev").exists());

        fs::remove_file(&dest).unwrap();
        fs::write(&tmp, b"finished").unwrap();
        fs::write(sibling(&dest, ".hearth-ready"), b"ready").unwrap();
        fs::write(sibling(&dest, ".hearth-prev"), b"old").unwrap();
        recover_file(&dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"finished");

        fs::remove_file(&dest).unwrap();
        fs::write(sibling(&dest, ".hearth-prev"), b"rolled-back").unwrap();
        recover_file(&dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"rolled-back");

        fs::write(sibling(&dest, ".hearth-prev"), b"stale").unwrap();
        recover_file(&dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"rolled-back");
        assert!(!sibling(&dest, ".hearth-prev").exists());
    }

    #[test]
    fn local_save_path_is_written_and_restored() {
        let (dir, files) = sandbox();
        files.engage(1).unwrap();
        let saves = dir.path().join("saves").join("1");
        files.set_local_saves(1, true, true, &saves).unwrap();
        let custom = live(&dir, "SkyrimCustom.ini");
        let value = ini_get(&custom, "General", "SLocalSavePath").unwrap();
        assert!(value.ends_with('\\'), "{value}");
        assert!(value.contains("saves"));
        assert!(live(&dir, "Skyrim.ini").contains("sTest=shared"));
        assert!(ini_get(&live(&dir, "Skyrim.ini"), "General", "SLocalSavePath").is_some());
        files.set_local_saves(1, true, false, &saves).unwrap();
        assert!(!files.my_games.join("SkyrimCustom.ini").exists());
        assert!(ini_get(&live(&dir, "Skyrim.ini"), "General", "SLocalSavePath").is_none());
        assert!(live(&dir, "Skyrim.ini").contains("sTest=shared"));
    }

    #[test]
    fn hiding_a_local_save_keeps_what_the_profile_had_before() {
        let (dir, files) = sandbox();
        let saves = dir.path().join("saves").join("1");
        files.set_local_saves(1, false, true, &saves).unwrap();
        files.hide_local_save(1).unwrap();
        let custom = dir.path().join("docs").join("My Games").join("Skyrim Special Edition").join("SkyrimCustom.ini");
        assert!(!custom.exists());
        let stolen = ini_set("", "General", "SLocalSavePath", Some(r"D:\Stolen\"));
        fs::write(&custom, stolen).unwrap();
        // Memory still says the key was absent, so turning the folder back on
        // must not adopt the path someone else wrote in between.
        files.set_local_saves(1, false, true, &saves).unwrap();
        files.set_local_saves(1, false, false, &saves).unwrap();
        let text = fs::read_to_string(&custom).unwrap_or_default();
        assert!(ini_get(&text, "General", "SLocalSavePath").is_none(), "{text}");
        assert!(!text.contains("Stolen"), "{text}");
    }

    #[test]
    fn ini_edit_preserves_the_rest_of_the_file() {
        let text = "[General]\r\nsTest=shared\r\n[Display]\r\niSize W=1920\r\n";
        let updated = ini_set(text, "General", "SLocalSavePath", Some(r"D:\Saves\"));
        assert!(updated.contains("sTest=shared"));
        assert!(updated.contains("iSize W=1920"));
        assert_eq!(ini_get(&updated, "General", "SLocalSavePath").as_deref(), Some(r"D:\Saves\"));
        assert!(updated.contains("\r\n"));
        let removed = ini_set(&updated, "General", "slocalsavepath", None);
        assert!(ini_get(&removed, "General", "SLocalSavePath").is_none());
        assert!(removed.contains("sTest=shared"));
        assert!(validate_ini(&removed).is_ok());
        assert_eq!(validate_ini("nope\n").unwrap_err().line, 1);
        assert!(validate_ini("; comment\n# also\n// too\n[General]\nk=v=1\n\n").is_ok());
    }

    #[test]
    fn store_folders_change_the_directory_not_the_file_names() {
        assert!(manages_inis("skyrimse"));
        assert!(manages_local_saves("fallout4", false));
        assert!(manages_local_saves("fallout4", true), "Fallout 4 from the Xbox app keeps saves in My Games");
        assert!(!manages_local_saves("oblivionremastered", false));
        assert!(manages_local_saves("starfield", false));
        assert!(!manages_local_saves("starfield", true));
        assert!(manages_inis("oblivionremastered"));
        assert!(!manages_inis("cyberpunk2077"));
        let xbox = ProfileFiles::open("oblivionremastered", true, PathBuf::from("s"), PathBuf::from("m"), PathBuf::from("g")).unwrap();
        assert!(xbox.listings().iter().any(|f| f.storage.contains("WinGDK")));
        let steam = ProfileFiles::open("oblivionremastered", false, PathBuf::from("s"), PathBuf::from("m"), PathBuf::from("g")).unwrap();
        assert!(steam.listings().iter().any(|f| f.storage.contains("Windows")));
        let starfield = ProfileFiles::open("starfield", false, PathBuf::from("s"), PathBuf::from("m"), PathBuf::from("g")).unwrap();
        assert!(starfield.listings().iter().any(|f| f.storage == "game-root/Starfield.ini"));
    }

    const OBR_ENGINE: &str = "Saved/Config/Windows/Engine.ini";
    const OBR_USER: &str = "Saved/Config/Windows/GameUserSettings.ini";

    fn obr_sandbox(dir: &tempfile::TempDir) -> (PathBuf, PathBuf, ProfileFiles) {
        let docs = dir.path().join("docs").join("My Games").join("Oblivion Remastered");
        let install = dir.path().join("game").join("Oblivion Remastered");
        fs::create_dir_all(docs.join("Saved/Config/Windows")).unwrap();
        fs::create_dir_all(&install).unwrap();
        fs::write(docs.join(OBR_ENGINE), "[Core.System]\r\nreal=engine\r\n").unwrap();
        fs::write(docs.join(OBR_USER), "[ScalabilityGroups]\r\nsg.ShadowQuality=3\r\n").unwrap();
        let files = ProfileFiles::open("oblivionremastered", false, dir.path().join("settings"), docs.clone(), install.clone()).unwrap();
        (docs, install, files)
    }

    #[test]
    fn oblivion_remastered_settings_and_saves_live_under_documents_saved() {
        let dir = tempfile::tempdir().unwrap();
        let (docs, install, files) = obr_sandbox(&dir);
        assert!(files.read_ini(1, false, OBR_ENGINE).unwrap().text.contains("real=engine"));
        assert_eq!(files.saves_directory(1, false, None), docs.join("Saved").join("SaveGames"));
        files.engage(1).unwrap();
        edit(&files, 1, true, OBR_ENGINE, "[Core.System]\nprofile=one\n");
        assert!(fs::read_to_string(docs.join(OBR_ENGINE)).unwrap().contains("profile=one"));
        assert!(!install.join("Saved").exists(), "nothing is written into the install");
        let xbox = ProfileFiles::open("oblivionremastered", true, dir.path().join("x"), docs.clone(), install).unwrap();
        assert_eq!(xbox.live_path(xbox.spec("Saved/Config/WinGDK/Engine.ini").unwrap()), docs.join("Saved/Config/WinGDK/Engine.ini"));
    }

    #[test]
    fn oblivion_remastered_state_from_the_install_folder_is_migrated_not_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (docs, install, files) = obr_sandbox(&dir);
        // What 0.2.19 left behind: the layout of <install>/Saved, a backup of
        // that empty folder, and profile copies seeded from it.
        let stray = install.join(OBR_ENGINE);
        fs::create_dir_all(stray.parent().unwrap()).unwrap();
        fs::write(&stray, "[Core.System]\r\nedited=in-hearth\r\n").unwrap();
        let storage = dir.path().join("settings");
        for spec in &files.specs {
            write_bytes(&marker(&join(&storage.join("originals"), &spec.storage)), b"absent").unwrap();
            write_bytes(&marker(&join(&storage.join("profiles/2"), &spec.storage)), b"absent").unwrap();
            if spec.storage != OBR_ENGINE {
                write_bytes(&marker(&join(&storage.join("profiles/1"), &spec.storage)), b"absent").unwrap();
            }
        }
        fs::write(join(&storage.join("profiles/1"), OBR_ENGINE), "[Core.System]\r\nedited=in-hearth\r\n").unwrap();
        let old = DiskState {
            live_layout: files.specs.iter().map(|spec| crate::util::path_key(&join(&install, &spec.relative))).collect(),
            originals_secured: true,
            live_owner: Some(1),
            ..DiskState::default()
        };
        fs::write(storage.join("state.json"), serde_json::to_vec(&old).unwrap()).unwrap();
        let real_user = fs::read(docs.join(OBR_USER)).unwrap();
        let real_engine = fs::read(docs.join(OBR_ENGINE)).unwrap();

        files.engage(1).unwrap();
        assert_eq!(files.owner().unwrap(), Some(1));
        assert_eq!(fs::read(docs.join(OBR_USER)).unwrap(), real_user, "an absent install file must not delete the real one");
        assert!(fs::read_to_string(docs.join(OBR_ENGINE)).unwrap().contains("edited=in-hearth"), "the profile's own edit applies");
        assert_eq!(fs::read(&stray).unwrap(), b"[Core.System]\r\nedited=in-hearth\r\n", "the install folder is left alone");
        let set_aside = fs::read_dir(&storage).unwrap().flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with("install-folder-layout-"));
        assert!(set_aside, "the old backup is kept, not deleted");

        files.engage(2).unwrap();
        assert_eq!(fs::read(docs.join(OBR_ENGINE)).unwrap(), real_engine, "another profile starts from the real files");
        files.disarm().unwrap();
        assert_eq!(fs::read(docs.join(OBR_ENGINE)).unwrap(), real_engine);
        assert_eq!(fs::read(docs.join(OBR_USER)).unwrap(), real_user);

        // A layout that is neither the current nor the old one is still refused.
        let moved = ProfileFiles::open("oblivionremastered", false, storage, dir.path().join("elsewhere"), install).unwrap();
        assert!(moved.engage(1).is_err());
    }

    fn starfield_sandbox(dir: &tempfile::TempDir) -> (PathBuf, PathBuf) {
        let docs = dir.path().join("docs").join("My Games").join("Starfield");
        let install = dir.path().join("game").join("Starfield");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&install).unwrap();
        fs::write(docs.join("StarfieldPrefs.ini"), "[Display]\r\niSize W=1920\r\n").unwrap();
        fs::write(install.join("Starfield.ini"), "[General]\r\nsLanguage=en\r\n").unwrap();
        (docs, install)
    }

    fn starfield(dir: &tempfile::TempDir, docs: &Path, install: &Path) -> ProfileFiles {
        ProfileFiles::open("starfield", false, dir.path().join("settings"), docs.to_path_buf(), install.to_path_buf()).unwrap()
    }

    #[test]
    fn starfield_local_saves_leave_the_game_folder_ini_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (docs, install) = starfield_sandbox(&dir);
        let files = starfield(&dir, &docs, &install);
        let saves = dir.path().join("saves").join("1");
        files.set_local_saves(1, false, true, &saves).unwrap();
        assert_eq!(fs::read(install.join("Starfield.ini")).unwrap(), b"[General]\r\nsLanguage=en\r\n");
        let custom = fs::read_to_string(docs.join("StarfieldCustom.ini")).unwrap();
        assert_eq!(ini_get(&custom, "General", "SLocalSavePath"), Some(windows_dir(&saves)));
        files.set_local_saves(1, false, false, &saves).unwrap();
        assert!(!docs.join("StarfieldCustom.ini").exists());
    }

    #[test]
    fn starfield_from_the_xbox_app_takes_back_a_save_folder_an_earlier_build_set() {
        let dir = tempfile::tempdir().unwrap();
        let (docs, install) = starfield_sandbox(&dir);
        let saves = dir.path().join("saves").join("1");
        // Earlier builds offered the toggle for every Starfield install.
        starfield(&dir, &docs, &install).set_local_saves(1, false, true, &saves).unwrap();
        assert!(docs.join("StarfieldCustom.ini").is_file());

        let xbox = ProfileFiles::open("starfield", true, dir.path().join("settings"), docs.clone(), install.clone()).unwrap();
        assert!(!xbox.allows_local_saves());
        assert!(xbox.set_local_saves(1, false, true, &saves).is_err());
        xbox.prepare_local_saves(1, false).unwrap();
        assert!(!docs.join("StarfieldCustom.ini").exists(), "Hearth removes the override file it created");
        assert!(xbox.load().unwrap().save_path_overlays.is_empty());
        assert_eq!(fs::read(install.join("Starfield.ini")).unwrap(), b"[General]\r\nsLanguage=en\r\n");
    }

    #[test]
    fn starfield_takes_back_the_save_folder_an_older_build_wrote_into_the_game_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (docs, install) = starfield_sandbox(&dir);
        let files = starfield(&dir, &docs, &install);
        let saves = dir.path().join("saves").join("1");
        let value = windows_dir(&saves);
        let original = fs::read(install.join("Starfield.ini")).unwrap();
        // 0.2.19 wrote the key into both files and recorded both originals.
        let mut originals = BTreeMap::new();
        originals.insert("live/StarfieldCustom.ini".to_string(), None);
        originals.insert("live/Starfield.ini".to_string(), None);
        originals.insert("live/game-root/Starfield.ini".to_string(), Some(original.clone()));
        let mut state = files.load().unwrap();
        state.save_path_overlays.insert("1".into(), SavePathOverlay { separate: false, value: value.clone(), originals });
        files.store(&state).unwrap();
        files.write_save_key(1, false, Some(&value)).unwrap();
        let with_key = edit_save_key(Some(&original), false, Some(&value)).unwrap();
        fs::write(install.join("Starfield.ini"), &with_key).unwrap();

        files.prepare_local_saves(1, false).unwrap();
        assert_eq!(fs::read(install.join("Starfield.ini")).unwrap(), original);
        let custom = fs::read_to_string(docs.join("StarfieldCustom.ini")).unwrap();
        assert_eq!(ini_get(&custom, "General", "SLocalSavePath"), Some(value.clone()), "the Documents override stays on");
        assert!(!files.load().unwrap().save_path_overlays["1"].originals.contains_key("live/game-root/Starfield.ini"));
        files.set_local_saves(1, false, false, &saves).unwrap();
        assert!(!docs.join("StarfieldCustom.ini").exists());

        // A value the player set since then is theirs.
        let mut state = files.load().unwrap();
        let mut originals = BTreeMap::new();
        originals.insert("live/game-root/Starfield.ini".to_string(), Some(original.clone()));
        state.save_path_overlays.insert("1".into(), SavePathOverlay { separate: false, value, originals });
        files.store(&state).unwrap();
        let theirs = edit_save_key(Some(&original), false, Some(r"D:\Mine\")).unwrap();
        fs::write(install.join("Starfield.ini"), &theirs).unwrap();
        files.prepare_local_saves(1, false).unwrap();
        assert_eq!(fs::read(install.join("Starfield.ini")).unwrap(), theirs);
    }

    #[test]
    fn a_game_folder_ini_owned_by_a_deployed_mod_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (docs, install) = starfield_sandbox(&dir);
        let files = starfield(&dir, &docs, &install)
            .with_deploy_owner(|relative| relative == Path::new("Starfield.ini"));
        let deployed = fs::read(install.join("Starfield.ini")).unwrap();
        let revision = files.read_ini(1, false, "game-root/Starfield.ini").unwrap().revision;
        let error = files.write_ini(1, false, "game-root/Starfield.ini", &revision, "[General]\nsLanguage=fr\n").unwrap_err();
        assert!(error.to_string().contains("belongs to a deployed mod"), "{error}");
        assert_eq!(fs::read(install.join("Starfield.ini")).unwrap(), deployed);
        edit(&files, 1, false, "StarfieldPrefs.ini", "[Display]\niSize W=800\n");

        // Swapping in a profile whose copy matches the mod's file is fine.
        files.engage(1).unwrap();
        write_bytes(&files.stored(2, files.spec("game-root/Starfield.ini").unwrap()), b"[General]\r\nsLanguage=de\r\n").unwrap();
        assert!(files.engage(2).is_err());
        assert_eq!(files.owner().unwrap(), Some(1));
        assert_eq!(fs::read(install.join("Starfield.ini")).unwrap(), deployed);
        assert!(files.load().unwrap().journal.is_none());
    }

    #[test]
    fn the_game_folder_copy_of_starfield_ini_has_its_own_name() {
        let starfield = ProfileFiles::open("starfield", false, PathBuf::from("s"), PathBuf::from("m"), PathBuf::from("g")).unwrap();
        let names: Vec<_> = starfield.listings().into_iter().map(|file| file.name).collect();
        assert!(names.contains(&"Starfield.ini".to_string()));
        assert!(names.contains(&"Starfield.ini (game folder)".to_string()));
    }

    #[test]
    fn an_existing_ini_in_another_case_is_used_not_shadowed() {
        let (dir, files) = sandbox();
        let lower = files.my_games.join("skyrimcustom.ini");
        fs::write(&lower, "[General]\r\nSLocalSavePath=Elsewhere\\\r\n").unwrap();
        fs::create_dir(files.my_games.join("elsewhere")).unwrap();
        let expected = files.my_games.join(if cfg!(target_os = "linux") { "elsewhere" } else { "Elsewhere" });
        assert_eq!(files.saves_directory(1, false, None), expected);

        let saves = dir.path().join("saves").join("1");
        files.set_local_saves(1, false, true, &saves).unwrap();
        let customs: Vec<_> = fs::read_dir(&files.my_games).unwrap().flatten()
            .filter(|entry| entry.file_name().to_string_lossy().eq_ignore_ascii_case("SkyrimCustom.ini"))
            .collect();
        assert_eq!(customs.len(), 1, "no second, differently cased file");
        let text = fs::read_to_string(&lower).unwrap();
        assert_eq!(ini_get(&text, "General", "SLocalSavePath"), Some(windows_dir(&saves)));
    }

    #[test]
    fn the_default_saves_folder_keeps_its_case_on_disk() {
        let (_dir, files) = sandbox();
        fs::create_dir(files.my_games.join("saves")).unwrap();
        let expected = files.my_games.join(if cfg!(target_os = "linux") { "saves" } else { "Saves" });
        assert_eq!(files.saves_directory(1, false, None), expected);
    }

    #[test]
    fn invalid_utf8_inis_are_still_readable() {
        let text = decode_ini(&[0xEF, 0xBB, 0xBF, b'[', b'G', b']', b'\n', b'a', b'=', 0xE9]);
        assert!(text.contains("a="));
        assert!(text.contains('é'));
    }

    #[test]
    fn relative_and_absolute_save_paths() {
        let root = Path::new(r"C:\Docs\My Games\Skyrim Special Edition");
        let relative = resolve_save_path(root, r"Saves\Alpha\");
        assert!(relative.ends_with("Alpha"));
        let absolute = resolve_save_path(root, r"D:\Other\");
        assert_eq!(absolute, PathBuf::from(r"D:\Other"));
    }

    #[test]
    fn proton_save_paths_round_trip_to_the_folder_hearth_lists() {
        let prefix = Path::new("/home/casey/.steam/steam/steamapps/compatdata/489830/pfx");
        let my_games = prefix.join("drive_c/users/steamuser/Documents/My Games/Skyrim Special Edition");
        let local = Path::new("/home/casey/.local/share/Hearth/saves/skyrimse/3");

        // Written for the game: a Z: path Wine maps back to the Linux folder.
        let written = windows_dir_for(local, true);
        assert_eq!(written, r"Z:\home\casey\.local\share\Hearth\saves\skyrimse\3\");
        assert_eq!(resolve_save_path_for(&my_games, &written, true), local);

        let drive_c = prefix.join("drive_c");
        assert_eq!(
            resolve_save_path_for(&my_games, r"C:\Saves\Alpha\", true),
            drive_c.join("Saves").join("Alpha")
        );
        // Older test builds wrote a rooted path with no drive; Windows reads it on C:.
        assert_eq!(
            resolve_save_path_for(&my_games, r"\home\casey\saves\", true),
            drive_c.join("home").join("casey").join("saves")
        );
        assert_eq!(
            resolve_save_path_for(&my_games, r"D:\Games\Saves\", true),
            prefix.join("dosdevices").join("d:").join("Games").join("Saves")
        );
        // Relative values stay under the game's My Games folder.
        assert_eq!(resolve_save_path_for(&my_games, r"Saves\Beta\", true), my_games.join("Saves").join("Beta"));

        // Windows keeps its paths as they are.
        assert_eq!(windows_dir_for(Path::new(r"D:\Hearth\saves\3"), false), r"D:\Hearth\saves\3\");
        assert_eq!(resolve_save_path_for(Path::new(r"C:\Docs\My Games\Skyrim"), r"D:\Other\", false), PathBuf::from(r"D:\Other"));
    }
}
