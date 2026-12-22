use crate::collections::archive::{POINTER_PREFIX, current_generation, generation_name};
use hearth_core::AppPaths;
use std::fs::{self, DirEntry};
use std::io::ErrorKind;
use std::path::Path;

// Startup runs after the single-instance plugin has taken ownership.
pub(crate) fn cleanup(paths: &AppPaths) {
    if !owned_dir(&paths.root) {
        return;
    }
    let temp = paths.temp();
    if owned_dir(&temp) {
        for cache in children(&temp.join("collections")) {
            if owned_dir(&cache.path()) {
                clean_collection(&cache.path());
            }
        }
        // Mods that Ask Hearth looked into. It unpacks them again if needed.
        let samples = temp.join("assistant");
        if owned_dir(&samples) {
            remove(&samples, true);
        }
    }
    // Custom staging roots can be anywhere, including inside the game.
    // Only visit the built-in locations under Hearth's own data directory.
    for game in children(&paths.root.join("mods")) {
        if owned_dir(&game.path()) {
            let work = game.path().join(".hearth-tmp");
            if owned_dir(&work) {
                remove(&work, true);
            }
        }
    }
    // Another session sharing the data folder can own a partial even when
    // paused for more than a week. Keep partials if ownership is uncertain.
    let saved_paths = match crate::downloads::saved_download_paths(&paths.root.join("downloads.json")) {
        Ok(paths) => paths,
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                tracing::warn!(%error, "couldn't check which partial downloads are still in use");
            }
            return;
        }
    };
    for game in children(&paths.root.join("downloads")) {
        for entry in children(&game.path()) {
            let name = entry.file_name();
            let path = entry.path();
            if name.to_str().is_some_and(download_partial_name)
                && entry.metadata().is_ok_and(|meta| meta.is_file() && untouched_for(&meta, ABANDONED_PARTIAL))
                && path.canonicalize().is_ok_and(|path| !saved_paths.contains(&path))
            {
                remove(&path, false);
            }
        }
    }
}

const ABANDONED_PARTIAL: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

fn untouched_for(meta: &fs::Metadata, age: std::time::Duration) -> bool {
    meta.modified()
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|elapsed| elapsed >= age)
}

/// `.hearth-<16 random alphanumerics>.part`, as written by hearth-download.
pub(crate) fn download_partial_name(name: &str) -> bool {
    name.strip_prefix(".hearth-")
        .and_then(|rest| rest.strip_suffix(".part"))
        .is_some_and(|random| {
            random.len() == 16 && random.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

fn clean_collection(cache: &Path) {
    let current = current_generation(cache);
    for entry in children(cache) {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let path = entry.path();
        if generation_name(name)
            && current
                .as_ref()
                .is_ok_and(|current| current.as_ref() != Some(&path))
            && owned_dir(&path)
        {
            remove(&path, true);
        } else if temporary_name(name, ".tmp") || temporary_name(name, POINTER_PREFIX) {
            if owned_dir(&path) {
                remove(&path, true);
            } else if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                remove(&path, false);
            }
        }
    }
}

fn temporary_name(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix).is_some_and(|suffix| {
        suffix.len() == 6 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

fn children(path: &Path) -> impl Iterator<Item = DirEntry> {
    let entries = if owned_dir(path) {
        fs::read_dir(path).ok()
    } else {
        None
    };
    entries.into_iter().flatten().filter_map(Result::ok)
}

fn owned_dir(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    metadata.is_dir()
}

fn remove(path: &Path, directory: bool) {
    let result = if directory {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    if let Err(error) = result
        && error.kind() != ErrorKind::NotFound
    {
        tracing::warn!(%error, "couldn't remove abandoned Hearth temporary work");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_only_removes_abandoned_work_in_hearth_data() {
        let sandbox = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(sandbox.path().join("app-data"));
        let cache = paths.temp().join("collections").join("test-1");
        let current = ".hearth-collection-0123456789abcdef";
        let saved = cache.join(current).join("x");
        let legacy = cache.join("x");
        let staged = cache.join(".hearth-collection-fedcba9876543210");
        let old_temp = cache.join(".tmpABC123");
        let staging = paths.root.join("mods").join("skyrimse");
        let install = staging.join(".hearth-tmp").join("broken-install");
        let installed = staging.join("published-mod");
        let game = sandbox.path().join("game").join(".hearth-tmp");
        let sample = paths.temp().join("assistant").join("chat").join("mod-1");
        for path in [
            &saved, &legacy, &staged, &old_temp, &install, &installed, &game, &sample,
        ] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("payload"), b"test").unwrap();
        }
        fs::write(cache.join("current"), current).unwrap();
        let partial_pointer = cache.join(".hearth-current-ABC123");
        fs::write(&partial_pointer, b"partial").unwrap();

        let downloads = paths.root.join("downloads").join("skyrimse");
        fs::create_dir_all(&downloads).unwrap();
        let abandoned = downloads.join(".hearth-AbC123dEf456GhI7.part");
        let recent = downloads.join(".hearth-ZyX987wVu654TsR3.part");
        let paused = downloads.join(".hearth-QwE123rTy456UiO7.part");
        let legacy_partial = downloads.join(".hearth-EwQ321yTr654OiU7.part");
        let interrupted = downloads.join(".hearth-MnB098vCx765ZaS4.part");
        let archive = downloads.join("mod.zip");
        let lookalike = downloads.join(".hearth-short.part");
        for path in [&abandoned, &recent, &paused, &legacy_partial, &interrupted, &archive, &lookalike] {
            fs::write(path, b"test").unwrap();
        }
        let week_ago = std::time::SystemTime::now() - ABANDONED_PARTIAL - std::time::Duration::from_secs(60);
        for path in [&abandoned, &paused, &legacy_partial, &interrupted, &archive, &lookalike] {
            fs::File::options().write(true).open(path).unwrap().set_modified(week_ago).unwrap();
        }

        let records = serde_json::json!({
            "next_id": 3,
            "items": {
                "1": {
                    "id": 1, "name": "paused.zip", "state": "paused",
                    "received": 4, "installed": false,
                    "partial_path": downloads.join("..").join("skyrimse").join(paused.file_name().unwrap())
                },
                "2": {
                    "id": 2, "name": "legacy.zip", "state": "paused",
                    "received": 4, "installed": false, "path": legacy_partial
                },
                "3": {
                    "id": 3, "name": "interrupted.zip", "state": "failed",
                    "received": 4, "installed": false, "partial_path": interrupted
                }
            }
        });
        fs::write(paths.root.join("downloads.json"), records.to_string()).unwrap();
        cleanup(&paths);

        assert!(!abandoned.exists());
        // A failed record never resumes, so it doesn't keep its partial alive.
        assert!(!interrupted.exists());
        assert!(paused.exists() && legacy_partial.exists());
        // A recent partial may belong to another live session.
        assert!(recent.exists() && archive.exists() && lookalike.exists());
        for path in [&saved, &legacy, &installed, &game] {
            assert_eq!(fs::read(path.join("payload")).unwrap(), b"test");
        }
        for path in [&staged, &old_temp, &install, &partial_pointer, &sample] {
            assert!(!path.exists());
        }
    }

    #[test]
    fn startup_keeps_old_partials_if_the_download_records_cannot_be_read() {
        let sandbox = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(sandbox.path().join("app-data"));
        let downloads = paths.root.join("downloads/skyrimse");
        fs::create_dir_all(&downloads).unwrap();
        let partial = downloads.join(".hearth-AbC123dEf456GhI7.part");
        let file = fs::File::create(&partial).unwrap();
        file.set_modified(std::time::SystemTime::now() - 2 * ABANDONED_PARTIAL).unwrap();
        drop(file);

        cleanup(&paths);
        assert!(partial.is_file());

        fs::write(paths.root.join("downloads.json"), b"{\"items\":").unwrap();
        cleanup(&paths);
        assert!(partial.is_file());
    }
}
