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
    // Each download job writes a uniquely named partial that only that job
    // knows, and nothing resumes them after a restart. Another session on the
    // same data folder (possible on Linux) may still own a recent one, so
    // only partials untouched for a week are treated as abandoned.
    for game in children(&paths.root.join("downloads")) {
        for entry in children(&game.path()) {
            let name = entry.file_name();
            if name.to_str().is_some_and(download_partial_name)
                && entry.metadata().is_ok_and(|meta| meta.is_file() && untouched_for(&meta, ABANDONED_PARTIAL))
            {
                remove(&entry.path(), false);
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
fn download_partial_name(name: &str) -> bool {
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
        for path in [
            &saved, &legacy, &staged, &old_temp, &install, &installed, &game,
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
        let archive = downloads.join("mod.zip");
        let lookalike = downloads.join(".hearth-short.part");
        for path in [&abandoned, &recent, &archive, &lookalike] {
            fs::write(path, b"test").unwrap();
        }
        let week_ago = std::time::SystemTime::now() - ABANDONED_PARTIAL - std::time::Duration::from_secs(60);
        for path in [&abandoned, &archive, &lookalike] {
            fs::File::options().write(true).open(path).unwrap().set_modified(week_ago).unwrap();
        }

        cleanup(&paths);

        assert!(!abandoned.exists());
        // A recent partial may belong to another live session.
        assert!(recent.exists() && archive.exists() && lookalike.exists());
        for path in [&saved, &legacy, &installed, &game] {
            assert_eq!(fs::read(path.join("payload")).unwrap(), b"test");
        }
        for path in [&staged, &old_temp, &install, &partial_pointer] {
            assert!(!path.exists());
        }
    }
}
