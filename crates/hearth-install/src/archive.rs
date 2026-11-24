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
mod zip;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractReport {
    pub warnings: Vec<String>,
    /// Number of regular files in the published directory.
    pub files: u64,
    /// Total size of the published regular files in bytes.
    pub bytes: u64,
}

/// Extracts a ZIP, 7z or RAR into a new or empty directory.
pub fn extract(
    archive: &Path,
    dest: &Path,
    progress: ProgressSink,
    cancel: &AtomicBool,
) -> Result<ExtractReport, InstallError> {
    extract_inner(archive, dest, progress, cancel, false)
}

/// Extract an archive or stage a standalone mod file accepted by the game.
pub fn extract_for_game(
    archive: &Path,
    dest: &Path,
    progress: ProgressSink,
    cancel: &AtomicBool,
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
            | ("oblivionremastered", "esp" | "esm" | "bsa" | "pak" | "ucas" | "utoc")
    );
    extract_inner(archive, dest, progress, cancel, raw)
}

fn extract_inner(
    archive: &Path,
    dest: &Path,
    progress: ProgressSink,
    cancel: &AtomicBool,
    raw: bool,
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
    let mut output = Extraction {
        root: temporary.path(),
        cancel,
        directories: HashMap::new(),
        files: HashMap::new(),
        report: ExtractReport::default(),
    };
    let reporter = match format {
        Format::Zip => zip::extract(input, &mut output, progress)?,
        Format::SevenZip => extract_7z(input, &mut output, progress)?,
        Format::Rar => rar::extract(archive, &mut output, progress)?,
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
    cancel: &'a AtomicBool,
    directories: HashMap<String, String>,
    files: HashMap<String, String>,
    report: ExtractReport,
}

impl Extraction<'_> {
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
        self.files.insert(key, canonical.clone());
        self.report.files += 1;
        Ok((canonical, false))
    }

    fn write_file(
        &mut self,
        name: &str,
        write: impl FnOnce(&mut File, &Path) -> Result<u64, InstallError>,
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
        write: impl FnOnce(&mut File, &Path) -> Result<u64, InstallError>,
    ) -> Result<(), InstallError> {
        let mut file = File::create_new(path).map_err(|e| InstallError::io(path, e))?;
        self.report.bytes += write(&mut file, path)?;
        Ok(())
    }

    fn file(&mut self, name: &str, reader: &mut dyn Read) -> Result<(), InstallError> {
        let cancel = self.cancel;
        self.write_file(name, |output, path| copy(reader, output, path, cancel))
    }
}

fn copy(
    reader: &mut dyn Read,
    output: &mut dyn Write,
    path: &Path,
    cancel: &AtomicBool,
) -> Result<u64, InstallError> {
    let mut buffer = [0; 64 * 1024];
    let mut bytes = 0;
    loop {
        cancelled(cancel)?;
        let count = match reader.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result.map_err(|e| InstallError::io(path, e))?,
        };
        if count == 0 {
            return Ok(bytes);
        }
        output
            .write_all(&buffer[..count])
            .map_err(|e| InstallError::io(path, e))?;
        bytes += count as u64;
    }
}

fn cancelled(cancel: &AtomicBool) -> Result<(), InstallError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(InstallError::Cancelled);
    }
    Ok(())
}

fn extract_7z(
    input: File,
    output: &mut Extraction<'_>,
    progress: ProgressSink,
) -> Result<Reporter, InstallError> {
    let mut archive = ArchiveReader::new(input, Password::empty())?;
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
                output.write_new_file(&path, |file, path| copy(reader, file, path, cancel))
            } else {
                // Solid streams and CRC checks still need skipped payloads read.
                copy(reader, &mut io::sink(), Path::new(name), cancel)?;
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
    decoded?;
    if !winners.is_empty() {
        return Err(sevenz_rust2::Error::Other("missing 7z file data".into()).into());
    }
    Ok(reporter)
}
