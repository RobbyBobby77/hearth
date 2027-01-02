//! Bethesda save-game headers.
//!
//! The readers never panic on corrupt input: a bad file becomes an unreadable
//! [`SaveSummary`] (or a summary with player fields and `plugins: None` when
//! the plugin table can't be read). See `parse` for the format citations.

mod parse;
mod png;
mod read;

use parse::{Parsed, Shot};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

/// Only the header, the screenshot (at most 8 MB) and the plugin tables are
/// read, and compressed bodies are decoded only that far, so a save larger
/// than this still lists its plugins: the remaining 8 MiB holds a compressed
/// table of up to `parse::MAX_PLUGIN_TABLE` bytes with room to spare.
const READ_LIMIT: u64 = 16 * 1024 * 1024;
const _: () = assert!(READ_LIMIT as usize >= 8_000_000 + parse::MAX_PLUGIN_TABLE * 2);

/// Saves usually hold their header, screenshot and plugin tables in the
/// first MiB or so, however large the rest is. A save that needs more is
/// read on, up to [`READ_LIMIT`].
const FIRST_READ: u64 = 2 * 1024 * 1024;

/// Saves read at once when a folder is listed: enough to keep a fast drive
/// busy without sending a hard drive seeking between dozens of files.
const READERS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveKind {
    SkyrimLe,
    SkyrimSe,
    Fallout4,
    Fallout3,
    FalloutNv,
    Oblivion,
    Starfield,
    OblivionRemastered,
}

impl SaveKind {
    pub fn for_game(game_id: &str) -> Option<Self> {
        Some(match game_id {
            "skyrim" => Self::SkyrimLe,
            "skyrimse" | "skyrimvr" | "enderalse" => Self::SkyrimSe,
            "fallout4" | "fallout4vr" => Self::Fallout4,
            "falloutnv" => Self::FalloutNv,
            "fallout3" => Self::Fallout3,
            "oblivion" => Self::Oblivion,
            "starfield" => Self::Starfield,
            "oblivionremastered" => Self::OblivionRemastered,
            _ => return None,
        })
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::SkyrimLe | Self::SkyrimSe | Self::Oblivion => "ess",
            Self::Fallout4 | Self::Fallout3 | Self::FalloutNv => "fos",
            Self::Starfield => "sfs",
            Self::OblivionRemastered => "sav",
        }
    }

    /// Script-extender co-save written beside the save, when that game has one.
    pub fn cosave_extension(self) -> Option<&'static str> {
        Some(match self {
            Self::SkyrimLe | Self::SkyrimSe => "skse",
            Self::Fallout4 => "f4se",
            Self::FalloutNv => "nvse",
            Self::Fallout3 => "fose",
            Self::Oblivion => "obse",
            Self::Starfield => "sfse",
            Self::OblivionRemastered => return None,
        })
    }

    /// Whether Hearth reads this game's saves for the mods they need. Oblivion
    /// Remastered saves are described from their file names only, so the
    /// Saves tab shouldn't warn about an unread list on every row.
    pub fn lists_plugins(self) -> bool {
        self != Self::OblivionRemastered
    }

    pub fn all() -> &'static [Self] {
        &[
            Self::SkyrimLe,
            Self::SkyrimSe,
            Self::Fallout4,
            Self::Fallout3,
            Self::FalloutNv,
            Self::Oblivion,
            Self::Starfield,
            Self::OblivionRemastered,
        ]
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("not a recognized save header")]
    Magic,
    #[error("truncated save")]
    Truncated,
    #[error("{0}")]
    Bad(String),
    #[error("could not read the compressed part of this save")]
    Compression,
    #[error("deletion was not confirmed")]
    NotConfirmed,
    #[error("that save is outside the saves folder")]
    Outside,
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl SaveError {
    fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io { path: path.into(), source }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveSummary {
    pub file_name: String,
    pub character: Option<String>,
    pub level: Option<u32>,
    pub location: Option<String>,
    pub play_time: Option<String>,
    pub saved_at: Option<i64>,
    /// Plugins the save was made with. `None` means the list could not be
    /// read, which is not the same as a save that needs no plugins.
    pub plugins: Option<Vec<String>>,
    pub thumbnail_png: Option<Vec<u8>>,
    pub readable: bool,
    pub note: Option<String>,
}

impl SaveSummary {
    fn unreadable(file_name: &str, note: String) -> Self {
        Self {
            file_name: file_name.to_string(),
            character: None,
            level: None,
            location: None,
            play_time: None,
            saved_at: None,
            plugins: None,
            thumbnail_png: None,
            readable: false,
            note: Some(note),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ListedSave {
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: Option<i64>,
    pub summary: SaveSummary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownPlugin {
    pub name: String,
    pub enabled: bool,
    pub mod_id: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginGapKind {
    Missing,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginGap {
    pub name: String,
    pub kind: PluginGapKind,
    pub mod_id: Option<i64>,
}

/// Read one save. Corrupt input returns a summary with `readable: false`.
pub fn inspect(kind: SaveKind, file_name: &str, bytes: &[u8]) -> SaveSummary {
    if kind == SaveKind::OblivionRemastered {
        return inspect_remastered(file_name, bytes);
    }
    match parse::parse(kind, bytes) {
        Ok(parsed) => summary_from(kind, file_name, parsed),
        Err(error) => SaveSummary::unreadable(file_name, error.to_string()),
    }
}

/// Inspect only the most recently written save before launch.
pub fn latest(kind: SaveKind, dir: &Path) -> Result<Option<SaveSummary>, SaveError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(SaveError::io(dir, e)),
    };
    let mut newest = None;
    for entry in entries {
        let entry = entry.map_err(|e| SaveError::io(dir, e))?;
        let path = entry.path();
        if !extension_is(&path, kind.extension()) || !entry.file_type().map_err(|e| SaveError::io(&path, e))?.is_file() {
            continue;
        }
        let time = entry.metadata().and_then(|m| m.modified()).map_err(|e| SaveError::io(&path, e))?;
        newest = newest.max(Some((time, path)));
    }
    let Some((_, path)) = newest else { return Ok(None) };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(Some(read_save(kind, &path, &name)?))
}

/// List saves in `dir`. An unreadable file is one entry; a missing directory is empty.
/// Symlinks are skipped so a link cannot pull in a file outside the folder.
pub fn list_saves(kind: SaveKind, dir: &Path) -> Vec<ListedSave> {
    SaveCache::default().list(kind, dir)
}

/// What each save held, kept until its size or write time changes. Opening
/// the Saves tab lists every save, and reading hundreds of them again each
/// time takes seconds.
#[derive(Default)]
pub struct SaveCache {
    saves: HashMap<PathBuf, Cached>,
}

struct Cached {
    kind: SaveKind,
    bytes: u64,
    modified: SystemTime,
    summary: SaveSummary,
}

impl SaveCache {
    /// [`list_saves`], reading only saves that are new or changed since the
    /// last call. Saves gone from `dir` are forgotten.
    pub fn list(&mut self, kind: SaveKind, dir: &Path) -> Vec<ListedSave> {
        let found = find_saves(kind, dir);
        let present: HashSet<&Path> = found.iter().map(|save| save.path.as_path()).collect();
        self.saves.retain(|path, _| path.parent() != Some(dir) || present.contains(path.as_path()));
        let stale: Vec<&Found> = found.iter().filter(|save| !self.holds(kind, save)).collect();
        let mut read = HashMap::new();
        for (save, summary) in stale.iter().zip(summarize_all(kind, &stale)) {
            match save.modified {
                // A save whose write time can't be read is read again every time.
                None => {
                    self.saves.remove(&save.path);
                }
                Some(modified) => {
                    let cached = Cached { kind, bytes: save.bytes, modified, summary: summary.clone() };
                    self.saves.insert(save.path.clone(), cached);
                }
            }
            read.insert(save.path.clone(), summary);
        }
        let mut listed: Vec<ListedSave> = found
            .into_iter()
            .map(|save| {
                let summary = read
                    .remove(&save.path)
                    .or_else(|| self.saves.get(&save.path).map(|cached| cached.summary.clone()))
                    .unwrap_or_else(|| summarize(kind, &save));
                ListedSave {
                    modified: save.modified.and_then(unix_seconds),
                    path: save.path,
                    bytes: save.bytes,
                    summary,
                }
            })
            .collect();
        listed.sort_by(|a, b| {
            b.summary.saved_at.cmp(&a.summary.saved_at).then_with(|| a.summary.file_name.cmp(&b.summary.file_name))
        });
        listed
    }

    fn holds(&self, kind: SaveKind, save: &Found) -> bool {
        self.saves.get(&save.path).is_some_and(|cached| {
            cached.kind == kind && cached.bytes == save.bytes && Some(cached.modified) == save.modified
        })
    }
}

/// A save file in a folder, before it's read.
struct Found {
    path: PathBuf,
    file_name: String,
    bytes: u64,
    modified: Option<SystemTime>,
}

fn find_saves(kind: SaveKind, dir: &Path) -> Vec<Found> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() || !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        if !extension_is(&path, kind.extension()) {
            continue;
        }
        let meta = entry.metadata().ok();
        found.push(Found {
            file_name: entry.file_name().to_string_lossy().into_owned(),
            path,
            bytes: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
        });
    }
    found
}

/// Reads `saves` [`READERS`] at a time, returning their summaries in order.
fn summarize_all(kind: SaveKind, saves: &[&Found]) -> Vec<SaveSummary> {
    let next = AtomicUsize::new(0);
    let mut summaries: Vec<Option<SaveSummary>> = vec![None; saves.len()];
    std::thread::scope(|scope| {
        let readers: Vec<_> = (0..READERS.min(saves.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut read = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(save) = saves.get(index) else { break };
                        read.push((index, summarize(kind, save)));
                    }
                    read
                })
            })
            .collect();
        for reader in readers {
            for (index, summary) in reader.join().unwrap_or_default() {
                summaries[index] = Some(summary);
            }
        }
    });
    // Only a reader that panicked leaves a gap; the parsers never should.
    summaries
        .into_iter()
        .zip(saves)
        .map(|(summary, save)| {
            summary.unwrap_or_else(|| SaveSummary::unreadable(&save.file_name, "Firefellow couldn't read this save.".into()))
        })
        .collect()
}

fn summarize(kind: SaveKind, save: &Found) -> SaveSummary {
    let mut summary = match read_save(kind, &save.path, &save.file_name) {
        Ok(summary) => summary,
        Err(error) => SaveSummary::unreadable(&save.file_name, error.to_string()),
    };
    if summary.saved_at.is_none() {
        summary.saved_at = save.modified.and_then(unix_seconds);
    }
    summary
}

/// Reads the start of a save and, only when that doesn't hold everything
/// shown about it, on up to [`READ_LIMIT`]. The parsers never take a cut-off
/// table for a shorter one, so a first read that lists the plugins is final.
fn read_save(kind: SaveKind, path: &Path, file_name: &str) -> Result<SaveSummary, SaveError> {
    let mut file = File::open(path).map_err(|source| SaveError::io(path, source))?;
    let mut data = Vec::new();
    read_on(&mut file, &mut data, FIRST_READ, path)?;
    let summary = inspect(kind, file_name, &data);
    let complete = summary.readable && (summary.plugins.is_some() || !kind.lists_plugins());
    // A first read shorter than asked for already holds the whole file.
    if complete || (data.len() as u64) < FIRST_READ {
        return Ok(summary);
    }
    read_on(&mut file, &mut data, READ_LIMIT - FIRST_READ, path)?;
    Ok(inspect(kind, file_name, &data))
}

fn read_on(file: &mut File, data: &mut Vec<u8>, limit: u64, path: &Path) -> Result<(), SaveError> {
    let before = data.len();
    file.take(limit).read_to_end(data).map_err(|source| SaveError::io(path, source))?;
    #[cfg(test)]
    tests::READ.set(tests::READ.get() + (data.len() - before) as u64);
    #[cfg(not(test))]
    let _ = before;
    Ok(())
}

pub fn compare_plugins(save_plugins: &[String], known: &[KnownPlugin]) -> Vec<PluginGap> {
    let mut gaps = Vec::new();
    for name in save_plugins {
        if name.is_empty() || gaps.iter().any(|gap: &PluginGap| gap.name.eq_ignore_ascii_case(name)) {
            continue;
        }
        match lookup(known, name) {
            Some(plugin) if plugin.enabled => {}
            Some(plugin) => gaps.push(PluginGap {
                name: name.clone(),
                kind: PluginGapKind::Disabled,
                mod_id: plugin.mod_id,
            }),
            None => gaps.push(PluginGap { name: name.clone(), kind: PluginGapKind::Missing, mod_id: None }),
        }
    }
    gaps
}

/// Shown instead of the gap sentence when a save's plugin list can't be read.
pub const UNKNOWN_PLUGINS_SENTENCE: &str =
    "Firefellow couldn't read which mods this save needs, so it can't warn about missing ones. Make sure the mods you played it with are enabled before loading it.";

/// Gaps and the sentence for one readable save. An unread plugin list gives no
/// gaps and [`UNKNOWN_PLUGINS_SENTENCE`], never a clean bill of health.
pub fn plugin_report(save_plugins: Option<&[String]>, known: &[KnownPlugin]) -> (Vec<PluginGap>, Option<String>) {
    match save_plugins {
        Some(plugins) => {
            let gaps = compare_plugins(plugins, known);
            let sentence = gap_sentence(gaps.len());
            (gaps, sentence)
        }
        None => (Vec::new(), Some(UNKNOWN_PLUGINS_SENTENCE.to_string())),
    }
}

pub fn gap_sentence(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("This save needs 1 mod you don't have enabled".to_string()),
        n => Some(format!("This save needs {n} mods you don't have enabled")),
    }
}

/// Paths that a confirmed delete should hand to the Recycle Bin.
/// The save and its co-save must both sit inside `saves_dir` after canonicalization.
/// Both must be regular files, not links: canonicalizing a co-save link would
/// otherwise name its target, which can be another save.
pub fn deletion_paths(saves_dir: &Path, save: &Path, kind: SaveKind, confirm: bool) -> Result<Vec<PathBuf>, SaveError> {
    if !confirm {
        return Err(SaveError::NotConfirmed);
    }
    if !is_regular_file(save) {
        return Err(SaveError::Bad("Choose a save file.".into()));
    }
    let save = confine(saves_dir, save)?;
    if !is_regular_file(&save) || !extension_is(&save, kind.extension()) {
        return Err(SaveError::Bad("Choose a save file.".into()));
    }
    let mut paths = vec![save.clone()];
    if let Some(extra) = companion(&save, kind)
        && is_regular_file(&extra)
    {
        paths.push(confine(saves_dir, &extra)?);
    }
    Ok(paths)
}

/// A file that is not a symlink. Unlike `Path::is_file`, links are not followed.
fn is_regular_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

/// What a confirmed delete moved to the Recycle Bin.
#[derive(Debug)]
pub struct Recycled {
    pub moved: Vec<PathBuf>,
    /// The co-save that is still in the saves folder because it couldn't be
    /// moved after its save was.
    pub co_save_left: Option<CoSaveLeft>,
}

#[derive(Debug)]
pub struct CoSaveLeft {
    pub path: PathBuf,
    pub source: std::io::Error,
}

/// Recycle `save`, then its co-save, through `deleter`. `deleter` is the
/// Recycle Bin; this function does not delete permanently. A save that can't
/// be moved is an error and nothing has moved. A co-save that can't be moved
/// is reported in the result instead, because its save is already in the
/// Recycle Bin and the player must not be told it is still there.
pub fn recycle_save(
    saves_dir: &Path,
    save: &Path,
    kind: SaveKind,
    confirm: bool,
    mut deleter: impl FnMut(&Path) -> std::io::Result<()>,
) -> Result<Recycled, SaveError> {
    let paths = deletion_paths(saves_dir, save, kind, confirm)?;
    let mut recycled = Recycled { moved: Vec::new(), co_save_left: None };
    for path in paths {
        match deleter(&path) {
            Ok(()) => recycled.moved.push(path),
            Err(source) if recycled.moved.is_empty() => return Err(SaveError::io(path, source)),
            Err(source) => recycled.co_save_left = Some(CoSaveLeft { path, source }),
        }
    }
    Ok(recycled)
}

/// Copy a save and its co-save into `dest_dir` as `{stamp}-{file name}`.
pub fn backup_save(saves_dir: &Path, save: &Path, dest_dir: &Path, kind: SaveKind, stamp: &str) -> Result<Vec<PathBuf>, SaveError> {
    if stamp.is_empty()
        || stamp.contains("..")
        || !stamp.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(SaveError::Bad("backup name is not usable".into()));
    }
    let paths = deletion_paths(saves_dir, save, kind, true)?;
    std::fs::create_dir_all(dest_dir).map_err(|source| SaveError::io(dest_dir, source))?;
    for attempt in 0.. {
        let prefix = if attempt == 0 { stamp.to_owned() } else { format!("{stamp}-{attempt}") };
        let destinations: Vec<_> = paths.iter().map(|src| {
            dest_dir.join(format!("{prefix}-{}", src.file_name().unwrap_or_default().to_string_lossy()))
        }).collect();
        if destinations.iter().any(|path| path.exists()) {
            continue;
        }
        for (src, dest) in paths.iter().zip(&destinations) {
            copy_backup(src, dest, dest_dir)?;
        }
        return Ok(destinations);
    }
    unreachable!()
}

fn summary_from(kind: SaveKind, file_name: &str, parsed: Parsed) -> SaveSummary {
    let play_time = if parsed.play_raw.is_empty() {
        None
    } else {
        Some(match kind {
            SaveKind::Fallout4 | SaveKind::Starfield => format_fo4(&parsed.play_raw),
            _ => format_hms(&parsed.play_raw),
        })
    };
    SaveSummary {
        file_name: file_name.to_string(),
        character: nonempty(parsed.character),
        level: Some(parsed.level),
        location: nonempty(parsed.location),
        play_time,
        saved_at: parsed.saved_at,
        plugins: parsed.plugins,
        thumbnail_png: thumbnail(parsed.shot),
        readable: true,
        note: None,
    }
}

fn thumbnail(shot: Option<Shot>) -> Option<Vec<u8>> {
    let shot = shot?;
    if shot.width == 0 || shot.height == 0 || shot.pixels.is_empty() {
        return None;
    }
    png::encode_png(shot.width, shot.height, &shot.pixels, shot.bpp)
}

fn inspect_remastered(file_name: &str, bytes: &[u8]) -> SaveSummary {
    let mut summary = SaveSummary {
        file_name: file_name.to_string(),
        character: None,
        level: None,
        location: None,
        play_time: None,
        saved_at: None,
        plugins: None,
        thumbnail_png: None,
        readable: true,
        note: None,
    };
    if let Some(meta) = remaster_name(file_name) {
        summary.character = nonempty(meta.character);
        summary.level = Some(meta.level);
        summary.location = nonempty(meta.location);
        summary.play_time = Some(format_hms(&meta.play_raw));
    }
    if !bytes.is_empty() && !bytes.starts_with(b"GVAS") && summary.character.is_none() {
        summary.note = Some("Oblivion Remastered save body is not a GVAS header".into());
    }
    summary
}

struct RemasterMeta {
    character: String,
    level: u32,
    location: String,
    play_raw: String,
}

/// Wrye Bash `Save \d+, Playing Time (\d+\.\d+\.\d+) - (.+?) - (\w+), Level (\d+)`.
fn remaster_name(file_name: &str) -> Option<RemasterMeta> {
    let stem = Path::new(file_name).file_stem()?.to_str()?;
    let lower = stem.to_ascii_lowercase();
    let rest = lower.strip_prefix("save ")?;
    let comma = rest.find(',')?;
    let save_num = rest[..comma].trim();
    if save_num.is_empty() || !save_num.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let after = stem[("save ".len()) + comma + 1..].trim();
    let after_lower = after.to_ascii_lowercase();
    let marker = "playing time ";
    let time_at = after_lower.find(marker)?;
    let timed = &after[time_at + marker.len()..];
    let (play_raw, after_time) = timed.split_once(" - ")?;
    let play_raw = play_raw.trim();
    if !is_hms(play_raw) {
        return None;
    }
    let (character, tail) = after_time.split_once(" - ")?;
    let tail_lower = tail.to_ascii_lowercase();
    let level_at = tail_lower.rfind(", level ")?;
    let location = tail[..level_at].trim();
    let level_text = tail[level_at + ", level ".len()..].trim();
    if location.is_empty() || location.contains(char::is_whitespace) {
        return None;
    }
    let level = level_text.parse().ok()?;
    Some(RemasterMeta {
        character: character.trim().to_string(),
        level,
        location: location.to_string(),
        play_raw: play_raw.to_string(),
    })
}

fn is_hms(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() == 3 && parts.iter().all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn format_hms(raw: &str) -> String {
    let parts: Vec<&str> = raw.split('.').collect();
    if parts.len() < 3 {
        return raw.to_string();
    }
    let number = |part: &str| {
        if !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()) { part.parse::<u64>().ok() } else { None }
    };
    match (number(parts[0]), number(parts[1]), number(parts[2])) {
        (Some(hours), Some(minutes), Some(seconds)) => format!("{hours}h {minutes:02}m {seconds:02}s"),
        _ => raw.to_string(),
    }
}

fn format_fo4(raw: &str) -> String {
    let parts: Vec<&str> = raw.split('.').collect();
    if parts.len() < 3 {
        return raw.to_string();
    }
    let leading = |part: &str| {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() { None } else { digits.parse::<u64>().ok() }
    };
    match (leading(parts[0]), leading(parts[1]), leading(parts[2])) {
        (Some(days), Some(hours), Some(minutes)) => format!("{days}d {hours}h {minutes:02}m"),
        _ => raw.to_string(),
    }
}

fn nonempty(value: String) -> Option<String> {
    if value.is_empty() { None } else { Some(value) }
}

fn lookup<'a>(known: &'a [KnownPlugin], name: &str) -> Option<&'a KnownPlugin> {
    let mut found: Option<&KnownPlugin> = None;
    for plugin in known {
        if !plugin.name.eq_ignore_ascii_case(name) {
            continue;
        }
        found = Some(match found {
            Some(prev) if !prev.enabled && plugin.enabled => plugin,
            Some(prev) if prev.mod_id.is_none() && plugin.mod_id.is_some() && prev.enabled == plugin.enabled => plugin,
            Some(prev) => prev,
            None => plugin,
        });
    }
    found
}

fn extension_is(path: &Path, expected: &str) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
}

fn companion(save: &Path, kind: SaveKind) -> Option<PathBuf> {
    Some(save.with_extension(kind.cosave_extension()?))
}

fn confine(root: &Path, candidate: &Path) -> Result<PathBuf, SaveError> {
    let root = std::fs::canonicalize(root).map_err(|source| SaveError::io(root, source))?;
    let candidate = std::fs::canonicalize(candidate).map_err(|source| SaveError::io(candidate, source))?;
    if candidate.starts_with(&root) && candidate != root {
        Ok(candidate)
    } else {
        Err(SaveError::Outside)
    }
}

fn copy_backup(src: &Path, dest: &Path, dest_dir: &Path) -> Result<(), SaveError> {
    let mut file = File::open(src).map_err(|source| SaveError::io(src, source))?;
    let mut temp = tempfile::NamedTempFile::new_in(dest_dir).map_err(|source| SaveError::io(dest, source))?;
    std::io::copy(&mut file, &mut temp).map_err(|source| SaveError::io(dest, source))?;
    temp.as_file().sync_all().map_err(|source| SaveError::io(dest, source))?;
    temp.persist_noclobber(dest).map_err(|error| SaveError::io(dest, error.error))?;
    Ok(())
}

fn unix_seconds(time: SystemTime) -> Option<i64> {
    let secs = time.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(secs).ok()
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use super::*;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;

    thread_local! {
        /// Bytes read from save files on this thread.
        pub(super) static READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    fn wstr(text: &str) -> Vec<u8> {
        let bytes = text.as_bytes();
        let mut out = (bytes.len() as u16).to_le_bytes().to_vec();
        out.extend_from_slice(bytes);
        out
    }

    fn skyrim(se: bool, magic_nul: bool, compression: u16, width: u32, height: u32) -> Vec<u8> {
        skyrim_with(se, magic_nul, compression, width, height, &[])
    }

    /// `rest` follows the plugin table inside the (possibly compressed) body.
    fn skyrim_with(se: bool, magic_nul: bool, compression: u16, width: u32, height: u32, rest: &[u8]) -> Vec<u8> {
        let mut fields = Vec::new();
        fields.extend_from_slice(&(if se { 12u32 } else { 9 }).to_le_bytes());
        fields.extend_from_slice(&7u32.to_le_bytes());
        fields.extend(wstr("Hearth"));
        fields.extend_from_slice(&12u32.to_le_bytes());
        fields.extend(wstr("Whiterun"));
        fields.extend(wstr("1.05.00"));
        fields.extend(wstr("Nord"));
        fields.extend_from_slice(&1u16.to_le_bytes());
        fields.extend_from_slice(&0f32.to_le_bytes());
        fields.extend_from_slice(&100f32.to_le_bytes());
        let filetime = (1_577_836_800u64 + 11_644_473_600) * 10_000_000;
        fields.extend_from_slice(&filetime.to_le_bytes());
        fields.extend_from_slice(&width.to_le_bytes());
        fields.extend_from_slice(&height.to_le_bytes());
        if se {
            fields.extend_from_slice(&compression.to_le_bytes());
        }
        let mut out = b"TESV_SAVEGAME".to_vec();
        if magic_nul {
            out.push(0);
        }
        out.extend_from_slice(&(fields.len() as u32).to_le_bytes());
        out.extend_from_slice(&fields);
        if width > 0 && height > 0 && width <= 8192 && height <= 8192 {
            let bpp = if se { 4 } else { 3 };
            let n = (width as usize) * (height as usize) * bpp;
            out.extend(std::iter::repeat_n(0x3C, n.min(64)));
            // A 1x1 fixture is the only one that fits; larger shots in unit tests stay 1x1.
            if n > 64 {
                out.truncate(out.len() - n.min(64));
            }
        }
        let plugins = ["Skyrim.esm", "BetterArmor.esp"];
        let mut info = vec![plugins.len() as u8];
        for name in plugins {
            info.extend(wstr(name));
        }
        let mut body = vec![74u8];
        body.extend_from_slice(&(info.len() as u32).to_le_bytes());
        body.extend(info);
        body.extend_from_slice(rest);
        match compression {
            0 => out.extend(body),
            2 => {
                let compressed = lz4_flex::block::compress(&body);
                out.extend_from_slice(&(body.len() as u32).to_le_bytes());
                out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
                out.extend(compressed);
            }
            _ => {
                // Stored blocks keep a large test body quick to build.
                let level = if rest.is_empty() { Compression::fast() } else { Compression::none() };
                let mut encoder = ZlibEncoder::new(Vec::new(), level);
                encoder.write_all(&body).unwrap();
                let compressed = encoder.finish().unwrap();
                out.extend_from_slice(&(body.len() as u32).to_le_bytes());
                out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
                out.extend(compressed);
            }
        }
        out
    }

    fn assert_hearth(summary: &SaveSummary) {
        assert!(summary.readable, "{summary:?}");
        assert_eq!(summary.character.as_deref(), Some("Hearth"));
        assert_eq!(summary.level, Some(12));
        assert_eq!(summary.location.as_deref(), Some("Whiterun"));
        assert_eq!(summary.play_time.as_deref(), Some("1h 05m 00s"));
        assert_eq!(summary.saved_at, Some(1_577_836_800));
        assert_eq!(summary.plugins.as_deref().unwrap(), ["Skyrim.esm", "BetterArmor.esp"]);
        let png = summary.thumbnail_png.as_deref().unwrap();
        assert!(png.starts_with(&[137, 80, 78, 71]));
    }

    #[test]
    fn skyrim_se_thirteen_byte_magic_round_trip() {
        // UESP `char[13]` `"TESV_SAVEGAME"`, headerSize at offset 0x0D.
        let bytes = skyrim(true, false, 0, 1, 1);
        assert_hearth(&inspect(SaveKind::SkyrimSe, "Quicksave.ess", &bytes));
    }

    #[test]
    fn skyrim_se_trailing_nul_magic_and_lz4() {
        // Same 13 characters plus a C-string NUL. Not the documented layout,
        // but headerSize still has to agree before this form is accepted.
        let bytes = skyrim(true, true, 2, 1, 1);
        assert_hearth(&inspect(SaveKind::SkyrimSe, "Save1.ess", &bytes));
    }

    #[test]
    fn skyrim_se_zlib_plugins() {
        let bytes = skyrim(true, true, 1, 1, 1);
        assert_hearth(&inspect(SaveKind::SkyrimSe, "Save2.ess", &bytes));
    }

    #[test]
    fn skyrim_le_is_rgb_without_compression() {
        let bytes = skyrim(false, true, 0, 1, 1);
        assert_hearth(&inspect(SaveKind::SkyrimLe, "Save 1.ess", &bytes));
    }

    #[test]
    fn absurd_screenshot_keeps_the_player_and_does_not_panic() {
        let bytes = skyrim(true, true, 0, u32::MAX, u32::MAX);
        let summary = inspect(SaveKind::SkyrimSe, "huge.ess", &bytes);
        assert!(summary.readable);
        assert_eq!(summary.character.as_deref(), Some("Hearth"));
        assert!(summary.thumbnail_png.is_none());
        assert!(summary.plugins.is_none(), "an unread plugin table is unknown, not empty");
    }

    #[test]
    fn fallout4_header_and_play_time() {
        let mut fields = Vec::new();
        fields.extend_from_slice(&15u32.to_le_bytes());
        fields.extend_from_slice(&3u32.to_le_bytes());
        fields.extend(wstr("Nora"));
        fields.extend_from_slice(&8u32.to_le_bytes());
        fields.extend(wstr("Sanctuary"));
        fields.extend(wstr("0d.1h.5m.0 days.1 hours.5 minutes"));
        fields.extend(wstr("Human"));
        fields.extend_from_slice(&1u16.to_le_bytes());
        fields.extend_from_slice(&0f32.to_le_bytes());
        fields.extend_from_slice(&0f32.to_le_bytes());
        fields.extend_from_slice(&0u64.to_le_bytes());
        fields.extend_from_slice(&1u32.to_le_bytes());
        fields.extend_from_slice(&1u32.to_le_bytes());
        let mut out = b"FO4_SAVEGAME".to_vec();
        out.extend_from_slice(&(fields.len() as u32).to_le_bytes());
        out.extend(fields);
        out.extend_from_slice(&[1, 2, 3, 4]);
        let plugins = ["Fallout4.esm", "Armors.esp"];
        let mut info = vec![plugins.len() as u8];
        for name in plugins {
            info.extend(wstr(name));
        }
        out.push(70);
        out.extend(wstr("1.10.163.0"));
        out.extend_from_slice(&(info.len() as u32).to_le_bytes());
        out.extend(info);
        let summary = inspect(SaveKind::Fallout4, "Save1.fos", &out);
        assert!(summary.readable, "{summary:?}");
        assert_eq!(summary.character.as_deref(), Some("Nora"));
        assert_eq!(summary.level, Some(8));
        assert_eq!(summary.location.as_deref(), Some("Sanctuary"));
        assert_eq!(summary.play_time.as_deref(), Some("0d 1h 05m"));
        assert_eq!(summary.plugins.as_deref().unwrap(), plugins);
    }

    fn delim_u32(value: u32) -> Vec<u8> {
        let mut out = value.to_le_bytes().to_vec();
        out.push(b'|');
        out
    }

    fn delim_str(text: &str) -> Vec<u8> {
        let bytes = text.as_bytes();
        let mut out = (bytes.len() as u16).to_le_bytes().to_vec();
        out.push(b'|');
        out.extend_from_slice(bytes);
        out.push(b'|');
        out
    }

    fn fallout3_like(new_vegas: bool) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend(delim_u32(79));
        if new_vegas {
            body.extend(std::iter::repeat_n(b' ', 64));
            body.push(b'|');
        }
        body.extend(delim_u32(1));
        body.extend(delim_u32(1));
        body.extend(delim_u32(4));
        body.extend(delim_str(if new_vegas { "Courier" } else { "Lone" }));
        if new_vegas {
            body.extend(delim_str("Six"));
        }
        body.extend(delim_u32(6));
        body.extend(delim_str(if new_vegas { "Goodsprings" } else { "Megaton" }));
        body.extend(delim_str("001.05.00"));
        let mut out = b"FO3SAVEGAME".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend(body);
        out.extend_from_slice(&[9, 8, 7]);
        out.push(if new_vegas { 0x1B } else { 0x15 });
        let plugins: &[&str] = if new_vegas { &["FalloutNV.esm"] } else { &["Fallout3.esm"] };
        let mut table = Vec::new();
        table.push(plugins.len() as u8);
        table.push(b'|');
        for name in plugins {
            table.extend(delim_str(name));
        }
        out.extend_from_slice(&(table.len() as u32).to_le_bytes());
        out.extend(table);
        out
    }

    #[test]
    fn fallout3_and_new_vegas_share_a_magic_but_not_a_layout() {
        let fo3 = inspect(SaveKind::Fallout3, "a.fos", &fallout3_like(false));
        assert_eq!(fo3.character.as_deref(), Some("Lone"));
        assert_eq!(fo3.location.as_deref(), Some("Megaton"));
        assert_eq!(fo3.level, Some(6));
        assert_eq!(fo3.play_time.as_deref(), Some("1h 05m 00s"));
        assert_eq!(fo3.plugins.as_deref().unwrap(), ["Fallout3.esm"]);
        let nv = inspect(SaveKind::FalloutNv, "b.fos", &fallout3_like(true));
        assert_eq!(nv.character.as_deref(), Some("Courier"));
        assert_eq!(nv.location.as_deref(), Some("Goodsprings"));
        assert_eq!(nv.plugins.as_deref().unwrap(), ["FalloutNV.esm"]);
        assert!(fo3.readable && nv.readable);
    }

    #[test]
    fn oblivion_classic_header() {
        let mut out = b"TES4SAVEGAME".to_vec();
        out.push(1);
        out.push(0);
        out.extend(std::iter::repeat_n(0, 16));
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        let name = b"Hero\0";
        out.push(name.len() as u8);
        out.extend_from_slice(name);
        out.extend_from_slice(&3u16.to_le_bytes());
        let place = b"ImperialCity\0";
        out.push(place.len() as u8);
        out.extend_from_slice(place);
        out.extend_from_slice(&1.5f32.to_le_bytes());
        out.extend_from_slice(&3_900_000u32.to_le_bytes());
        out.extend(std::iter::repeat_n(0, 16));
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&[1, 2, 3]);
        out.push(1);
        let plugin = b"Oblivion.esm";
        out.push(plugin.len() as u8);
        out.extend_from_slice(plugin);
        let summary = inspect(SaveKind::Oblivion, "Save 1.ess", &out);
        assert!(summary.readable, "{summary:?}");
        assert_eq!(summary.character.as_deref(), Some("Hero"));
        assert_eq!(summary.level, Some(3));
        assert_eq!(summary.location.as_deref(), Some("ImperialCity"));
        assert_eq!(summary.play_time.as_deref(), Some("1h 05m 00s"));
        assert_eq!(summary.plugins.as_deref().unwrap(), ["Oblivion.esm"]);
    }

    fn starfield_payload() -> Vec<u8> {
        let mut info = vec![0, 0, 1];
        info.extend(wstr("Starfield.esm"));
        info.push(0);
        starfield_with(140, &info)
    }

    /// `info` is everything pluginInfoSize covers: two unknown bytes, then the tables.
    fn starfield_with(form_version: u8, info: &[u8]) -> Vec<u8> {
        let mut fields = Vec::new();
        fields.extend_from_slice(&1u32.to_le_bytes());
        fields.push(1);
        fields.extend_from_slice(&9u32.to_le_bytes());
        fields.extend(wstr("Captain"));
        fields.extend_from_slice(&5u32.to_le_bytes());
        fields.extend(wstr("NewAtlantis"));
        fields.extend(wstr("0d.2h.0m.0 days"));
        fields.extend(wstr("Human"));
        fields.extend_from_slice(&0u16.to_le_bytes());
        fields.extend_from_slice(&0f32.to_le_bytes());
        fields.extend_from_slice(&0f32.to_le_bytes());
        fields.extend_from_slice(&0u64.to_le_bytes());
        fields.extend_from_slice(&0u32.to_le_bytes());
        fields.extend(std::iter::repeat_n(0, 8));
        let mut out = b"SFS_SAVEGAME".to_vec();
        out.extend_from_slice(&(fields.len() as u32).to_le_bytes());
        out.extend(fields);
        out.push(form_version);
        out.extend(wstr("1.15.216"));
        out.extend(wstr("1.15.216"));
        out.extend_from_slice(&(info.len() as u16).to_le_bytes());
        out.extend_from_slice(info);
        out
    }

    /// One Starfield plugin entry. From form version 140 a flag byte says
    /// whether the Creations fields follow; 122 to 139 imply them for non-core plugins.
    fn sf_plugin(form_version: u8, name: &str, creation: bool) -> Vec<u8> {
        let mut out = wstr(name);
        if form_version >= 140 {
            out.push(u8::from(creation));
        }
        if creation {
            out.extend(wstr("Example Creation"));
            out.extend(wstr("SFBGS-example"));
            out.extend(wstr("0"));
            out.push(1);
        }
        out
    }

    fn zlib(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    /// `BCPS` wrapper with one zlib stream per `chunk` bytes of `plain`, as
    /// StarfieldSaveTool's `SFS.bt` lays it out.
    fn bcps(plain: &[u8], chunk: usize) -> Vec<u8> {
        let chunks: Vec<Vec<u8>> = plain.chunks(chunk).map(zlib).collect();
        let align = 16usize;
        let sizes_at = 72usize;
        let comp_at = (sizes_at + 4 * chunks.len()).div_ceil(align) * align;
        let mut out = b"BCPS".to_vec();
        out.extend_from_slice(&1u32.to_le_bytes());
        for value in [sizes_at, 0, comp_at, plain.len(), 0, chunk, align] {
            out.extend_from_slice(&(value as u64).to_le_bytes());
        }
        out.resize(sizes_at, 0);
        for compressed in &chunks {
            out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        }
        for compressed in &chunks {
            out.resize(out.len().div_ceil(align) * align, 0);
            out.extend_from_slice(compressed);
        }
        out
    }

    /// Incompressible bytes, so a compressed body really is this large.
    fn noise(len: usize) -> Vec<u8> {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect()
    }

    /// More than the old 16 MiB caps on the compressed body, the declared
    /// decompressed size and the bytes read from disk.
    const BIG_BODY: usize = 17 * 1024 * 1024;

    #[test]
    fn latest_ignores_cosaves_and_reports_an_unreadable_newest_save() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Other.skse"), b"co-save").unwrap();
        assert!(latest(SaveKind::SkyrimSe, dir.path()).unwrap().is_none());
        std::fs::write(dir.path().join("Quick.ess"), b"broken").unwrap();
        let save = latest(SaveKind::SkyrimSe, dir.path()).unwrap().unwrap();
        assert!(!save.readable);
        assert_eq!(save.file_name, "Quick.ess");
    }

    #[test]
    fn skyrim_se_zlib_save_larger_than_the_read_limit_lists_its_plugins() {
        let bytes = skyrim_with(true, false, 1, 1, 1, &noise(BIG_BODY));
        assert!(bytes.len() as u64 > READ_LIMIT);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Big.ess"), &bytes).unwrap();
        let listed = list_saves(SaveKind::SkyrimSe, dir.path());
        assert_eq!(listed.len(), 1);
        assert_hearth(&listed[0].summary);
    }

    #[test]
    fn skyrim_se_lz4_body_larger_than_the_old_cap_lists_its_plugins() {
        let bytes = skyrim_with(true, false, 2, 1, 1, &noise(BIG_BODY));
        assert_hearth(&inspect(SaveKind::SkyrimSe, "Big.ess", &bytes));
    }

    #[test]
    fn unreadable_plugin_tables_are_unknown_not_empty() {
        // A compressed body that breaks off inside the plugin table.
        for compression in [1, 2] {
            let mut bytes = skyrim(true, false, compression, 1, 1);
            bytes.truncate(bytes.len() - 6);
            let summary = inspect(SaveKind::SkyrimSe, "Cut.ess", &bytes);
            assert!(summary.readable, "{summary:?}");
            assert_eq!(summary.character.as_deref(), Some("Hearth"));
            assert_eq!(summary.plugins, None, "compression {compression}");
        }
        // An uncompressed table that ends partway through a name is not a shorter list.
        let mut bytes = skyrim(true, false, 0, 1, 1);
        bytes.truncate(bytes.len() - 3);
        assert_eq!(inspect(SaveKind::SkyrimSe, "Cut.ess", &bytes).plugins, None);

        let known = [KnownPlugin { name: "Skyrim.esm".into(), enabled: true, mod_id: None }];
        let (gaps, sentence) = plugin_report(None, &known);
        assert!(gaps.is_empty());
        assert_eq!(sentence.as_deref(), Some(UNKNOWN_PLUGINS_SENTENCE));
        let (gaps, sentence) = plugin_report(Some(&["Skyrim.esm".to_string(), "Ghost.esp".to_string()]), &known);
        assert_eq!(gaps.len(), 1);
        assert_eq!(sentence.as_deref(), Some("This save needs 1 mod you don't have enabled"));
        assert_eq!(plugin_report(Some(&[]), &known), (Vec::new(), None));
    }

    #[test]
    fn starfield_lists_full_light_and_medium_plugins() {
        for form_version in [122u8, 140] {
            let mut info = vec![0, 0, 2];
            info.extend(sf_plugin(form_version, "Starfield.esm", false));
            info.extend(sf_plugin(form_version, "Outposts.esm", true));
            info.extend_from_slice(&2u16.to_le_bytes());
            info.extend(sf_plugin(form_version, "TinyHabs.esm", true));
            info.extend(sf_plugin(form_version, "Lanterns.esm", true));
            info.extend_from_slice(&1u32.to_le_bytes());
            info.extend(sf_plugin(form_version, "Shipyard.esm", true));
            let summary = inspect(SaveKind::Starfield, "Save.sfs", &starfield_with(form_version, &info));
            assert!(summary.readable, "{summary:?}");
            assert_eq!(
                summary.plugins.as_deref().unwrap(),
                ["Starfield.esm", "Outposts.esm", "TinyHabs.esm", "Lanterns.esm", "Shipyard.esm"],
                "form version {form_version}"
            );
        }
    }

    #[test]
    fn starfield_plugin_table_across_bcps_chunks_is_read_in_full() {
        let names = ["Starfield.esm", "Constellation.esm", "Alpha.esm", "Bravo.esm", "Charlie.esm", "Delta.esm"];
        let mut info = vec![0, 0, names.len() as u8];
        for name in names {
            info.extend(sf_plugin(140, name, false));
        }
        let plain = starfield_with(140, &info);
        // The first chunk ends partway through "Charlie.esm".
        let cut = find(&plain, b"Charlie.esm") + 4;
        let summary = inspect(SaveKind::Starfield, "Save.sfs", &bcps(&plain, cut));
        assert!(summary.readable, "{summary:?}");
        assert_eq!(summary.plugins.as_deref().unwrap(), names);
    }

    fn find(haystack: &[u8], needle: &[u8]) -> usize {
        haystack.windows(needle.len()).position(|window| window == needle).unwrap()
    }

    #[test]
    fn starfield_plain_and_bcps() {
        let plain = starfield_payload();
        let summary = inspect(SaveKind::Starfield, "Save.sfs", &plain);
        assert!(summary.readable, "{summary:?}");
        assert_eq!(summary.character.as_deref(), Some("Captain"));
        assert_eq!(summary.level, Some(5));
        assert_eq!(summary.location.as_deref(), Some("NewAtlantis"));
        assert_eq!(summary.play_time.as_deref(), Some("0d 2h 00m"));
        assert_eq!(summary.plugins.as_deref().unwrap(), ["Starfield.esm"]);
        assert!(summary.thumbnail_png.is_none());

        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&plain).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut wrapped = b"BCPS".to_vec();
        wrapped.extend_from_slice(&1u32.to_le_bytes());
        wrapped.extend_from_slice(&72u64.to_le_bytes());
        wrapped.extend_from_slice(&0u64.to_le_bytes());
        wrapped.extend_from_slice(&80u64.to_le_bytes());
        wrapped.extend_from_slice(&(plain.len() as u64).to_le_bytes());
        wrapped.extend_from_slice(&0u64.to_le_bytes());
        wrapped.extend_from_slice(&(plain.len() as u64).to_le_bytes());
        wrapped.extend_from_slice(&16u64.to_le_bytes());
        wrapped.extend_from_slice(&0u32.to_le_bytes());
        wrapped.extend_from_slice(b"ZIP ");
        wrapped.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        wrapped.resize(80, 0);
        wrapped.extend_from_slice(&compressed);
        let again = inspect(SaveKind::Starfield, "Save.sfs", &wrapped);
        assert_eq!(again.character, summary.character);
        assert_eq!(again.plugins, summary.plugins);
        assert!(again.readable);
        // A small declared expansion may never produce an arbitrarily large chunk.
        wrapped[32..40].copy_from_slice(&16u64.to_le_bytes());
        assert!(!inspect(SaveKind::Starfield, "Save.sfs", &wrapped).readable);
    }

    #[test]
    fn oblivion_remastered_uses_the_file_name() {
        let name = "Save 12, Playing Time 1.05.00 - Hearth - Whiterun, Level 12.sav";
        let summary = inspect(SaveKind::OblivionRemastered, name, b"GVAS-rest");
        assert!(summary.readable);
        assert_eq!(summary.character.as_deref(), Some("Hearth"));
        assert_eq!(summary.level, Some(12));
        assert_eq!(summary.location.as_deref(), Some("Whiterun"));
        assert_eq!(summary.play_time.as_deref(), Some("1h 05m 00s"));
        assert!(summary.plugins.is_none(), "an unread plugin table is unknown, not empty");
        assert!(!SaveKind::OblivionRemastered.lists_plugins());
        assert!(SaveKind::all().iter().filter(|kind| !kind.lists_plugins()).count() == 1);
        let autosave = inspect(SaveKind::OblivionRemastered, "autosave.sav", b"nope");
        assert!(autosave.readable);
        assert!(autosave.character.is_none());
        assert!(autosave.note.is_some());
    }

    #[test]
    fn missing_and_disabled_plugins_share_one_sentence() {
        let gaps = compare_plugins(
            &["Skyrim.esm".into(), "BetterArmor.esp".into(), "Ghost.esp".into(), "BetterArmor.esp".into()],
            &[
                KnownPlugin { name: "Skyrim.esm".into(), enabled: true, mod_id: None },
                KnownPlugin { name: "betterarmor.esp".into(), enabled: false, mod_id: Some(4) },
            ],
        );
        assert_eq!(gaps.len(), 2);
        assert_eq!(gaps[0].kind, PluginGapKind::Disabled);
        assert_eq!(gaps[0].mod_id, Some(4));
        assert_eq!(gaps[1].kind, PluginGapKind::Missing);
        assert_eq!(
            gap_sentence(gaps.len()).as_deref(),
            Some("This save needs 2 mods you don't have enabled")
        );
        assert_eq!(gap_sentence(1).as_deref(), Some("This save needs 1 mod you don't have enabled"));
        assert_eq!(gap_sentence(0), None);
    }

    #[test]
    fn delete_requires_confirmation_and_stays_inside_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let saves = root.path().join("Saves");
        std::fs::create_dir_all(&saves).unwrap();
        let save = saves.join("Quick.ess");
        std::fs::write(&save, b"save").unwrap();
        std::fs::write(save.with_extension("skse"), b"co").unwrap();
        let outside = root.path().join("secret.txt");
        std::fs::write(&outside, b"no").unwrap();

        let err = recycle_save(&saves, &save, SaveKind::SkyrimSe, false, |_| Ok(())).unwrap_err();
        assert!(matches!(err, SaveError::NotConfirmed));
        assert!(save.exists());

        let escaped = saves.join("..").join("secret.txt");
        let err = deletion_paths(&saves, &escaped, SaveKind::SkyrimSe, true).unwrap_err();
        assert!(matches!(err, SaveError::Outside));
        assert!(outside.exists());

        let mut recycled = Vec::new();
        recycle_save(&saves, &save, SaveKind::SkyrimSe, true, |path| {
            recycled.push(path.to_path_buf());
            std::fs::remove_file(path)
        })
        .unwrap();
        assert_eq!(recycled.len(), 2);
        assert!(!save.exists());
        assert!(!save.with_extension("skse").exists());
    }

    #[test]
    fn recycling_rejects_directories_and_non_saves_inside_the_save_folder() {
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join("notes.txt");
        let folder = dir.path().join("folder.ess");
        std::fs::write(&notes, b"notes").unwrap();
        std::fs::create_dir(&folder).unwrap();
        for candidate in [&notes, &folder] {
            let result = recycle_save(dir.path(), candidate, SaveKind::SkyrimSe, true, |_| panic!("invalid target reached the recycler"));
            assert!(result.is_err());
        }
    }

    #[test]
    fn a_recycle_error_leaves_the_save_and_companion_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("Quick.ess");
        let extra = save.with_extension("skse");
        std::fs::write(&save, b"save").unwrap();
        std::fs::write(&extra, b"companion").unwrap();
        let mut calls = 0;
        let result = recycle_save(dir.path(), &save, SaveKind::SkyrimSe, true, |_| {
            calls += 1;
            Err(std::io::Error::other("Recycle Bin unavailable"))
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
        assert!(save.is_file());
        assert!(extra.is_file());
    }

    #[test]
    fn a_co_save_that_stays_behind_is_reported_once_its_save_has_moved() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("Quick.ess");
        let extra = save.with_extension("skse");
        std::fs::write(&save, b"save").unwrap();
        std::fs::write(&extra, b"companion").unwrap();
        let recycled = recycle_save(dir.path(), &save, SaveKind::SkyrimSe, true, |path| {
            if extension_is(path, "skse") {
                return Err(std::io::Error::other("the co-save is open in another program"));
            }
            std::fs::remove_file(path)
        })
        .expect("the save moved, so the delete succeeded");
        assert!(!save.exists());
        assert_eq!(recycled.moved.len(), 1);
        let left = recycled.co_save_left.expect("the co-save that stayed is named");
        assert_eq!(left.path, std::fs::canonicalize(&extra).unwrap());
        assert!(left.source.to_string().contains("open in another program"));
        assert_eq!(std::fs::read(&extra).unwrap(), b"companion");
    }

    fn file_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
        #[cfg(windows)]
        return std::os::windows::fs::symlink_file(target, link);
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, link);
    }

    #[test]
    fn a_cosave_link_to_another_save_is_not_recycled_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("A.ess");
        let other = dir.path().join("B.ess");
        std::fs::write(&first, b"save A").unwrap();
        std::fs::write(&other, b"save B").unwrap();
        if let Err(error) = file_symlink(&other, &first.with_extension("skse")) {
            // Windows needs Developer Mode or an elevated token to create links.
            eprintln!("skipped: can't create a symlink here ({error})");
            return;
        }
        let paths = deletion_paths(dir.path(), &first, SaveKind::SkyrimSe, true).unwrap();
        assert_eq!(paths, vec![std::fs::canonicalize(&first).unwrap()]);

        // A save that is itself a link is refused, wherever it points.
        let linked = dir.path().join("C.ess");
        file_symlink(&other, &linked).unwrap();
        let result = recycle_save(dir.path(), &linked, SaveKind::SkyrimSe, true, |_| panic!("a link reached the recycler"));
        assert!(result.is_err());
        assert_eq!(std::fs::read(&other).unwrap(), b"save B");
    }

    #[test]
    fn a_second_backup_with_the_same_stamp_preserves_the_first_pair() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("Quick.ess");
        let extra = save.with_extension("skse");
        let dest = dir.path().join("backups");
        std::fs::write(&save, b"first save").unwrap();
        std::fs::write(&extra, b"first companion").unwrap();
        let first = backup_save(dir.path(), &save, &dest, SaveKind::SkyrimSe, "test").unwrap();
        std::fs::write(&save, b"second save").unwrap();
        std::fs::write(&extra, b"second companion").unwrap();
        let second = backup_save(dir.path(), &save, &dest, SaveKind::SkyrimSe, "test").unwrap();
        assert_eq!(std::fs::read(&first[0]).unwrap(), b"first save");
        assert_eq!(std::fs::read(&first[1]).unwrap(), b"first companion");
        assert_eq!(std::fs::read(&second[0]).unwrap(), b"second save");
        assert_eq!(std::fs::read(&second[1]).unwrap(), b"second companion");
    }

    #[test]
    fn backup_copies_the_save_and_cosave() {
        let root = tempfile::tempdir().unwrap();
        let saves = root.path().join("Saves");
        let dest = root.path().join("backups");
        std::fs::create_dir_all(&saves).unwrap();
        let save = saves.join("Quick.ess");
        std::fs::write(&save, b"save-bytes").unwrap();
        std::fs::write(save.with_extension("skse"), b"co-bytes").unwrap();
        let written = backup_save(&saves, &save, &dest, SaveKind::SkyrimSe, "20201124-120000").unwrap();
        assert_eq!(written.len(), 2);
        assert_eq!(std::fs::read(&written[0]).unwrap(), b"save-bytes");
        assert_eq!(std::fs::read(&written[1]).unwrap(), b"co-bytes");
        assert!(save.exists());
    }

    /// `skyrim_with`'s Skyrim SE save with an uncompressed body, but with a
    /// `width` x `height` screenshot that is really there.
    fn skyrim_se_with_shot(width: u32, height: u32) -> Vec<u8> {
        let small = skyrim_with(true, false, 0, 1, 1, &[]);
        let size = u32::from_le_bytes(small[13..17].try_into().unwrap()) as usize;
        let header_end = 17 + size;
        let mut out = small[..header_end].to_vec();
        // The header ends with the width, the height and the compression type.
        out[header_end - 10..header_end - 6].copy_from_slice(&width.to_le_bytes());
        out[header_end - 6..header_end - 2].copy_from_slice(&height.to_le_bytes());
        out.extend(std::iter::repeat_n(0x3C, (width * height * 4) as usize));
        // Past the 1x1 screenshot's four bytes: the body with the plugin table.
        out.extend_from_slice(&small[header_end + 4..]);
        out
    }

    fn write_with_time(path: &Path, bytes: &[u8], modified: SystemTime) {
        let mut file = std::fs::OpenOptions::new().write(true).truncate(true).open(path).unwrap();
        file.write_all(bytes).unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(modified)).unwrap();
    }

    #[test]
    fn a_save_is_read_only_as_far_as_its_plugin_tables() {
        let bytes = skyrim_with(true, false, 2, 1, 1, &noise(10 * 1024 * 1024));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Quicksave.ess");
        std::fs::write(&path, &bytes).unwrap();
        READ.set(0);
        assert_hearth(&read_save(SaveKind::SkyrimSe, &path, "Quicksave.ess").unwrap());
        assert_eq!(READ.get(), FIRST_READ);
    }

    #[test]
    fn a_save_with_tables_past_the_first_read_is_read_on() {
        let bytes = skyrim_se_with_shot(1024, 640);
        assert!(bytes.len() as u64 > FIRST_READ);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Big screenshot.ess"), &bytes).unwrap();
        let listed = list_saves(SaveKind::SkyrimSe, dir.path());
        assert_eq!(listed.len(), 1);
        assert_hearth(&listed[0].summary);
    }

    #[test]
    fn the_cache_reads_a_save_again_only_once_it_changes() {
        let saves = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let path = saves.path().join("Save 1.ess");
        let original = skyrim(true, false, 2, 1, 1);
        std::fs::write(&path, &original).unwrap();
        std::fs::write(other.path().join("Save 2.ess"), &original).unwrap();
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();
        let mut cache = SaveCache::default();
        assert_hearth(&cache.list(SaveKind::SkyrimSe, saves.path())[0].summary);
        assert_eq!(cache.list(SaveKind::SkyrimSe, other.path()).len(), 1);

        // The same size and write time: the earlier reading stands.
        let at = find(&original, b"Hearth");
        let mut renamed = original.clone();
        renamed[at..at + 6].copy_from_slice(b"Embers");
        write_with_time(&path, &renamed, written);
        let listed = cache.list(SaveKind::SkyrimSe, saves.path());
        assert_eq!(listed[0].summary.character.as_deref(), Some("Hearth"));

        // A new write time means the save changed.
        write_with_time(&path, &renamed, written + std::time::Duration::from_secs(60));
        let listed = cache.list(SaveKind::SkyrimSe, saves.path());
        assert_eq!(listed[0].summary.character.as_deref(), Some("Embers"));

        // A deleted save is forgotten; saves in other folders are kept.
        std::fs::remove_file(&path).unwrap();
        assert!(cache.list(SaveKind::SkyrimSe, saves.path()).is_empty());
        assert_eq!(cache.saves.len(), 1);
        assert!(cache.saves.contains_key(&other.path().join("Save 2.ess")));
    }

    #[test]
    fn many_saves_are_read_side_by_side_and_listed_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let start = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for index in 0..12u64 {
            let path = dir.path().join(format!("Save {index:02}.ess"));
            std::fs::write(&path, b"").unwrap();
            // Unreadable saves fall back to the write time for their order.
            write_with_time(&path, b"not a save", start + std::time::Duration::from_secs(index));
        }
        let mut cache = SaveCache::default();
        let listed = cache.list(SaveKind::SkyrimSe, dir.path());
        let names: Vec<&str> = listed.iter().map(|save| save.summary.file_name.as_str()).collect();
        let expected: Vec<String> = (0..12).rev().map(|index| format!("Save {index:02}.ess")).collect();
        assert_eq!(names, expected);
        assert_eq!(cache.saves.len(), 12);
    }

    #[test]
    fn list_saves_reports_an_unreadable_file_and_skips_the_rest() {
        let root = tempfile::tempdir().unwrap();
        let save = root.path().join("Broken.ess");
        std::fs::write(&save, b"this is not a save").unwrap();
        std::fs::write(root.path().join("notes.txt"), b"nope").unwrap();
        let listed = list_saves(SaveKind::SkyrimSe, root.path());
        assert_eq!(listed.len(), 1);
        assert!(!listed[0].summary.readable);
        assert!(list_saves(SaveKind::SkyrimSe, &root.path().join("missing")).is_empty());
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let magics: &[&[u8]] = &[
            b"",
            b"TESV_SAVEGAME",
            b"TESV_SAVEGAME\0",
            b"FO4_SAVEGAME",
            b"FO3SAVEGAME",
            b"TES4SAVEGAME",
            b"SFS_SAVEGAME",
            b"BCPS",
            b"GVAS",
        ];
        for _ in 0..300 {
            let len = (next() % 4097) as usize;
            let mut bytes = vec![0u8; len];
            for byte in &mut bytes {
                *byte = (next() & 0xFF) as u8;
            }
            for kind in SaveKind::all() {
                let _ = inspect(*kind, "fuzz.ess", &bytes);
            }
            for magic in magics {
                let mut mixed = magic.to_vec();
                mixed.extend_from_slice(&bytes);
                for kind in SaveKind::all() {
                    let _ = inspect(*kind, "fuzz.ess", &mixed);
                }
            }
        }
    }

    #[test]
    fn filetime_epoch() {
        let ticks = (1_577_836_800u64 + 11_644_473_600) * 10_000_000;
        assert_eq!(parse::filetime_to_unix(ticks), Some(1_577_836_800));
        assert_eq!(parse::filetime_to_unix(0), None);
    }
}
