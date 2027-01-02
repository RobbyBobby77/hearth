//! Archive extraction and mod installation planning.

mod archive;
mod baldurs_gate_3;
mod elden_ring;
mod extras;
mod hogwarts;
pub mod fomod;
mod generic;
mod install_rules;
mod kingdom_come;
mod monster_hunter;
mod monster_hunter_world;
mod oblivion_remastered;
mod packages;
mod paths;
mod red_engine;
mod sample;
mod simple;
mod sims4;

pub use archive::{
    ExtractCancel, ExtractLimits, ExtractReport, extract, extract_for_game, extract_with_limits,
    extract_for_game_with_cancel, extract_with_limits_and_cancel, set_rar_fallback_program,
};
pub use sample::{ModSample, SampleFile, inspect_mod, read_mod_text};
pub use simple::{analyze, has_installable_folder, plan_from_root, try_plan_from_root};

use hearth_core::{DeployTarget, Progress, ProgressSink};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("Firefellow couldn't read or write \"{}\". Check free space and folder access, close any program using the file, then try again.", entry_label(.path))]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// Keeps the path for the log. Players see no path: callers name the file.
    #[error("This file isn't a ZIP, 7z or RAR archive, or it's empty. Check that you picked the right file, or download it again.")]
    UnsupportedArchive(PathBuf),
    #[error("{}", zip_message(.0))]
    Zip(#[from] zip::result::ZipError),
    #[error("{}", seven_zip_message(.0))]
    SevenZip(#[from] sevenz_rust2::Error),
    /// libarchive's own text goes to the log, not to the player.
    #[error("{}", rar_message(.0))]
    Rar(String),
    #[error("This RAR archive is encrypted. Extract it with the password, or ask the author for an unencrypted archive.")]
    EncryptedRar,
    #[error("This RAR archive is split across multiple files. Extract all of its parts together before installing it.")]
    MultiVolumeRar,
    #[error("This mod is an old-style solid RAR archive.")]
    SolidRar4,
    #[error("{0} Firefellow's 7-Zip fallback is missing. Extract this mod with 7-Zip and repackage it as a ZIP, or use a build of Firefellow that includes 7-Zip.")]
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
    #[error("This archive needs more memory to unpack than Firefellow allows.")]
    ArchiveMemoryLimit,
    #[error("The archive's {name} exceeds the {limit} byte limit.")]
    ArchiveFileLimit { name: &'static str, limit: u64 },
    #[error("This mod's {name} exceeds the {limit} byte limit.")]
    MetadataTooLarge { name: &'static str, limit: u64 },
    #[error("Firefellow won't unpack this archive: the file \"{}\" in it has a name Windows doesn't allow, points outside the mod's folder, or is a link. Ask the mod author for a fixed archive.", entry_label(.0))]
    UnsafePath(PathBuf),
    #[error("This archive is empty, or has only folders. There's nothing in it to install. Check the mod page for the right file.")]
    EmptyArchive,
    #[error("This archive has only documents, such as {example}, and no mod files. Check the mod page for the main download.")]
    OnlyDocuments { example: String },
    #[error("This archive only holds another archive, {name}. Extract {name} from it, then install {name}.")]
    NestedArchive { name: String },
    #[error("Firefellow can't tell where this mod's files go in {game}, and no folder in it fits how {game} loads mods. Check that the mod is for {game}, and read its installation instructions.")]
    NotForGame { game: String },
    #[error("\"{0}\" isn't a text file.")]
    NotText(String),
    #[error("duplicate destination: {0}")]
    DuplicateDestination(String),
    #[error("The staging folder is already in use. Close other installs and try again.")]
    DestinationExists(PathBuf),
    #[error("installation cancelled")]
    Cancelled,
    #[error("unsupported C# FOMOD installer (script.cs)")]
    UnsupportedScript,
    #[error("Firefellow couldn't read the mod installer configuration. Download the archive again or ask the author for a fixed installer.")]
    InvalidFomod { path: PathBuf, message: String },
    #[error("FOMOD module dependencies are not satisfied")]
    UnmetDependencies,
    #[error("invalid FOMOD selections: {0}")]
    InvalidSelections(String),
    #[error("the selected FOMOD files could not be routed to a supported game layout")]
    UnsupportedFomodLayout,
}

const DAMAGED: &str = "This archive is incomplete or damaged. Download it again.";
const UNSUPPORTED_FEATURE: &str = "This archive uses a compression method Firefellow can't read. Extract it with 7-Zip and install the files as a new ZIP, or ask the author for another archive.";
const PASSWORD: &str = "This archive is password-protected. Extract it with the password, or ask the author for an archive without one.";

fn zip_message(error: &zip::result::ZipError) -> &'static str {
    use zip::result::ZipError;
    match error {
        ZipError::InvalidPassword => PASSWORD,
        ZipError::UnsupportedArchive(what)
            if what.contains("encrypt") || what.contains("assword") => PASSWORD,
        ZipError::UnsupportedArchive(_) | ZipError::CompressionMethodNotSupported(_) => {
            UNSUPPORTED_FEATURE
        }
        _ => DAMAGED,
    }
}

fn seven_zip_message(error: &sevenz_rust2::Error) -> &'static str {
    use sevenz_rust2::Error;
    match error {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => PASSWORD,
        Error::UnsupportedVersion { .. }
        | Error::UnsupportedCompressionMethod(_)
        | Error::Unsupported(_)
        | Error::ExternalUnsupported => UNSUPPORTED_FEATURE,
        _ => DAMAGED,
    }
}

fn rar_message(detail: &str) -> &'static str {
    if detail.to_ascii_lowercase().contains("checksum") {
        "This RAR archive is damaged: a file in it failed its checksum. Download it again."
    } else {
        "Firefellow couldn't read this RAR archive. It may be incomplete or damaged. Download it again, or ask the author for a ZIP or 7z."
    }
}

/// A path inside an archive is shown as is. An absolute path is a staging
/// path on the player's disk, so only its file name is shown.
fn entry_label(path: &Path) -> String {
    if path.has_root() || path.is_absolute() {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        path.to_string_lossy().into_owned()
    }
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

    /// Ends the operation. Dropping the reporter does the same.
    fn finish(self) {}
}

impl Drop for Reporter {
    // The interface shows an operation until it reports done == total. An
    // error between start and finish must end it too, or its progress bar
    // stays on screen and hides the progress of later installs.
    fn drop(&mut self) {
        self.event.total = Some(self.event.done);
        self.event.detail = None;
        (self.sink)(self.event.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_errors_read_as_plain_advice_without_paths_or_library_text() {
        let home = if cfg!(windows) { r"C:\casey\Downloads" } else { "/casey/Downloads" };
        let cases = [
            (
                InstallError::Zip(zip::result::ZipError::InvalidArchive("Could not find EOCD".into())),
                DAMAGED,
            ),
            (
                InstallError::UnsupportedArchive(Path::new(home).join("Really A Text File.zip")),
                "This file isn't a ZIP, 7z or RAR archive, or it's empty. Check that you picked the right file, or download it again.",
            ),
            (
                InstallError::Rar("Checksum error: CRC32".into()),
                "This RAR archive is damaged: a file in it failed its checksum. Download it again.",
            ),
            (
                InstallError::Zip(zip::result::ZipError::UnsupportedArchive("encrypted ZIP entry")),
                PASSWORD,
            ),
            (InstallError::SevenZip(sevenz_rust2::Error::PasswordRequired), PASSWORD),
            (
                InstallError::SevenZip(sevenz_rust2::Error::UnsupportedCompressionMethod("ARM64".into())),
                UNSUPPORTED_FEATURE,
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(error.to_string(), expected);
        }
        for (path, shown) in [
            ("../../escaped.txt", "\"../../escaped.txt\""),
            ("textures/reserved/con.dds", "\"textures/reserved/con.dds\""),
        ] {
            let text = InstallError::UnsafePath(path.into()).to_string();
            assert!(text.contains(shown) && text.contains("Ask the mod author"), "{text}");
        }
        let io = InstallError::io(Path::new(home).join("locked.zip"), std::io::ErrorKind::PermissionDenied.into()).to_string();
        assert!(io.contains("locked.zip") && !io.contains("casey"));
        let staged = Path::new(home).join("x").join("alias.nif");
        let text = InstallError::UnsafePath(staged).to_string();
        assert!(text.contains("\"alias.nif\"") && !text.contains("casey"), "{text}");
    }
}
