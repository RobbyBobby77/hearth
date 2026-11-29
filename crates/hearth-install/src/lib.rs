//! Archive extraction and mod installation planning.

mod archive;
mod baldurs_gate_3;
mod elden_ring;
mod hogwarts;
pub mod fomod;
mod generic;
mod install_rules;
mod kingdom_come;
mod monster_hunter;
mod oblivion_remastered;
mod paths;
mod red_engine;
mod simple;
mod sims4;

pub use archive::{
    ExtractCancel, ExtractLimits, ExtractReport, extract, extract_for_game, extract_with_limits,
    extract_for_game_with_cancel, extract_with_limits_and_cancel, set_rar_fallback_program,
};
pub use simple::{analyze, plan_from_root, try_plan_from_root};

use hearth_core::{DeployTarget, Progress, ProgressSink};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("unsupported archive format: {0}")]
    UnsupportedArchive(PathBuf),
    #[error("invalid ZIP archive: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("invalid 7z archive: {0}")]
    SevenZip(#[from] sevenz_rust2::Error),
    #[error("RAR archive error: {0}")]
    Rar(String),
    #[error("This RAR archive is encrypted. Extract it with the password, or ask the author for an unencrypted archive.")]
    EncryptedRar,
    #[error("This RAR archive is split across multiple files. Extract all of its parts together before installing it.")]
    MultiVolumeRar,
    #[error("This mod is an old-style solid RAR archive.")]
    SolidRar4,
    #[error("{0} Hearth's 7-Zip fallback is missing. Extract this mod with 7-Zip and repackage it as a ZIP, or use a build of Hearth that includes 7-Zip.")]
    RarFallbackMissing(Box<InstallError>),
    #[error("7-Zip couldn't read this RAR archive. Extract it separately or ask the author for a ZIP or 7z.")]
    RarFallbackFailed,
    #[error("7-Zip took too long to extract this RAR archive.")]
    RarFallbackTimeout,
    #[error("This archive expands to more than the allowed {limit} bytes.")]
    ArchiveExpandedLimit { limit: u64 },
    #[error("This archive contains more than the allowed {limit} files and folders.")]
    ArchiveEntryLimit { limit: usize },
    #[error("The file and folder names in this archive are too large to process.")]
    ArchiveNameLimit,
    #[error("This archive needs more memory to unpack than Hearth allows.")]
    ArchiveMemoryLimit,
    #[error("The archive's {name} exceeds the {limit} byte limit.")]
    ArchiveFileLimit { name: &'static str, limit: u64 },
    #[error("This mod's {name} exceeds the {limit} byte limit.")]
    MetadataTooLarge { name: &'static str, limit: u64 },
    #[error("unsafe path: {0}")]
    UnsafePath(PathBuf),
    #[error("duplicate destination: {0}")]
    DuplicateDestination(String),
    #[error("destination is already populated or is not a directory: {0}")]
    DestinationExists(PathBuf),
    #[error("installation cancelled")]
    Cancelled,
    #[error("unsupported C# FOMOD installer (script.cs)")]
    UnsupportedScript,
    #[error("invalid FOMOD XML at {path}: {message}")]
    InvalidFomod { path: PathBuf, message: String },
    #[error("FOMOD module dependencies are not satisfied")]
    UnmetDependencies,
    #[error("invalid FOMOD selections: {0}")]
    InvalidSelections(String),
    #[error("the selected FOMOD files could not be routed to a supported game layout")]
    UnsupportedFomodLayout,
}

impl InstallError {
    fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // Keep the architecture's owned ModuleConfig contract.
pub enum Analysis {
    Fomod {
        config: fomod::ModuleConfig,
        base: PathBuf,
    },
    Simple {
        plan: InstallPlan,
    },
    NeedsManual {
        tree: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallPlan {
    pub files: Vec<PlannedFile>,
    pub target: DeployTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedFile {
    pub src: PathBuf,
    /// Relative to the plan's deployment target, with forward slashes.
    pub dst: String,
}

/// Builds a new staging directory and publishes it after all files are ready.
/// An existing empty directory is accepted, as is a path that does not exist.
pub fn apply_plan(
    plan: &InstallPlan,
    staging_dir: &Path,
    progress: ProgressSink,
) -> Result<(), InstallError> {
    let temporary = paths::temporary_sibling(staging_dir)?;
    let mut reporter = Reporter::new(progress, "Staging files", Some(plan.files.len() as u64));
    let mut destinations = HashSet::new();
    for file in &plan.files {
        let relative = paths::relative(&file.dst)?;
        if !destinations.insert(relative.to_lowercase()) {
            return Err(InstallError::DuplicateDestination(relative));
        }
        let source = fs::symlink_metadata(&file.src).map_err(|e| InstallError::io(&file.src, e))?;
        if !file.src.is_absolute() || !source.is_file() || paths::is_link(&source) {
            return Err(InstallError::UnsafePath(file.src.clone()));
        }
        let output = temporary.path().join(&relative);
        paths::create_parent(&output)?;
        if fs::hard_link(&file.src, &output).is_err() {
            // A Windows short-name alias can make distinct paths refer to the
            // same file. Never truncate a file linked on a previous iteration.
            let mut destination =
                fs::File::create_new(&output).map_err(|e| InstallError::io(&output, e))?;
            let mut source =
                fs::File::open(&file.src).map_err(|e| InstallError::io(&file.src, e))?;
            std::io::copy(&mut source, &mut destination)
                .map_err(|e| InstallError::io(&output, e))?;
        }
        reporter.advance(relative);
    }
    oblivion_remastered::stage_ue4ss_markers(temporary.path(), plan)?;
    paths::publish(temporary, staging_dir)?;
    reporter.finish();
    Ok(())
}

struct Reporter {
    sink: ProgressSink,
    event: Progress,
    last_sent: Instant,
}

impl Reporter {
    fn new(sink: ProgressSink, stage: &str, total: Option<u64>) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let event = Progress {
            op: format!("hearth-install-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed)),
            stage: stage.into(),
            done: 0,
            total,
            detail: None,
        };
        sink(event.clone());
        Self {
            sink,
            event,
            last_sent: Instant::now(),
        }
    }

    fn advance(&mut self, detail: String) {
        self.event.done += 1;
        if self.last_sent.elapsed() >= Duration::from_millis(200) {
            self.event.detail = Some(detail);
            (self.sink)(self.event.clone());
            self.last_sent = Instant::now();
        }
    }

    fn finish(mut self) {
        self.event.total = Some(self.event.done);
        self.event.detail = None;
        (self.sink)(self.event);
    }
}
