use crate::filesystem::{self as disk, ParentGuards};
use crate::{DeployError, Result, io};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct CasePaths {
    // Existing children plus names chosen during this planning pass.
    directories: HashMap<PathBuf, CaseDirectory>,
    pub(crate) missing: BTreeMap<String, PathBuf>,
}

struct CaseDirectory {
    exists: bool,
    children: HashMap<String, PathBuf>,
}

impl CasePaths {
    pub(crate) fn resolve(
        &mut self,
        root: &Path,
        relative: &Path,
        need_parents: bool,
        guards: &ParentGuards,
    ) -> Result<PathBuf> {
        disk::validate_relative(relative)?;
        let mut path = PathBuf::new();
        for part in relative {
            let absolute = root.join(&path);
            if !self.directories.contains_key(&path) {
                let _guards = guards.guard_for_write(root, &path.join(part))?;
                let mut children = HashMap::<_, PathBuf>::new();
                let info = disk::metadata(&absolute)?;
                if let Some(info) = &info {
                    if !info.is_dir() || disk::reparse(info) {
                        return Err(DeployError::UnsafePath(absolute));
                    }
                    for entry in fs::read_dir(&absolute).map_err(|error| io(&absolute, error))? {
                        let entry = entry.map_err(|error| io(&absolute, error))?;
                        let name = PathBuf::from(entry.file_name());
                        let key = disk::key(&name);
                        children
                            .entry(key)
                            .and_modify(PathBuf::clear)
                            .or_insert(name);
                    }
                }
                // Keep ambiguous entries visible so requests for them can be rejected.
                self.directories.insert(
                    path.clone(),
                    CaseDirectory {
                        exists: info.is_some(),
                        children,
                    },
                );
            }
            let requested = Path::new(part);
            let key = disk::key(requested);
            let directory = self
                .directories
                .get_mut(&path)
                .expect("directory cache entry");
            if need_parents && !directory.exists {
                self.missing.insert(disk::key(&path), path.clone());
            }
            let actual = match directory.children.get(&key) {
                Some(name) if name.as_os_str().is_empty() => {
                    return Err(DeployError::PathCollision(absolute.join(part)));
                }
                Some(name) => name.clone(),
                None => {
                    // Detect an alias such as an NTFS 8.3 name.
                    if directory.exists && disk::metadata(&absolute.join(part))?.is_some() {
                        return Err(DeployError::PathCollision(absolute.join(part)));
                    }
                    let name = requested.to_path_buf();
                    directory.children.insert(key, name.clone());
                    name
                }
            };
            path.push(actual);
        }
        Ok(path)
    }
}
