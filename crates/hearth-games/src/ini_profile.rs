//! Per-profile game INI files.
//!
//! Mod Organizer 2 keeps a profile's INIs authoritative and lets USVFS redirect
//! `Documents\My Games\…` at the game. Vortex stores a per-profile fragment and
//! merges it into the live INI. Hearth has no virtual filesystem, so it swaps
//! copies on disk: the first enable backs up the shared files, switching
//! profiles copies one profile's set in, and turning the feature off puts the
//! backup back. Every write is a temp file plus a rename, with a journal so a
//! crash between files resumes instead of mixing two profiles.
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

pub struct ProfileFiles {
    storage: PathBuf,
    my_games: PathBuf,
    game_root: PathBuf,
    specs: Vec<IniSpec>,
    /// Files that receive `SLocalSavePath`, highest priority first.
    save_path: Vec<String>,
    default_saves: &'static str,
    local_saves: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct DiskState {
    #[serde(default)]
    originals_secured: bool,
    #[serde(default)]
    live_owner: Option<i64>,
    #[serde(default)]
    previous_save_paths: BTreeMap<String, PathMem>,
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

pub fn manages_local_saves(game_id: &str) -> bool {
    catalog(game_id, false).is_some_and(|game| game.local_saves)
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
        Some(Self {
            storage,
            my_games,
            game_root,
            specs: game.specs,
            save_path: game.save_path,
            default_saves: game.default_saves,
            local_saves: game.local_saves,
        })
    }

    pub fn listings(&self) -> Vec<IniListing> {
        self.specs
            .iter()
            .map(|spec| IniListing {
                name: spec.storage.rsplit(['/', '\\']).next().unwrap_or(&spec.storage).to_string(),
                storage: spec.storage.clone(),
            })
            .collect()
    }

    pub fn allows_local_saves(&self) -> bool {
        self.local_saves
    }

    pub fn owner(&self) -> Result<Option<i64>> {
        Ok(self.load()?.live_owner)
    }

    /// Turn separate settings on: back up the shared files once, seed this
    /// profile, and make its copies the live files.
    pub fn engage(&self, profile: i64) -> Result<()> {
        self.recover_atomics()?;
        self.resume()?;
        self.ensure_originals()?;
        self.seed(profile)?;
        self.activate(profile)
    }

    /// Turn separate settings off for whoever currently owns the live files.
    /// The shared originals are restored. Profile copies are kept.
    pub fn disarm(&self) -> Result<()> {
        self.recover_atomics()?;
        self.resume()?;
        let state = self.load()?;
        if let Some(owner) = state.live_owner {
            let mut state = self.load()?;
            self.save_owner(&mut state, owner, None)?;
            let mut state = self.load()?;
            self.restore_from(&mut state, 0)?;
        }
        Ok(())
    }

    pub fn read_ini(&self, profile: i64, separate: bool, storage: &str) -> Result<String> {
        self.recover_atomics()?;
        self.resume()?;
        let spec = self.spec(storage)?;
        let state = self.load()?;
        let path = if !separate || state.live_owner == Some(profile) {
            self.live_path(spec)
        } else {
            self.stored(profile, spec)
        };
        if !path.is_file() {
            return Ok(String::new());
        }
        let bytes = fs::read(&path).map_err(|e| Error::io(&path, e))?;
        Ok(decode_ini(&bytes))
    }

    pub fn write_ini(&self, profile: i64, separate: bool, storage: &str, text: &str) -> Result<()> {
        validate_ini(text).map_err(|e| Error::Other(format!("line {}: {}", e.line, e.message)))?;
        self.recover_atomics()?;
        self.resume()?;
        let spec = self.spec(storage)?.clone();
        let state = self.load()?;
        let bytes = text.as_bytes();
        if separate {
            let dest = self.stored(profile, &spec);
            replace_file(&dest, bytes)?;
            let _ = fs::remove_file(marker(&dest));
        }
        if !separate || state.live_owner == Some(profile) || state.live_owner.is_none() {
            replace_file(&self.live_path(&spec), bytes)?;
        }
        Ok(())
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
            if let std::collections::btree_map::Entry::Vacant(entry) = state.previous_save_paths.entry(key) {
                entry.insert(self.current_save_path(profile, separate)?);
                self.store(&state)?;
            }
            let value = windows_dir(absolute);
            self.write_save_key(profile, separate, Some(&value))?;
        } else if let Some(previous) = state.previous_save_paths.remove(&key) {
            self.store(&state)?;
            let value = match previous {
                PathMem::Absent => None,
                PathMem::Value { text } => Some(text),
            };
            self.write_save_key(profile, separate, value.as_deref())?;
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
        join(&self.my_games, self.default_saves)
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
        for (index, spec) in self.specs.iter().enumerate().skip(start) {
            state.journal = Some(Journal { op: "secure".into(), profile: 0, index, next_profile: None });
            self.store(state)?;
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
        let live = self.live_path(spec);
        if live.is_file() {
            let bytes = fs::read(&live).map_err(|e| Error::io(&live, e))?;
            replace_file(&dest, &bytes)
        } else {
            write_bytes(&marker(&dest), b"absent")
        }
    }

    fn seed(&self, profile: i64) -> Result<()> {
        if self.profile_has_copy(profile) {
            return Ok(());
        }
        let state = self.load()?;
        let from_originals = state.live_owner.is_some_and(|owner| owner != profile);
        for spec in &self.specs {
            let dest = self.stored(profile, spec);
            if from_originals {
                let orig = self.original(spec);
                if orig.is_file() {
                    let bytes = fs::read(&orig).map_err(|e| Error::io(&orig, e))?;
                    replace_file(&dest, &bytes)?;
                } else {
                    write_bytes(&marker(&dest), b"absent")?;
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
        for (index, spec) in self.specs.iter().enumerate().skip(start) {
            state.journal = Some(Journal {
                op: "save".into(),
                profile,
                index,
                next_profile: next,
            });
            self.store(state)?;
            self.save_one(profile, spec)?;
        }
        Ok(())
    }

    fn save_one(&self, profile: i64, spec: &IniSpec) -> Result<()> {
        let dest = self.stored(profile, spec);
        let live = self.live_path(spec);
        if live.is_file() {
            let bytes = fs::read(&live).map_err(|e| Error::io(&live, e))?;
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
        for (index, spec) in self.specs.iter().enumerate().skip(start) {
            state.journal = Some(Journal { op: "install".into(), profile, index, next_profile: None });
            self.store(state)?;
            self.install_one(profile, spec)?;
        }
        state.live_owner = Some(profile);
        state.journal = None;
        self.store(state)
    }

    fn install_one(&self, profile: i64, spec: &IniSpec) -> Result<()> {
        let stored = self.stored(profile, spec);
        let live = self.live_path(spec);
        if stored.is_file() {
            let bytes = fs::read(&stored).map_err(|e| Error::io(&stored, e))?;
            self.keep_divergent(spec, Some(&bytes))?;
            replace_file(&live, &bytes)
        } else if self.original(spec).is_file() {
            let orig = self.original(spec);
            let bytes = fs::read(&orig).map_err(|e| Error::io(&orig, e))?;
            self.keep_divergent(spec, Some(&bytes))?;
            replace_file(&live, &bytes)
        } else {
            self.keep_divergent(spec, None)?;
            remove_file(&live)
        }
    }

    fn restore_from(&self, state: &mut DiskState, start: usize) -> Result<()> {
        for (index, spec) in self.specs.iter().enumerate().skip(start) {
            state.journal = Some(Journal {
                op: "restore".into(),
                profile: state.live_owner.unwrap_or(0),
                index,
                next_profile: None,
            });
            self.store(state)?;
            self.restore_one(spec)?;
        }
        state.live_owner = None;
        state.journal = None;
        self.store(state)
    }

    fn restore_one(&self, spec: &IniSpec) -> Result<()> {
        let orig = self.original(spec);
        let live = self.live_path(spec);
        if orig.is_file() {
            let bytes = fs::read(&orig).map_err(|e| Error::io(&orig, e))?;
            replace_file(&live, &bytes)
        } else {
            remove_file(&live)
        }
    }

    /// Keep a live file that matches neither the incoming profile nor the
    /// first-enable backup, so an edit made while separate settings were off
    /// is not thrown away. Turning the feature off still restores the backup.
    fn keep_divergent(&self, spec: &IniSpec, incoming: Option<&[u8]>) -> Result<()> {
        let live = self.live_path(spec);
        if !live.is_file() {
            return Ok(());
        }
        let live_bytes = fs::read(&live).map_err(|e| Error::io(&live, e))?;
        if incoming.is_some_and(|bytes| bytes == live_bytes) {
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
        for spec in &self.specs {
            recover_file(&self.live_path(spec))?;
            recover_file(&self.original(spec))?;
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
        Ok(())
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
        let touch_live = !separate || state.live_owner == Some(profile) || state.live_owner.is_none();
        for storage in &self.save_path {
            let Some(spec) = self.specs.iter().find(|spec| &spec.storage == storage).cloned() else {
                continue;
            };
            if separate {
                self.set_key_on(&self.stored(profile, &spec), &spec, value)?;
            }
            if touch_live {
                self.set_key_on(&self.live_path(&spec), &spec, value)?;
            }
        }
        Ok(())
    }

    fn set_key_on(&self, path: &Path, spec: &IniSpec, value: Option<&str>) -> Result<()> {
        let exists = path.is_file();
        let creatable = spec.storage.to_ascii_lowercase().contains("custom") || self.save_path.len() == 1;
        if !exists && (!creatable || value.is_none()) {
            return Ok(());
        }
        let current = if exists {
            decode_ini(&fs::read(path).map_err(|e| Error::io(path, e))?)
        } else {
            String::new()
        };
        let updated = ini_set(&current, "General", "SLocalSavePath", value);
        replace_file(path, updated.as_bytes())
    }

    fn profile_has_copy(&self, profile: i64) -> bool {
        self.specs.iter().any(|spec| {
            let path = self.stored(profile, spec);
            path.is_file() || marker(&path).is_file()
        })
    }

    fn spec(&self, storage: &str) -> Result<&IniSpec> {
        self.specs.iter().find(|spec| spec.storage == storage).ok_or_else(|| {
            Error::Other(format!("this game has no settings file named {storage}"))
        })
    }

    fn live_path(&self, spec: &IniSpec) -> PathBuf {
        match spec.place {
            IniPlace::MyGames => join(&self.my_games, &spec.relative),
            IniPlace::GameRoot => join(&self.game_root, &spec.relative),
        }
    }

    fn stored(&self, profile: i64, spec: &IniSpec) -> PathBuf {
        join(&self.storage.join("profiles").join(profile.to_string()), &spec.storage)
    }

    fn original(&self, spec: &IniSpec) -> PathBuf {
        join(&self.storage.join("originals"), &spec.storage)
    }

    fn state_path(&self) -> PathBuf {
        self.storage.join("state.json")
    }

    fn load(&self) -> Result<DiskState> {
        let path = self.state_path();
        if !path.is_file() {
            return Ok(DiskState::default());
        }
        let text = fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
        serde_json::from_str(&text).map_err(Error::from)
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
                save_path: vec![
                    "StarfieldCustom.ini".into(),
                    "Starfield.ini".into(),
                    "game-root/Starfield.ini".into(),
                ],
                default_saves: "Saves",
                local_saves: true,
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

pub fn decode_ini(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.trim_start_matches('\u{feff}').to_string(),
        Err(_) => bytes.iter().map(|&byte| char::from(byte)).collect(),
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
    if trimmed[end + 1..].trim().is_empty() && end > 1 {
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

fn resolve_save_path(my_games: &Path, value: &str) -> PathBuf {
    let trimmed = value.trim().trim_matches('"').trim();
    let bare = trimmed.trim_end_matches(['\\', '/']);
    if bare.is_empty() {
        return my_games.join("Saves");
    }
    let bytes = bare.as_bytes();
    let absolute = bare.starts_with("\\\\")
        || bare.starts_with('/')
        || (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/'));
    if absolute {
        PathBuf::from(bare)
    } else {
        join(my_games, bare)
    }
}

fn windows_dir(path: &Path) -> String {
    let mut text = path.display().to_string().replace('/', "\\");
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

/// Temp file, fsync, ready marker, then rename. A crash at any step is finished
/// or rolled back by [`recover_file`] the next time a profile is touched.
fn replace_file(dest: &Path, bytes: &[u8]) -> Result<()> {
    recover_file(dest)?;
    let tmp = sibling(dest, ".hearth-tmp");
    let ready = sibling(dest, ".hearth-ready");
    let prev = sibling(dest, ".hearth-prev");
    write_bytes(&tmp, bytes)?;
    write_bytes(&ready, b"ready")?;
    if dest.exists() {
        if prev.exists() {
            fs::remove_file(&prev).map_err(|e| Error::io(&prev, e))?;
        }
        fs::rename(dest, &prev).map_err(|e| Error::io(dest, e))?;
    }
    if let Err(source) = fs::rename(&tmp, dest) {
        return Err(Error::io(dest, source));
    }
    if prev.exists() {
        let _ = fs::remove_file(&prev);
    }
    if ready.exists() {
        let _ = fs::remove_file(&ready);
    }
    Ok(())
}

fn recover_file(dest: &Path) -> Result<()> {
    let tmp = sibling(dest, ".hearth-tmp");
    let ready = sibling(dest, ".hearth-ready");
    let prev = sibling(dest, ".hearth-prev");
    if tmp.is_file() && !ready.is_file() {
        fs::remove_file(&tmp).map_err(|e| Error::io(&tmp, e))?;
    }
    if ready.is_file() && tmp.is_file() && dest.is_file() {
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

    #[test]
    fn separate_settings_round_trip_restores_the_originals() {
        let (dir, files) = sandbox();
        files.engage(1).unwrap();
        let backup = fs::read(dir.path().join("settings").join("originals").join("Skyrim.ini")).unwrap();
        assert_eq!(backup, b"[General]\r\nsTest=shared\r\n");
        assert_eq!(files.owner().unwrap(), Some(1));

        files.write_ini(1, true, "Skyrim.ini", "[General]\r\nsTest=alpha\r\n").unwrap();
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
    fn edits_made_while_off_are_kept_before_a_profile_overwrites_them() {
        let (dir, files) = sandbox();
        files.engage(1).unwrap();
        files.disarm().unwrap();
        let ini = dir.path().join("docs").join("My Games").join("Skyrim Special Edition").join("Skyrim.ini");
        fs::write(&ini, "[General]\r\nsTest=tweaked\r\n").unwrap();
        files.engage(1).unwrap();
        let kept = fs::read_dir(dir.path().join("settings").join("kept")).unwrap();
        let saved: Vec<_> = kept.map(|e| e.unwrap().path()).collect();
        assert_eq!(saved.len(), 1);
        assert!(fs::read_to_string(&saved[0]).unwrap().contains("tweaked"));
        assert!(live(&dir, "Skyrim.ini").contains("sTest=shared"));
    }

    #[test]
    fn journal_resumes_a_half_finished_install() {
        let (dir, files) = sandbox();
        files.engage(1).unwrap();
        files.write_ini(1, true, "Skyrim.ini", "[General]\r\nsTest=alpha\r\n").unwrap();
        files.write_ini(1, true, "SkyrimPrefs.ini", "[Display]\r\niSize W=800\r\n").unwrap();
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
            originals_secured: true,
            live_owner: Some(1),
            previous_save_paths: BTreeMap::new(),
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
        assert!(ini_get(&live(&dir, "SkyrimCustom.ini"), "General", "SLocalSavePath").is_none());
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
        assert!(ini_get(&fs::read_to_string(&custom).unwrap(), "General", "SLocalSavePath").is_none());
        let stolen = ini_set(&fs::read_to_string(&custom).unwrap(), "General", "SLocalSavePath", Some(r"D:\Stolen\"));
        fs::write(&custom, stolen).unwrap();
        // Memory still says the key was absent, so turning the folder back on
        // must not adopt the path someone else wrote in between.
        files.set_local_saves(1, false, true, &saves).unwrap();
        files.set_local_saves(1, false, false, &saves).unwrap();
        let text = fs::read_to_string(&custom).unwrap();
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
        assert!(manages_local_saves("fallout4"));
        assert!(!manages_local_saves("oblivionremastered"));
        assert!(manages_inis("oblivionremastered"));
        assert!(!manages_inis("cyberpunk2077"));
        let xbox = ProfileFiles::open("oblivionremastered", true, PathBuf::from("s"), PathBuf::from("m"), PathBuf::from("g")).unwrap();
        assert!(xbox.listings().iter().any(|f| f.storage.contains("WinGDK")));
        let steam = ProfileFiles::open("oblivionremastered", false, PathBuf::from("s"), PathBuf::from("m"), PathBuf::from("g")).unwrap();
        assert!(steam.listings().iter().any(|f| f.storage.contains("Windows")));
        let starfield = ProfileFiles::open("starfield", false, PathBuf::from("s"), PathBuf::from("m"), PathBuf::from("g")).unwrap();
        assert!(starfield.listings().iter().any(|f| f.storage == "game-root/Starfield.ini"));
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
}
