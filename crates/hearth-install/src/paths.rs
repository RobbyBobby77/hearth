use crate::{InstallError, PlannedFile};
use std::fs::{self, DirEntry, Metadata};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub(crate) fn read_metadata(
    path: &Path,
    name: &'static str,
    limit: u64,
) -> Result<Vec<u8>, InstallError> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|error| InstallError::io(path, error))?;
    if bytes.len() as u64 > limit {
        return Err(InstallError::MetadataTooLarge { name, limit });
    }
    Ok(bytes)
}

pub(crate) fn relative(text: &str) -> Result<String, InstallError> {
    let path = relative_or_empty(text)?;
    if path.is_empty() {
        return Err(InstallError::UnsafePath(text.into()));
    }
    Ok(path)
}

pub(crate) fn relative_or_empty(text: &str) -> Result<String, InstallError> {
    if text.starts_with(['/', '\\']) {
        return Err(InstallError::UnsafePath(text.into()));
    }
    let mut components = Vec::new();
    for part in text.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        let part = part.trim_end_matches(['.', ' ']);
        if part.is_empty()
            || part
                .chars()
                .any(|ch| ch.is_control() || "<>:\"|?*".contains(ch))
            || reserved_device(part)
        {
            return Err(InstallError::UnsafePath(text.into()));
        }
        components.push(part);
    }
    Ok(components.join("/"))
}

fn reserved_device(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

pub(crate) fn is_junk(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "fomod" | "__macosx" | ".ds_store" | "thumbs.db"
    )
}

pub(crate) fn is_link(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 // Reparse point.
    }
    #[cfg(not(windows))]
    false
}

pub(crate) fn entries(path: &Path) -> Result<Vec<DirEntry>, InstallError> {
    let mut entries: Vec<_> = fs::read_dir(path)
        .and_then(Iterator::collect)
        .map_err(|e| InstallError::io(path, e))?;
    entries.sort_by_key(DirEntry::file_name);
    Ok(entries)
}

/// Finds a single path component without following links or junctions.
pub(crate) fn child(parent: &Path, name: &str) -> Result<Option<PathBuf>, InstallError> {
    let mut matching = None;
    for entry in entries(parent)? {
        let actual = entry.file_name();
        if actual.to_string_lossy().to_lowercase() != name.to_lowercase() {
            continue;
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|e| InstallError::io(&path, e))?;
        if is_link(&metadata) {
            return Err(InstallError::UnsafePath(path));
        }
        if actual == name {
            return Ok(Some(path));
        }
        if matching.replace(path).is_some() {
            return Err(InstallError::DuplicateDestination(
                parent.join(name).display().to_string(),
            ));
        }
    }
    Ok(matching)
}

pub(crate) fn find(base: &Path, relative: &str) -> Result<PathBuf, InstallError> {
    let mut path = base.to_path_buf();
    for part in relative.split('/').filter(|part| !part.is_empty()) {
        path = child(&path, part)?
            .ok_or_else(|| InstallError::io(path.join(part), ErrorKind::NotFound.into()))?;
    }
    Ok(path)
}

pub(crate) fn files(root: &Path) -> Result<Vec<PlannedFile>, InstallError> {
    let mut files = Vec::new();
    let mut pending = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        for entry in entries(&dir)? {
            let src = entry.path();
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| InstallError::UnsafePath(src.clone()))?;
            if is_junk(&name) {
                continue;
            }
            let metadata = fs::symlink_metadata(&src).map_err(|e| InstallError::io(&src, e))?;
            if is_link(&metadata) {
                continue;
            }
            let dst = join(&prefix, &relative(&name)?);
            if metadata.is_dir() {
                pending.push((src, dst));
            } else if metadata.is_file() {
                files.push(PlannedFile { src, dst });
            }
        }
    }
    files.sort_by(|left, right| left.dst.cmp(&right.dst));
    Ok(files)
}

pub(crate) fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    }
}

pub(crate) fn create_parent(path: &Path) -> Result<(), InstallError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| InstallError::io(parent, e))?;
    }
    Ok(())
}

pub(crate) fn temporary_sibling(destination: &Path) -> Result<TempDir, InstallError> {
    if destination.file_name().is_none() {
        return Err(InstallError::UnsafePath(destination.to_path_buf()));
    }
    create_parent(destination)?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    tempfile::Builder::new()
        .prefix(".hearth-install-")
        .tempdir_in(parent)
        .map_err(|e| InstallError::io(parent, e))
}

pub(crate) fn publish(temporary: TempDir, destination: &Path) -> Result<(), InstallError> {
    let exists = match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if !metadata.is_dir() || is_link(&metadata) || !entries(destination)?.is_empty() {
                return Err(InstallError::DestinationExists(destination.to_path_buf()));
            }
            true
        }
        Err(error) if error.kind() == ErrorKind::NotFound => false,
        Err(error) => return Err(InstallError::io(destination, error)),
    };
    // Windows cannot rename a directory over another directory, even if it is empty.
    if cfg!(windows) && exists {
        fs::remove_dir(destination).map_err(|e| InstallError::io(destination, e))?;
    }
    if let Err(error) = fs::rename(temporary.path(), destination) {
        if cfg!(windows) && exists {
            let _ = fs::create_dir(destination);
        }
        return Err(InstallError::io(destination, error));
    }
    // Disarm TempDir cleanup now that ownership has transferred to the caller.
    let _ = temporary.keep();
    Ok(())
}
