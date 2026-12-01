use super::{ExtractCancel, ExtractLimits, ExtractReport, Extraction, cancelled};
use crate::{InstallError, Reporter, paths};
use hearth_core::ProgressSink;
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
const TIMEOUT: Duration = Duration::from_secs(60 * 60);
const POLL_INTERVAL: Duration = Duration::from_millis(75);
const MAX_LIST_LINE: u64 = 64 * 1024;
#[cfg(any(windows, target_os = "linux"))]
const PROCESS_MEMORY_LIMIT: usize = 2 << 30;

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
    cancel: ExtractCancel<'_>,
    limits: ExtractLimits,
    primary_error: InstallError,
) -> Result<ExtractReport, InstallError> {
    cancelled(cancel)?;
    let program =
        program().ok_or_else(|| InstallError::RarFallbackMissing(Box::new(primary_error)))?;
    let archive = fs::canonicalize(archive).map_err(|error| InstallError::io(archive, error))?;
    let temporary = paths::temporary_sibling(dest)?;
    let scratch = paths::temporary_sibling(dest)?;
    let deadline = Instant::now() + TIMEOUT;
    let max_listing = (limits.entries as u64)
        .saturating_mul(512)
        .saturating_add(super::PATH_BYTES_LIMIT as u64);
    let mut list = command(&program, scratch.path());
    list.args(["l", "-tRAR", "-slt", "-ba", "-sccUTF-8", "-bsp0", "--"])
        .arg(&archive);
    let mut output = Extraction::new(temporary.path(), cancel, limits);
    let entries = read_console(&mut list, cancel, deadline, |reader| {
        validate_listing(reader, max_listing, &mut output, deadline)
    })?;

    let mut reporter = Reporter::new(progress, "Extracting RAR with 7-Zip", None);
    let mut extract = command(&program, scratch.path());
    extract.args(["x", "-tRAR", "-so", "-sccUTF-8", "-bso0", "-bsp0", "-bse0"]);
    #[cfg(windows)]
    extract.arg("-sns-");
    extract.arg("--").arg(&archive);
    read_console(&mut extract, cancel, deadline, |reader| {
        write_entries(reader, entries, &mut output, &mut reporter)
    })?;
    cancelled(cancel)?;
    let report = output.report;
    paths::publish(temporary, dest)?;
    reporter.finish();
    Ok(report)
}

/// RAR4's normal decoder writes are size-limited, but its VM filter output
/// can bypass that limit. Read the console's archive-order output through a
/// pipe and enforce each listed size and CRC before publishing the tree.
fn write_entries(
    mut reader: impl Read,
    entries: Vec<ListedEntry>,
    output: &mut Extraction<'_>,
    reporter: &mut Reporter,
) -> Result<(), InstallError> {
    for entry in entries {
        cancelled(output.cancel)?;
        if entry.directory {
            output.directory(&entry.name)?;
        } else {
            let cancel = output.cancel;
            output.write_file(&entry.name, |file, path, budget| {
                let mut member = CheckedMember {
                    reader: (&mut reader).take(entry.size),
                    crc: crc32fast::Hasher::new(),
                };
                let bytes = super::copy(&mut member, file, path, cancel, budget)?;
                if bytes != entry.size || Some(member.crc.finalize()) != entry.crc {
                    return Err(InstallError::RarFallbackFailed);
                }
                Ok(bytes)
            })?;
        }
        reporter.advance(entry.name);
    }
    // Extra bytes stay in the pipe and are never written to disk.
    if reader
        .read(&mut [0])
        .map_err(|_| InstallError::RarFallbackFailed)?
        != 0
    {
        return Err(InstallError::RarFallbackFailed);
    }
    Ok(())
}

struct CheckedMember<R> {
    reader: R,
    crc: crc32fast::Hasher,
}

impl<R: Read> Read for CheckedMember<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.reader.read(buf)?;
        self.crc.update(&buf[..read]);
        Ok(read)
    }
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
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
        command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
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
                let mut inherited = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                if libc::getrlimit(libc::RLIMIT_AS, &mut inherited) != 0 {
                    return Err(io::Error::last_os_error());
                }
                let limit = capped_address_space(inherited);
                if libc::setrlimit(libc::RLIMIT_AS, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    command
}

#[cfg(target_os = "linux")]
fn capped_address_space(inherited: libc::rlimit) -> libc::rlimit {
    let ceiling = PROCESS_MEMORY_LIMIT as libc::rlim_t;
    libc::rlimit {
        rlim_cur: inherited.rlim_cur.min(ceiling),
        rlim_max: inherited.rlim_max.min(ceiling),
    }
}

fn check_running(cancel: ExtractCancel<'_>, deadline: Instant) -> Result<(), InstallError> {
    cancelled(cancel)?;
    if Instant::now() >= deadline {
        return Err(InstallError::RarFallbackTimeout);
    }
    Ok(())
}

fn read_console<T: Send>(
    command: &mut Command,
    cancel: ExtractCancel<'_>,
    deadline: Instant,
    read_output: impl FnOnce(ChildStdout) -> Result<T, InstallError> + Send,
) -> Result<T, InstallError> {
    check_running(cancel, deadline)?;
    std::thread::scope(|scope| {
        // Drop the process before the scope joins a reader that may be
        // blocked waiting for the helper's pipe.
        let mut process = Process::start(command.stdout(Stdio::piped()))
            .map_err(|_| InstallError::RarFallbackFailed)?;
        let pipe = process
            .child
            .stdout
            .take()
            .ok_or(InstallError::RarFallbackFailed)?;
        let reader = scope.spawn(|| read_output(pipe));
        while !reader.is_finished() {
            check_running(cancel, deadline)?;
            std::thread::sleep(POLL_INTERVAL);
        }
        let output = reader
            .join()
            .map_err(|_| InstallError::RarFallbackFailed)??;
        loop {
            check_running(cancel, deadline)?;
            if let Some(status) = process
                .child
                .try_wait()
                .map_err(|_| InstallError::RarFallbackFailed)?
            {
                return if status.success() {
                    Ok(output)
                } else {
                    Err(InstallError::RarFallbackFailed)
                };
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    })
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
        {
            process.job.assign(&process.child)?;
            resume_initial_thread(process.child.id())?;
        }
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
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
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
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.ProcessMemoryLimit = PROCESS_MEMORY_LIMIT;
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

#[cfg(windows)]
fn resume_initial_thread(pid: u32) -> io::Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

    // std::process retains the process handle only. A freshly created,
    // suspended process has exactly one thread, so locate it by owner PID.
    // SAFETY: The snapshot has no input pointers. OwnedHandle closes it.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // SAFETY: The live snapshot and initialized thread entry are valid.
    let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &raw mut entry) };
    while found != 0 {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: Open the suspended primary thread by its snapshot ID.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if thread.is_null() {
                return Err(io::Error::last_os_error());
            }
            let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
            if unsafe { ResumeThread(thread.as_raw_handle()) } != 1 {
                return Err(io::Error::other(
                    "could not resume the suspended 7-Zip thread",
                ));
            }
            return Ok(());
        }
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        found = unsafe { Thread32Next(snapshot.as_raw_handle(), &raw mut entry) };
    }
    Err(io::Error::last_os_error())
}

#[derive(Default)]
struct ListedEntry {
    name: String,
    size: u64,
    directory: bool,
    crc: Option<u32>,
}

fn validate_listing(
    reader: impl Read,
    max_listing: u64,
    output: &mut Extraction<'_>,
    deadline: Instant,
) -> Result<Vec<ListedEntry>, InstallError> {
    let mut reader = BufReader::new(reader.take(max_listing.saturating_add(1)));
    let mut entries = Vec::new();
    let mut line = String::new();
    let mut entry: Option<ListedEntry> = None;
    let mut fields = 0u32;
    let mut total = 0u64;
    let mut listing_bytes = 0u64;
    loop {
        check_running(output.cancel, deadline)?;
        line.clear();
        let count = (&mut reader)
            .take(MAX_LIST_LINE)
            .read_line(&mut line)
            .map_err(|_| InstallError::RarFallbackFailed)?;
        listing_bytes += count as u64;
        if count as u64 == MAX_LIST_LINE || listing_bytes > max_listing {
            return Err(InstallError::ArchiveNameLimit);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if let Some(member) = entry.take() {
                if fields & REQUIRED_FIELDS != REQUIRED_FIELDS
                    || (member.directory && member.size != 0)
                    || (!member.directory && member.crc.is_none())
                {
                    return Err(InstallError::RarFallbackFailed);
                }
                entries.push(member);
            }
            if count == 0 {
                return Ok(entries);
            }
            fields = 0;
            continue;
        }
        let (key, value) = line
            .split_once(" = ")
            .ok_or(InstallError::RarFallbackFailed)?;
        if key == "Path" && entry.is_none() {
            output.budget.entry(value)?;
            entry = Some(ListedEntry {
                name: paths::relative_or_empty(value)?,
                ..Default::default()
            });
            continue;
        }
        let member = entry.as_mut().ok_or(InstallError::RarFallbackFailed)?;
        let field = LIST_FIELDS
            .iter()
            .position(|field| *field == key)
            .ok_or(InstallError::RarFallbackFailed)?;
        let bit = 1 << field;
        if fields & bit != 0 {
            return Err(InstallError::RarFallbackFailed);
        }
        fields |= bit;
        match key {
            "Folder" => {
                member.directory = match value {
                    "+" => true,
                    "-" => false,
                    _ => return Err(InstallError::RarFallbackFailed),
                }
            }
            "Size" => {
                member.size = value.parse().map_err(|_| InstallError::RarFallbackFailed)?;
                let limits = output.budget.limits;
                total = total
                    .checked_add(member.size)
                    .filter(|&bytes| bytes <= limits.expanded_bytes)
                    .ok_or(InstallError::ArchiveExpandedLimit {
                        limit: limits.expanded_bytes,
                    })?;
                if let Some((name, limit)) = limits.root_file
                    && member.name.eq_ignore_ascii_case(name)
                    && member.size > limit
                {
                    return Err(InstallError::ArchiveFileLimit { name, limit });
                }
            }
            "CRC" if !value.is_empty() => {
                member.crc = Some(
                    u32::from_str_radix(value, 16).map_err(|_| InstallError::RarFallbackFailed)?,
                );
            }
            "Encrypted" if value == "+" => return Err(InstallError::EncryptedRar),
            "Split Before" | "Split After" if value == "+" => {
                return Err(InstallError::MultiVolumeRar);
            }
            "Alternate Stream" if value == "+" => {
                return Err(InstallError::UnsafePath(member.name.clone().into()));
            }
            "Symbolic Link" | "Hard Link" | "Copy Link" | "Reparse Point" if !value.is_empty() => {
                return Err(InstallError::UnsafePath(member.name.clone().into()));
            }
            "Attributes"
                if value
                    .split_ascii_whitespace()
                    .any(|part| part.starts_with('l')) =>
            {
                return Err(InstallError::UnsafePath(member.name.clone().into()));
            }
            _ => {}
        }
    }
}

const REQUIRED_FIELDS: u32 = 0b11; // Folder and Size are the first two fields.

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn fake_console() {
        let Some(mode) = std::env::var_os("HEARTH_TEST_CONSOLE_MODE") else {
            return;
        };
        match mode.to_str().unwrap() {
            "ok" => std::io::Write::write_all(&mut std::io::stdout(), b"safe").unwrap(),
            "hang" => std::thread::sleep(Duration::from_secs(15)),
            _ => unreachable!(),
        }
    }

    #[test]
    fn reader_handles_success_timeout_and_session_cancellation() {
        for mode in ["ok", "timeout", "cancel"] {
            let scratch = tempfile::tempdir().unwrap();
            let deadline = Instant::now()
                + if mode == "timeout" {
                    Duration::from_millis(450)
                } else {
                    Duration::from_secs(5)
                };
            let shutdown = AtomicBool::new(false);
            let session = AtomicBool::new(false);
            let cancel = ExtractCancel::new(&shutdown, Some(&session));
            let mut program = command(&std::env::current_exe().unwrap(), scratch.path());
            program.args([
                "--exact",
                "archive::seven_zip::tests::fake_console",
                "--nocapture",
            ]);
            program.env(
                "HEARTH_TEST_CONSOLE_MODE",
                if mode == "ok" { "ok" } else { "hang" },
            );
            let result = std::thread::scope(|scope| {
                if mode == "cancel" {
                    scope.spawn(|| {
                        std::thread::sleep(Duration::from_millis(250));
                        session.store(true, Ordering::Relaxed);
                    });
                }
                read_console(&mut program, cancel, deadline, |mut pipe| {
                    let mut bytes = Vec::new();
                    pipe.read_to_end(&mut bytes).unwrap();
                    Ok(bytes)
                })
            });
            match mode {
                "ok" => assert!(result.unwrap().windows(4).any(|bytes| bytes == b"safe")),
                "timeout" => assert!(matches!(result, Err(InstallError::RarFallbackTimeout))),
                "cancel" => assert!(matches!(result, Err(InstallError::Cancelled))),
                _ => unreachable!(),
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn address_space_limit_never_raises_either_inherited_limit() {
        for (soft, hard, expected_soft, expected_hard) in [
            (libc::RLIM_INFINITY, libc::RLIM_INFINITY, 2 << 30, 2 << 30),
            (1 << 30, libc::RLIM_INFINITY, 1 << 30, 2 << 30),
            (1 << 29, 1 << 30, 1 << 29, 1 << 30),
        ] {
            let limited = capped_address_space(libc::rlimit {
                rlim_cur: soft,
                rlim_max: hard,
            });
            assert_eq!(
                (limited.rlim_cur, limited.rlim_max),
                (expected_soft, expected_hard)
            );
        }
    }

    #[test]
    fn listing_requires_sizes_and_rejects_unsafe_entries() {
        let scratch = tempfile::tempdir().unwrap();
        let limits = ExtractLimits {
            entries: 1,
            expanded_bytes: 8,
            root_file: None,
        };
        let flag = AtomicBool::new(false);
        let read = |text: &str| {
            let mut output = Extraction::new(scratch.path(), (&flag).into(), limits);
            validate_listing(
                text.as_bytes(),
                4096,
                &mut output,
                Instant::now() + Duration::from_secs(5),
            )
        };
        let valid = "Path = safe.txt\nFolder = -\nSize = 8\nCRC = 00000000\n";
        assert!(read(valid).is_ok());
        assert!(matches!(
            read("Path = ../escape.txt\n"),
            Err(InstallError::UnsafePath(_))
        ));
        assert!(matches!(
            read("Path = link.txt\nAttributes = A lrwxrwxrwx\n"),
            Err(InstallError::UnsafePath(_))
        ));
        assert!(matches!(
            read("Path = stream.txt\nAlternate Stream = +\n"),
            Err(InstallError::UnsafePath(_))
        ));
        for invalid in [
            valid.replace("Size = 8\n", ""),
            valid.replace("Size = 8", "Size = "),
        ] {
            assert!(matches!(
                read(&invalid),
                Err(InstallError::RarFallbackFailed)
            ));
        }
        assert!(matches!(
            read(&valid.replace("Size = 8", "Size = 9")),
            Err(InstallError::ArchiveExpandedLimit { limit: 8 })
        ));
        assert!(matches!(
            read(&format!("{valid}\n{valid}")),
            Err(InstallError::ArchiveEntryLimit { limit: 1 })
        ));
    }

    #[test]
    fn pipe_never_writes_beyond_the_declared_member_size() {
        let scratch = tempfile::tempdir().unwrap();
        let flag = AtomicBool::new(false);
        let mut output = Extraction::new(scratch.path(), (&flag).into(), super::super::MOD_LIMITS);
        let entries = vec![ListedEntry {
            name: "safe.txt".into(),
            size: 4,
            crc: Some(crc32fast::hash(b"safe")),
            directory: false,
        }];
        let mut reporter = Reporter::new(Arc::new(|_| {}), "test", None);
        assert!(matches!(
            write_entries(
                b"safeoversized".as_slice(),
                entries,
                &mut output,
                &mut reporter
            ),
            Err(InstallError::RarFallbackFailed)
        ));
        assert_eq!(fs::read(scratch.path().join("safe.txt")).unwrap(), b"safe");
    }
}
