use super::{ExtractLimits, ExtractReport, ExtractionBudget, cancelled};
use crate::{InstallError, Reporter, paths};
use hearth_core::ProgressSink;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
const TIMEOUT: Duration = Duration::from_secs(60 * 60);
const POLL_INTERVAL: Duration = Duration::from_millis(75);
const MAX_LIST_LINE: u64 = 64 * 1024;

/// The desktop shell provides the absolute path to its packaged fallback.
pub fn set_rar_fallback_program(program: PathBuf) {
    let _ = PROGRAM.set(program);
}

fn program() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(program) = std::env::var_os("HEARTH_7ZIP")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
    {
        return Some(program);
    }
    PROGRAM
        .get()
        .filter(|path| path.is_absolute() && path.is_file())
        .cloned()
}

pub(super) fn extract(
    archive: &Path,
    dest: &Path,
    progress: ProgressSink,
    cancel: &AtomicBool,
    limits: ExtractLimits,
    primary_error: InstallError,
    rar5: bool,
) -> Result<ExtractReport, InstallError> {
    cancelled(cancel)?;
    let program =
        program().ok_or_else(|| InstallError::RarFallbackMissing(Box::new(primary_error)))?;
    let archive = fs::canonicalize(archive).map_err(|error| InstallError::io(archive, error))?;
    let temporary = paths::temporary_sibling(dest)?;
    let staging = temporary
        .path()
        .canonicalize()
        .map_err(|error| InstallError::io(temporary.path(), error))?;
    // Keep the listing and the process's working directory outside the tree
    // that will be published. Only the output directory crosses that boundary.
    let scratch = paths::temporary_sibling(dest)?;
    let deadline = Instant::now() + TIMEOUT;
    let listing = scratch.path().join("listing");
    let file = File::create_new(&listing).map_err(|error| InstallError::io(&listing, error))?;
    let max_listing = (limits.entries as u64)
        .saturating_mul(512)
        .saturating_add(super::PATH_BYTES_LIMIT as u64);
    let mut list = command(&program, scratch.path());
    let format = if rar5 { "-tRAR5" } else { "-tRAR" };
    list.args(["l", format, "-slt", "-ba", "-sccUTF-8", "-bsp0", "--"])
        .arg(&archive)
        .stdout(file);
    monitor(&mut list, cancel, deadline, || {
        let bytes = fs::metadata(&listing)
            .map_err(|error| InstallError::io(&listing, error))?
            .len();
        if bytes > max_listing {
            Err(InstallError::ArchiveNameLimit)
        } else {
            Ok(())
        }
    })?;
    let allowed = validate_listing(&listing, limits, cancel, deadline)?;

    let mut reporter = Reporter::new(progress, "Extracting RAR with 7-Zip", None);
    let mut destination = OsString::from("-o");
    destination.push(&staging);
    let mut extract = command(&program, scratch.path());
    extract
        .args(["x", format, "-y", "-sccUTF-8", "-bso0", "-bsp0", "-bse0"])
        .arg(destination)
        .arg("--")
        .arg(&archive);
    monitor(&mut extract, cancel, deadline, || {
        scan(
            temporary.path(),
            limits,
            cancel,
            deadline,
            Some(&allowed),
            false,
        )
        .map(|_| ())
    })?;
    let report = scan(
        temporary.path(),
        limits,
        cancel,
        deadline,
        Some(&allowed),
        true,
    )?;
    cancelled(cancel)?;
    paths::publish(temporary, dest)?;
    reporter.advance("RAR archive extracted".into());
    reporter.finish();
    Ok(report)
}

fn command(program: &Path, cwd: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: Only async-signal-safe kernel calls run between fork and
        // exec. Check the parent again to close the parent-exit race.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(
                    libc::PR_SET_PDEATHSIG,
                    libc::SIGKILL as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                ) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ECHILD));
                }
                Ok(())
            });
        }
    }
    command
}

fn check_running(cancel: &AtomicBool, deadline: Instant) -> Result<(), InstallError> {
    cancelled(cancel)?;
    if Instant::now() >= deadline {
        return Err(InstallError::RarFallbackTimeout);
    }
    Ok(())
}

fn monitor(
    command: &mut Command,
    cancel: &AtomicBool,
    deadline: Instant,
    mut check_output: impl FnMut() -> Result<(), InstallError>,
) -> Result<(), InstallError> {
    check_running(cancel, deadline)?;
    let mut child = Process::start(command).map_err(|_| InstallError::RarFallbackFailed)?;
    loop {
        check_running(cancel, deadline)?;
        let status = child
            .child
            .try_wait()
            .map_err(|_| InstallError::RarFallbackFailed)?;
        check_output()?;
        if let Some(status) = status {
            return if status.success() {
                Ok(())
            } else {
                Err(InstallError::RarFallbackFailed)
            };
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

struct Process {
    child: Child,
    #[cfg(windows)]
    job: Job,
}

impl Process {
    fn start(command: &mut Command) -> io::Result<Self> {
        let process = Self {
            #[cfg(windows)]
            job: Job::new()?,
            child: command.spawn()?,
        };
        #[cfg(windows)]
        process.job.assign(&process.child)?;
        Ok(process)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(windows)]
struct Job(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Job {
    fn new() -> io::Result<Self> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        // SAFETY: Null arguments request an unnamed, non-inheritable job.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self(handle);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: The handle and the typed limits structure are valid.
        let status = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if status == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    fn assign(&self, child: &Child) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        // SAFETY: The job and child process are live for the call.
        if unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: This is the sole owner of the job handle.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

fn budget(limits: ExtractLimits) -> ExtractionBudget {
    ExtractionBudget {
        limits,
        remaining_bytes: limits.expanded_bytes,
        entries: 0,
        name_bytes: 0,
        output_path_bytes: 0,
        file_remaining: None,
    }
}

fn validate_listing(
    path: &Path,
    limits: ExtractLimits,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<HashSet<String>, InstallError> {
    let file = File::open(path).map_err(|error| InstallError::io(path, error))?;
    let mut reader = BufReader::new(file);
    let mut budget = budget(limits);
    let mut allowed = HashSet::new();
    let mut line = String::new();
    let mut name: Option<String> = None;
    let mut size_seen = false;
    let mut fields = HashSet::new();
    let mut total = 0u64;
    loop {
        check_running(cancel, deadline)?;
        line.clear();
        let count = (&mut reader)
            .take(MAX_LIST_LINE)
            .read_line(&mut line)
            .map_err(|_| InstallError::RarFallbackFailed)?;
        if count == 0 {
            return Ok(allowed);
        }
        if count as u64 == MAX_LIST_LINE {
            return Err(InstallError::ArchiveNameLimit);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            name = None;
            size_seen = false;
            fields.clear();
            continue;
        }
        let (key, value) = line
            .split_once(" = ")
            .ok_or(InstallError::RarFallbackFailed)?;
        if key != "Path" {
            let Some(field) = LIST_FIELDS.iter().position(|field| *field == key) else {
                return Err(InstallError::RarFallbackFailed);
            };
            if !fields.insert(field) {
                return Err(InstallError::RarFallbackFailed);
            }
        }
        match key {
            "Path" if name.is_none() => {
                budget.entry(value)?;
                let safe = paths::relative_or_empty(value)?;
                if !safe.is_empty() {
                    for prefix in safe
                        .match_indices('/')
                        .map(|(index, _)| &safe[..index])
                        .chain(std::iter::once(safe.as_str()))
                    {
                        let key = prefix.to_lowercase();
                        if !allowed.contains(&key) {
                            budget.output_path(allowed.len() + 1, prefix, &key)?;
                            allowed.insert(key);
                        }
                    }
                }
                name = Some(safe);
            }
            "Size" if name.is_some() && !size_seen => {
                size_seen = true;
                if !value.is_empty() {
                    let bytes = value
                        .parse::<u64>()
                        .map_err(|_| InstallError::RarFallbackFailed)?;
                    total = total.saturating_add(bytes);
                    check_bytes(limits, total, name.as_deref().unwrap_or_default(), bytes)?;
                }
            }
            "Path" | "Size" => return Err(InstallError::RarFallbackFailed),
            _ if name.is_none() => return Err(InstallError::RarFallbackFailed),
            "Encrypted" if value == "+" => return Err(InstallError::EncryptedRar),
            "Split Before" | "Split After" if value == "+" => {
                return Err(InstallError::MultiVolumeRar);
            }
            "Alternate Stream" if value == "+" => {
                return Err(InstallError::UnsafePath(name.unwrap_or_default().into()));
            }
            "Symbolic Link" | "Hard Link" | "Copy Link" | "Reparse Point" if !value.is_empty() => {
                return Err(InstallError::UnsafePath(name.unwrap_or_default().into()));
            }
            "Attributes"
                if value
                    .split_ascii_whitespace()
                    .any(|part| part.starts_with('l')) =>
            {
                return Err(InstallError::UnsafePath(name.unwrap_or_default().into()));
            }
            _ => {}
        }
    }
}

const LIST_FIELDS: &[&str] = &[
    "Folder",
    "Size",
    "Packed Size",
    "Modified",
    "Created",
    "Accessed",
    "Attributes",
    "Alternate Stream",
    "Encrypted",
    "Solid",
    "Commented",
    "Split Before",
    "Split After",
    "CRC",
    "Host OS",
    "Method",
    "Version",
    "Characteristics",
    "Symbolic Link",
    "Hard Link",
    "Copy Link",
    "Volume Index",
    "Checksum",
    "NT Security",
    "Reparse Point",
];

fn check_bytes(
    limits: ExtractLimits,
    total: u64,
    relative: &str,
    bytes: u64,
) -> Result<(), InstallError> {
    if total > limits.expanded_bytes {
        return Err(InstallError::ArchiveExpandedLimit {
            limit: limits.expanded_bytes,
        });
    }
    if let Some((name, limit)) = limits.root_file
        && relative.eq_ignore_ascii_case(name)
        && bytes > limit
    {
        return Err(InstallError::ArchiveFileLimit { name, limit });
    }
    Ok(())
}

fn scan(
    root: &Path,
    limits: ExtractLimits,
    cancel: &AtomicBool,
    deadline: Instant,
    allowed: Option<&HashSet<String>>,
    final_scan: bool,
) -> Result<ExtractReport, InstallError> {
    let mut report = ExtractReport::default();
    let mut budget = budget(limits);
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        let metadata = fs::symlink_metadata(&dir).map_err(|error| InstallError::io(&dir, error))?;
        if paths::is_link(&metadata) || !metadata.is_dir() {
            return Err(InstallError::UnsafePath(dir));
        }
        for item in fs::read_dir(&dir).map_err(|error| InstallError::io(&dir, error))? {
            check_running(cancel, deadline)?;
            let item = item.map_err(|error| InstallError::io(&dir, error))?;
            let path = item.path();
            let relative = path
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .ok_or_else(|| InstallError::UnsafePath(path.clone()))?;
            let safe = paths::relative(relative)?;
            if allowed.is_some_and(|paths| !paths.contains(&safe.to_lowercase()))
                || relative.replace('\\', "/") != safe
            {
                return Err(InstallError::UnsafePath(path));
            }
            budget.entry(&safe)?;
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if !final_scan && error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(InstallError::io(&path, error)),
            };
            if paths::is_link(&metadata) {
                return Err(InstallError::UnsafePath(path));
            }
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                if final_scan
                    && has_hard_links(&path, &metadata)
                        .map_err(|err| InstallError::io(&path, err))?
                {
                    return Err(InstallError::UnsafePath(path));
                }
                report.files += 1;
                report.bytes = report.bytes.saturating_add(metadata.len());
                check_bytes(limits, report.bytes, &safe, metadata.len())?;
            } else {
                return Err(InstallError::UnsafePath(path));
            }
        }
    }
    Ok(report)
}

#[cfg(windows)]
fn has_hard_links(path: &Path, _metadata: &Metadata) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let file = File::open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns this live handle and info is writable until the call returns.
    let status = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) };
    if status == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.nNumberOfLinks > 1)
}

#[cfg(unix)]
fn has_hard_links(_path: &Path, metadata: &Metadata) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    Ok(metadata.nlink() > 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The current test executable acts as the fake console program without
    // requiring a shell, interpreter, or installed 7-Zip.
    #[test]
    fn fake_console() {
        let Some(mode) = std::env::var_os("HEARTH_TEST_CONSOLE_MODE") else {
            return;
        };
        let root = PathBuf::from(std::env::var_os("HEARTH_TEST_CONSOLE_ROOT").unwrap());
        match mode.to_str().unwrap() {
            "ok" => fs::write(root.join("safe.txt"), b"safe").unwrap(),
            "over" => {
                File::create_new(root.join("over.txt"))
                    .unwrap()
                    .set_len(32)
                    .unwrap();
                std::thread::sleep(Duration::from_secs(15));
            }
            "hang" => std::thread::sleep(Duration::from_secs(15)),
            "link" => {
                let original = root.parent().unwrap().join("outside.txt");
                fs::write(&original, b"outside").unwrap();
                #[cfg(unix)]
                std::os::unix::fs::symlink(&original, root.join("link.txt")).unwrap();
                #[cfg(windows)]
                fs::hard_link(&original, root.join("link.txt")).unwrap();
            }
            mode => panic!("unexpected mode {mode}"),
        }
    }

    #[test]
    fn monitors_success_oversize_hangs_cancellation_and_links() {
        let limits = ExtractLimits {
            entries: 2,
            expanded_bytes: 8,
            root_file: None,
        };
        for mode in ["ok", "over", "hang", "cancel", "link"] {
            let scratch = tempfile::tempdir().unwrap();
            let root = scratch.path().join("output");
            fs::create_dir(&root).unwrap();
            let deadline = Instant::now()
                + if mode == "hang" {
                    Duration::from_millis(450)
                } else {
                    Duration::from_secs(5)
                };
            let cancel = AtomicBool::new(false);
            let mut program = command(&std::env::current_exe().unwrap(), scratch.path());
            program.args(["--exact", "archive::seven_zip::tests::fake_console"]);
            program.env("HEARTH_TEST_CONSOLE_ROOT", &root).env(
                "HEARTH_TEST_CONSOLE_MODE",
                if mode == "cancel" { "hang" } else { mode },
            );
            let result = std::thread::scope(|scope| {
                if mode == "cancel" {
                    scope.spawn(|| {
                        std::thread::sleep(Duration::from_millis(250));
                        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    });
                }
                monitor(&mut program, &cancel, deadline, || {
                    scan(&root, limits, &cancel, deadline, None, false).map(|_| ())
                })
                .and_then(|()| scan(&root, limits, &cancel, deadline, None, true))
            });
            match mode {
                "ok" => assert_eq!(result.unwrap().bytes, 4),
                "over" => assert!(matches!(
                    result,
                    Err(InstallError::ArchiveExpandedLimit { .. })
                )),
                "hang" => assert!(matches!(result, Err(InstallError::RarFallbackTimeout))),
                "cancel" => assert!(matches!(result, Err(InstallError::Cancelled))),
                "link" => assert!(matches!(result, Err(InstallError::UnsafePath(_)))),
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn listing_checks_paths_links_and_declared_limits() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("list");
        let limits = ExtractLimits {
            entries: 1,
            expanded_bytes: 8,
            root_file: None,
        };
        let cancel = AtomicBool::new(false);
        let read = |text: &str| {
            fs::write(&path, text).unwrap();
            validate_listing(
                &path,
                limits,
                &cancel,
                Instant::now() + Duration::from_secs(5),
            )
        };
        assert!(read("Path = safe.txt\nSize = 8\n\n").is_ok());
        assert!(matches!(
            read("Path = ../escape.txt\nSize = 1\n\n"),
            Err(InstallError::UnsafePath(_))
        ));
        assert!(matches!(
            read("Path = link.txt\nAttributes = A lrwxrwxrwx\n\n"),
            Err(InstallError::UnsafePath(_))
        ));
        assert!(matches!(
            read("Path = big.txt\nSize = 9\n\n"),
            Err(InstallError::ArchiveExpandedLimit { limit: 8 })
        ));
        assert!(matches!(
            read("Path = a\nSize = 0\n\nPath = b\nSize = 0\n"),
            Err(InstallError::ArchiveEntryLimit { limit: 1 })
        ));
    }
}
