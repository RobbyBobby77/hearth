use crate::{InstallError, Reporter, paths};
use hearth_core::{GameDef, ProgressSink};
use serde::{Deserialize, Serialize};
use sevenz_rust2::{ArchiveReader, Password};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

mod rar;
mod seven_zip;
mod zip;

pub use seven_zip::set_rar_fallback_program;
#[derive(Debug, Clone, Copy)]
pub struct ExtractLimits {
    pub expanded_bytes: u64,
    pub entries: usize,
    /// Optional limit for one case-insensitive root file.
    pub root_file: Option<(&'static str, u64)>,
}

// Skyrim 202X ships three texture archives of 4.3, 9.2 and 10.8 GB on Nexus
// (Skyrim SE mod 2347). Allow 128 GiB for a single archive to leave room
// for large sets of expanded textures and optional variants. Half a million
// entries also leaves room for packs that ship their assets as loose files.
const MOD_LIMITS: ExtractLimits = ExtractLimits {
    expanded_bytes: 128 * (1 << 30),
    entries: 500_000,
    root_file: None,
};

// Allow about 134 bytes per name at the maximum mod entry count. Limit
// canonical paths separately because implicit directories add more names.
const PATH_BYTES_LIMIT: usize = 64 << 20;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractReport {
    pub warnings: Vec<String>,
    /// Number of regular files in the published directory.
    pub files: u64,
    /// Total size of the published regular files in bytes.
    pub bytes: u64,
}

/// Flags that can independently stop an extraction.
#[derive(Clone, Copy)]
pub struct ExtractCancel<'a> {
    shutdown: &'a AtomicBool,
    session: Option<&'a AtomicBool>,
}

impl<'a> ExtractCancel<'a> {
    pub fn new(shutdown: &'a AtomicBool, session: Option<&'a AtomicBool>) -> Self {
        Self { shutdown, session }
    }

    pub fn is_cancelled(self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
            || self
                .session
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }
}

impl<'a> From<&'a AtomicBool> for ExtractCancel<'a> {
    fn from(flag: &'a AtomicBool) -> Self {
        Self::new(flag, None)
    }
}

/// Extracts a ZIP, 7z or RAR into a new or empty directory.
pub fn extract(
    archive: &Path,
    dest: &Path,
    progress: ProgressSink,
    cancel: &AtomicBool,
) -> Result<ExtractReport, InstallError> {
    extract_with_limits(archive, dest, progress, cancel, MOD_LIMITS)
}

/// Extracts into a new or empty directory using the caller's archive limits.
pub fn extract_with_limits(
    archive: &Path,
    dest: &Path,
    progress: ProgressSink,
    cancel: &AtomicBool,
    limits: ExtractLimits,
) -> Result<ExtractReport, InstallError> {
    extract_with_limits_and_cancel(archive, dest, progress, cancel.into(), limits)
}

/// Extracts within the caller's archive limits and observes both cancellation flags.
pub fn extract_with_limits_and_cancel(
    archive: &Path,
    dest: &Path,
    progress: ProgressSink,
    cancel: ExtractCancel<'_>,
    limits: ExtractLimits,
) -> Result<ExtractReport, InstallError> {
    extract_inner(archive, dest, progress, cancel, false, limits)
}

/// Extract an archive or stage a standalone mod file accepted by the game.
pub fn extract_for_game(
    archive: &Path,
    dest: &Path,
    progress: ProgressSink,
    cancel: &AtomicBool,
    game: &GameDef,
) -> Result<ExtractReport, InstallError> {
    extract_for_game_with_cancel(archive, dest, progress, cancel.into(), game)
}

/// Extract or stage a mod while observing both shutdown and session cancellation.
pub fn extract_for_game_with_cancel(
    archive: &Path,
    dest: &Path,
    progress: ProgressSink,
    cancel: ExtractCancel<'_>,
    game: &GameDef,
) -> Result<ExtractReport, InstallError> {
    let extension = archive
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let raw = matches!(
        (game.id.as_str(), extension.as_str()),
        ("baldursgate3", "pak")
            | ("thesims4", "package" | "ts4script")
            | (
                "oblivionremastered",
                "esp" | "esm" | "bsa" | "pak" | "ucas" | "utoc"
            )
    );
    let mut limits = MOD_LIMITS;
    if raw {
        limits.expanded_bytes = u64::MAX;
    }
    extract_inner(archive, dest, progress, cancel, raw, limits)
}

fn extract_inner(
    archive: &Path,
    dest: &Path,
    progress: ProgressSink,
    cancel: ExtractCancel<'_>,
    raw: bool,
    limits: ExtractLimits,
) -> Result<ExtractReport, InstallError> {
    cancelled(cancel)?;
    let mut input = File::open(archive).map_err(|e| InstallError::io(archive, e))?;
    let mut header = Vec::with_capacity(8);
    (&mut input)
        .take(8)
        .read_to_end(&mut header)
        .map_err(|e| InstallError::io(archive, e))?;
    let format = if raw {
        Format::Raw
    } else if header.starts_with(b"PK\x03\x04") || header.starts_with(b"PK\x05\x06") {
        Format::Zip
    } else if header.starts_with(b"7z\xBC\xAF\x27\x1C") {
        Format::SevenZip
    } else if header.starts_with(b"Rar!\x1A\x07\x00") || header.starts_with(b"Rar!\x1A\x07\x01\x00")
    {
        Format::Rar
    } else {
        return Err(InstallError::UnsupportedArchive(archive.to_path_buf()));
    };
    input.rewind().map_err(|e| InstallError::io(archive, e))?;
    let temporary = paths::temporary_sibling(dest)?;
    let mut output = Extraction::new(temporary.path(), cancel, limits);
    let reporter = match format {
        Format::Zip => zip::extract(input, &mut output, progress)?,
        Format::SevenZip => extract_7z(input, &mut output, progress)?,
        Format::Rar => match rar::extract(input, &mut output, progress.clone()) {
            Ok(reporter) => reporter,
            Err(error @ InstallError::SolidRar4) => {
                drop(temporary);
                return seven_zip::extract(archive, dest, progress, cancel, limits, error);
            }
            Err(error) => return Err(error),
        },
        Format::Raw => {
            let name = archive
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| InstallError::UnsafePath(archive.to_path_buf()))?;
            output.file(name, &mut input)?;
            let mut reporter = Reporter::new(progress, "Preparing mod file", Some(1));
            reporter.advance(name.into());
            reporter
        }
    };
    cancelled(cancel)?;
    let report = output.report;
    paths::publish(temporary, dest)?;
    reporter.finish();
    Ok(report)
}

enum Format {
    Raw,
    Zip,
    SevenZip,
    Rar,
}

struct Extraction<'a> {
    root: &'a Path,
    cancel: ExtractCancel<'a>,
    directories: HashMap<String, String>,
    files: HashMap<String, String>,
    report: ExtractReport,
    budget: ExtractionBudget,
}

struct ExtractionBudget {
    limits: ExtractLimits,
    remaining_bytes: u64,
    entries: usize,
    name_bytes: usize,
    output_path_bytes: usize,
    file_remaining: Option<u64>,
}

impl ExtractionBudget {
    fn check_entry_count(&self, count: usize) -> Result<(), InstallError> {
        if count > self.limits.entries {
            return Err(InstallError::ArchiveEntryLimit {
                limit: self.limits.entries,
            });
        }
        Ok(())
    }

    fn entry(&mut self, name: &str) -> Result<(), InstallError> {
        self.check_entry_count(self.entries + 1)?;
        self.entries += 1;
        self.name_bytes += name.len();
        if self.name_bytes > PATH_BYTES_LIMIT {
            return Err(InstallError::ArchiveNameLimit);
        }
        Ok(())
    }

    fn output_path(&mut self, count: usize, path: &str, key: &str) -> Result<(), InstallError> {
        self.check_entry_count(count)?;
        // The index keeps both spellings. Include implicit parent paths so
        // deeply nested names cannot magnify the size of the index.
        self.output_path_bytes += path.len().max(key.len());
        if self.output_path_bytes > PATH_BYTES_LIMIT {
            return Err(InstallError::ArchiveNameLimit);
        }
        Ok(())
    }

    fn expanded(&mut self, count: usize) -> Result<(), InstallError> {
        if let Some((remaining, (name, limit))) =
            self.file_remaining.as_mut().zip(self.limits.root_file)
        {
            *remaining = remaining
                .checked_sub(count as u64)
                .ok_or(InstallError::ArchiveFileLimit { name, limit })?;
        }
        self.remaining_bytes = self.remaining_bytes.checked_sub(count as u64).ok_or(
            InstallError::ArchiveExpandedLimit {
                limit: self.limits.expanded_bytes,
            },
        )?;
        Ok(())
    }
}

impl<'a> Extraction<'a> {
    fn new(root: &'a Path, cancel: ExtractCancel<'a>, limits: ExtractLimits) -> Self {
        Self {
            root,
            cancel,
            directories: HashMap::new(),
            files: HashMap::new(),
            report: ExtractReport::default(),
            budget: ExtractionBudget {
                limits,
                remaining_bytes: limits.expanded_bytes,
                entries: 0,
                name_bytes: 0,
                output_path_bytes: 0,
                file_remaining: None,
            },
        }
    }

    fn directory(&mut self, name: &str) -> Result<(), InstallError> {
        let relative = paths::relative_or_empty(name)?;
        self.directory_path(&relative)?;
        Ok(())
    }

    fn directory_path(&mut self, relative: &str) -> Result<String, InstallError> {
        let mut canonical = String::new();
        for part in relative.split('/').filter(|part| !part.is_empty()) {
            let candidate = paths::join(&canonical, part);
            let key = candidate.to_lowercase();
            if let Some(existing) = self.directories.get(&key) {
                canonical.clone_from(existing);
            } else {
                if self.files.contains_key(&key) {
                    return Err(InstallError::DuplicateDestination(candidate));
                }
                self.budget.output_path(
                    self.directories.len() + self.files.len() + 1,
                    &candidate,
                    &key,
                )?;
                let path = self.root.join(&candidate);
                fs::create_dir(&path).map_err(|e| InstallError::io(&path, e))?;
                self.directories.insert(key, candidate.clone());
                canonical = candidate;
            }
        }
        Ok(canonical)
    }

    fn prepare_file(&mut self, name: &str) -> Result<(String, bool), InstallError> {
        cancelled(self.cancel)?;
        let relative = paths::relative(name)?;
        let (parent, leaf) = relative.rsplit_once('/').unwrap_or(("", &relative));
        let canonical = paths::join(&self.directory_path(parent)?, leaf);
        let key = canonical.to_lowercase();
        if self.directories.contains_key(&key) {
            return Err(InstallError::DuplicateDestination(canonical));
        }
        if let Some(existing) = self.files.get(&key) {
            self.report.warnings.push(format!(
                "Archive entry {name:?} replaced an earlier entry at {existing:?}"
            ));
            return Ok((existing.clone(), true));
        }
        self.budget.output_path(
            self.directories.len() + self.files.len() + 1,
            &canonical,
            &key,
        )?;
        self.files.insert(key, canonical.clone());
        self.report.files += 1;
        Ok((canonical, false))
    }

    fn write_file(
        &mut self,
        name: &str,
        write: impl FnOnce(&mut File, &Path, &mut ExtractionBudget) -> Result<u64, InstallError>,
    ) -> Result<(), InstallError> {
        let (canonical, replace) = self.prepare_file(name)?;
        let path = self.root.join(canonical);
        if replace {
            let metadata = fs::symlink_metadata(&path).map_err(|e| InstallError::io(&path, e))?;
            if !metadata.is_file() || paths::is_link(&metadata) {
                return Err(InstallError::UnsafePath(path));
            }
            // Keep create_new for every write. An untracked filesystem alias
            // must never make a different destination eligible for replacement.
            self.report.bytes = self
                .report
                .bytes
                .checked_sub(metadata.len())
                .ok_or_else(|| InstallError::UnsafePath(path.clone()))?;
            fs::remove_file(&path).map_err(|e| InstallError::io(&path, e))?;
        }
        self.write_new_file(&path, write)
    }

    fn write_new_file(
        &mut self,
        path: &Path,
        write: impl FnOnce(&mut File, &Path, &mut ExtractionBudget) -> Result<u64, InstallError>,
    ) -> Result<(), InstallError> {
        let mut file = File::create_new(path).map_err(|e| InstallError::io(path, e))?;
        self.budget.file_remaining = self.budget.limits.root_file.and_then(|(name, limit)| {
            let relative = path.strip_prefix(self.root).ok()?.to_str()?;
            relative.eq_ignore_ascii_case(name).then_some(limit)
        });
        self.report.bytes += write(&mut file, path, &mut self.budget)?;
        self.budget.file_remaining = None;
        Ok(())
    }

    fn file(&mut self, name: &str, reader: &mut dyn Read) -> Result<(), InstallError> {
        let cancel = self.cancel;
        self.write_file(name, |output, path, budget| {
            copy(reader, output, path, cancel, budget)
        })
    }
}

fn copy(
    reader: &mut dyn Read,
    output: &mut dyn Write,
    path: &Path,
    cancel: ExtractCancel<'_>,
    budget: &mut ExtractionBudget,
) -> Result<u64, InstallError> {
    let mut buffer = [0; 64 * 1024];
    let mut bytes = 0;
    loop {
        cancelled(cancel)?;
        let read_size = budget
            .file_remaining
            .unwrap_or(u64::MAX)
            .min(budget.remaining_bytes)
            .saturating_add(1)
            .min(buffer.len() as u64);
        let count = match reader.read(&mut buffer[..read_size as usize]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result.map_err(|e| InstallError::io(path, e))?,
        };
        if count == 0 {
            return Ok(bytes);
        }
        budget.expanded(count)?;
        output
            .write_all(&buffer[..count])
            .map_err(|e| InstallError::io(path, e))?;
        bytes += count as u64;
    }
}

fn cancelled(cancel: ExtractCancel<'_>) -> Result<(), InstallError> {
    if cancel.is_cancelled() {
        return Err(InstallError::Cancelled);
    }
    Ok(())
}

fn extract_7z(
    input: File,
    output: &mut Extraction<'_>,
    progress: ProgressSink,
) -> Result<Reporter, InstallError> {
    let mut archive = ArchiveReader::new_with_limits(
        input,
        Password::empty(),
        128 * 1024,
        output.budget.limits.entries,
    )
    .map_err(seven_zip_error)?;
    let mut reporter = Reporter::new(
        progress,
        "Extracting 7z",
        Some(archive.archive().files.len() as u64),
    );
    // The decoder can visit empty entries after the compressed blocks.
    // Choose winners and directory spellings from the original header order.
    let mut last = HashMap::new();
    for entry in &archive.archive().files {
        cancelled(output.cancel)?;
        let name = entry.name();
        output.budget.entry(name)?;
        let attributes = entry.windows_attributes();
        let unix_kind = (attributes >> 16) & 0xf000;
        if entry.is_anti_item() || attributes & 0x400 != 0 || unix_kind == 0xa000 {
            return Err(InstallError::UnsafePath(name.into()));
        }
        if entry.is_directory() {
            output.directory(name)?;
        } else {
            let (canonical, _) = output.prepare_file(name)?;
            last.insert(canonical, std::ptr::from_ref(entry));
        }
    }
    let mut winners: HashMap<_, _> = last
        .into_iter()
        .map(|(path, entry)| (entry, path))
        .collect();
    let cancel = output.cancel;
    let mut failure = None;
    let decoded = archive.for_each_entries(|entry, reader| {
        let name = entry.name();
        let result = cancelled(cancel).and_then(|()| {
            if let Some(relative) = winners.remove(&std::ptr::from_ref(entry)) {
                let path = output.root.join(relative);
                output.write_new_file(&path, |file, path, budget| {
                    copy(reader, file, path, cancel, budget)
                })
            } else {
                // Solid streams and CRC checks still need skipped payloads read.
                copy(
                    reader,
                    &mut io::sink(),
                    Path::new(name),
                    cancel,
                    &mut output.budget,
                )?;
                Ok(())
            }
        });
        if let Err(error) = result {
            failure = Some(error);
            // An error stops all blocks. Returning false only stops the current block.
            return Err(sevenz_rust2::Error::Other("extraction stopped".into()));
        }
        reporter.advance(name.to_owned());
        Ok(true)
    });
    if let Some(error) = failure {
        return Err(error);
    }
    decoded.map_err(seven_zip_error)?;
    if !winners.is_empty() {
        return Err(sevenz_rust2::Error::Other("missing 7z file data".into()).into());
    }
    Ok(reporter)
}

fn seven_zip_error(error: sevenz_rust2::Error) -> InstallError {
    match error {
        sevenz_rust2::Error::MaxMemLimited { .. } => InstallError::ArchiveMemoryLimit,
        sevenz_rust2::Error::EntryLimitExceeded { max, .. } => {
            InstallError::ArchiveEntryLimit { limit: max }
        }
        other => other.into(),
    }
}
