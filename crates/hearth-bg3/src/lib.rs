//! Baldur's Gate 3 PAK metadata and Public-profile load order.

mod pak;
mod settings;

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub use settings::LoadOrder;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Couldn't read or write {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("Couldn't read {path}: {message}")]
    Invalid { path: PathBuf, message: String },
    #[error("That mod is no longer available in the Baldur's Gate 3 Mods folder")]
    UnknownModule,
    #[error("More than one package provides the same mod ID. Disable the extra copy and try again.")]
    DuplicateModule,
}

#[derive(Debug, Clone)]
pub struct Module {
    pub id: Uuid,
    pub name: String,
    pub folder: String,
    pub version: String,
    pub publish_handle: String,
    pub md5: String,
    pub dependencies: Vec<Dependency>,
}

#[derive(Debug, Clone)]
pub struct Dependency {
    pub id: Uuid,
    pub name: String,
    pub folder: String,
}

#[derive(Debug, Clone)]
pub struct Package {
    pub file: String,
    pub modules: Vec<Module>,
    pub requires_extender: bool,
}

impl Package {
    pub fn read(path: &Path) -> Result<Self, Error> {
        let contents = pak::metadata(path).map_err(|source| io_error(path, source))?;
        let modules = contents.modules.iter()
            .map(|xml| settings::read_module(path, xml))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            file: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            modules,
            requires_extender: contents.requires_extender,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub key: String,
    pub name: String,
    pub active: bool,
    pub locked: bool,
    pub missing_dependencies: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Problem {
    pub file: String,
    pub code: &'static str,
    pub detail: String,
}

/// The flat Mods directory may also contain packages installed by the game.
/// Broken packages remain visible as warnings and do not prevent reading
/// or reordering valid packages.
#[derive(Default)]
pub struct Inventory {
    packages: Vec<Package>,
    problems: Vec<Problem>,
}

impl Inventory {
    pub fn scan(directory: &Path) -> Result<Self, Error> {
        let children = match fs::read_dir(directory) {
            Ok(children) => children,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(io_error(directory, error)),
        };
        let mut paths = Vec::new();
        for entry in children {
            let entry = entry.map_err(|source| io_error(directory, source))?;
            // Cloud folders and managed hardlinks appear as regular files.
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pak"))
                && entry.file_type().is_ok_and(|kind| kind.is_file())
            {
                paths.push(path);
            }
        }
        paths.sort();
        let mut inventory = Self::default();
        for path in paths {
            match Package::read(&path) {
                Ok(package) => inventory.packages.push(package),
                Err(error) => inventory.problems.push(Problem {
                    code: "bg3-unreadable-package",
                    file: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    detail: format!("{error}. Download a fresh copy or remove this package before playing."),
                }),
            }
        }
        Ok(inventory)
    }

    pub fn modules_for_files(&self, files: &HashSet<String>) -> HashSet<Uuid> {
        self.packages.iter()
            .filter(|package| files.contains(&package.file.to_lowercase()))
            .flat_map(|package| package.modules.iter().map(|module| module.id))
            .collect()
    }

    pub fn entries(&self, order: &LoadOrder) -> Vec<Entry> {
        let modules = self.unique_modules();
        let active: HashSet<_> = order.modules.iter().map(|module| module.id).collect();
        let mut entries = Vec::new();
        let view = |module: &Module| Entry {
            key: module.id.to_string(),
            name: module.name.clone(),
            active: active.contains(&module.id),
            locked: false,
            missing_dependencies: missing(module, &active),
        };
        for module in &order.modules {
            if let Some(module) = modules.get(&module.id) {
                entries.push(view(module));
            }
        }
        for part in &self.packages {
            for module in &part.modules {
                if !active.contains(&module.id) && modules.contains_key(&module.id) {
                    entries.push(view(module));
                }
            }
            if part.modules.is_empty() {
                entries.push(Entry {
                    key: format!("override:{}", part.file),
                    name: part.file.clone(),
                    active: true,
                    locked: true,
                    missing_dependencies: Vec::new(),
                });
            }
        }
        entries
    }

    pub fn problems(&self, order: &LoadOrder, extender_installed: bool) -> Vec<Problem> {
        let active: HashSet<_> = order.modules.iter().map(|module| module.id).collect();
        let counts = self.module_counts();
        let mut problems = self.problems.clone();
        for package in &self.packages {
            for module in &package.modules {
                if counts[&module.id] > 1 {
                    problems.push(Problem {
                        file: package.file.clone(),
                        code: "bg3-duplicate-module",
                        detail: format!("More than one package installs {}. Remove the extra copy from Mods before starting the game.", module.name),
                    });
                }
                if !active.contains(&module.id) {
                    continue;
                }
                let missing = missing(module, &active);
                if !missing.is_empty() {
                    problems.push(Problem {
                        file: package.file.clone(),
                        code: "bg3-missing-dependency",
                        detail: format!("{} needs {}. Install and enable the required mods in Load order, or disable {}.", module.name, missing.join(", "), module.name),
                    });
                }
            }
            if !extender_installed && package.requires_extender
                && (package.modules.is_empty() || package.modules.iter().any(|module| active.contains(&module.id)))
            {
                problems.push(Problem {
                    file: package.file.clone(),
                    code: "bg3-extender-missing",
                    detail: format!("{} uses Script Extender. Install Baldur’s Gate 3 Script Extender, then deploy mods again.", package.file),
                });
            }
        }
        problems
    }

    fn module_counts(&self) -> HashMap<Uuid, usize> {
        let mut counts = HashMap::new();
        for module in self.packages.iter().flat_map(|package| &package.modules) {
            *counts.entry(module.id).or_insert(0) += 1;
        }
        counts
    }

    fn unique_modules(&self) -> HashMap<Uuid, &Module> {
        let counts = self.module_counts();
        self.packages.iter().flat_map(|package| &package.modules)
            .filter(|module| counts[&module.id] == 1)
            .map(|module| (module.id, module))
            .collect()
    }
}

fn missing(module: &Module, active: &HashSet<Uuid>) -> Vec<String> {
    module.dependencies.iter()
        .filter(|dependency| !active.contains(&dependency.id) && !settings::is_base_module(dependency.id, &dependency.folder))
        .map(|dependency| dependency.name.clone())
        .collect()
}

fn io_error(path: &Path, source: io::Error) -> Error {
    Error::Io { path: path.to_path_buf(), source }
}

#[cfg(test)]
mod tests;
