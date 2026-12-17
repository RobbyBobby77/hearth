use crate::{DeployError, Result, io};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self as std_io, ErrorKind};
use std::path::{Component, Path};
#[cfg(windows)]
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIdentity {
    pub volume: u64,
    pub index: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileTime {
    before_epoch: bool,
    seconds: u64,
    nanos: u32,
}

impl From<SystemTime> for FileTime {
    fn from(time: SystemTime) -> Self {
        let (before_epoch, duration) = match time.duration_since(UNIX_EPOCH) {
            Ok(duration) => (false, duration),
            Err(error) => (true, error.duration()),
        };
        Self {
            before_epoch,
            seconds: duration.as_secs(),
            nanos: duration.subsec_nanos(),
        }
    }
}

/// A regular file's identity (volume and file index), size and write time.
/// Equal stamps mean the path still names the same, unmodified file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub(crate) identity: FileIdentity,
    pub(crate) size: u64,
    pub(crate) modified: FileTime,
}

impl Stamp {
    #[cfg(windows)]
    pub(crate) fn read(file: &File) -> std_io::Result<Option<Self>> {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        let info = handle_info(file)?;
        if info.dwFileAttributes
            & (FILE_ATTRIBUTE_DEVICE | FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
            != 0
        {
            return Ok(None);
        }
        let time = info.ftLastWriteTime;
        let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
        const TICKS_PER_SECOND: u64 = 10_000_000;
        let distance = ticks.abs_diff(UNIX_EPOCH_TICKS);
        Ok(Some(Self {
            identity: windows_identity(&info),
            size: (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
            modified: FileTime {
                before_epoch: ticks < UNIX_EPOCH_TICKS,
                seconds: distance / TICKS_PER_SECOND,
                nanos: (distance % TICKS_PER_SECOND) as u32 * 100,
            },
        }))
    }

    #[cfg(unix)]
    pub(crate) fn read(file: &File) -> std_io::Result<Option<Self>> {
        stamp_from_metadata(&file.metadata()?)
    }
}

#[cfg(unix)]
fn stamp_from_metadata(info: &Metadata) -> std_io::Result<Option<Stamp>> {
    use std::os::unix::fs::MetadataExt;
    if !info.is_file() {
        return Ok(None);
    }
    Ok(Some(Stamp {
        identity: FileIdentity {
            volume: info.dev(),
            index: info.ino(),
        },
        size: info.len(),
        modified: info.modified()?.into(),
    }))
}

pub(crate) fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io(path, error)),
    }
}

pub(crate) fn reparse(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

/// Keeps Windows ancestors open without delete sharing while a path is in use.
/// A missing ancestor is allowed for read-only probes and interrupted removals.
pub(crate) fn guard_parents(root: &Path, relative: &Path) -> Result<Vec<File>> {
    validate_relative(relative)?;
    let mut guards = Vec::new();
    let mut current = root.to_path_buf();
    let parent = relative.parent().unwrap_or(Path::new(""));
    for step in std::iter::once(None).chain(parent.iter().map(Some)) {
        if let Some(step) = step {
            current.push(step);
        }
        let Some(guard) = guard_directory(&current)? else {
            break;
        };
        guards.push(guard);
    }
    Ok(guards)
}

fn guard_directory(path: &Path) -> Result<Option<File>> {
    let guard = match open_directory_guard(path) {
        Ok(guard) => guard,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            if metadata(path)?.is_some_and(|info| !info.is_dir() || reparse(&info)) {
                return Err(DeployError::UnsafePath(path.into()));
            }
            return Err(io(path, error));
        }
    };
    let info = guard.metadata().map_err(|error| io(path, error))?;
    if !info.is_dir() || reparse(&info) {
        return Err(DeployError::UnsafePath(path.into()));
    }
    Ok(Some(guard))
}

/// Shares Windows directory handles for one phase. Drop before removing
/// owned directories. Unix handles do not pin directory names.
#[derive(Default)]
pub(crate) struct ParentGuards {
    #[cfg(windows)]
    directories: std::sync::RwLock<std::collections::HashMap<std::path::PathBuf, Arc<File>>>,
}

impl ParentGuards {
    pub(crate) fn guard(&self, root: &Path, relative: &Path) -> Result<Vec<File>> {
        #[cfg(unix)]
        return guard_parents(root, relative);

        #[cfg(windows)]
        {
            validate_relative(relative)?;
            let parent = root.join(relative.parent().unwrap_or(Path::new("")));
            if self
                .directories
                .read()
                .expect("directory guards")
                .contains_key(&parent)
            {
                return Ok(Vec::new());
            }
            let mut directories = self.directories.write().expect("directory guards");
            let mut unguarded = Vec::new();
            for path in parent.ancestors() {
                if directories.contains_key(path) {
                    break;
                }
                unguarded.push(path);
                if path == root {
                    break;
                }
            }
            for path in unguarded.into_iter().rev() {
                let Some(guard) = guard_directory(path)? else {
                    break;
                };
                directories.insert(path.to_path_buf(), Arc::new(guard));
            }
            Ok(Vec::new())
        }
    }

    pub(crate) fn guard_for_write(&self, root: &Path, relative: &Path) -> Result<Vec<File>> {
        let guards = self.guard(root, relative)?;
        #[cfg(windows)]
        {
            // Sharing prevents renames. Recheck the deepest pinned directory
            // for an in-place reparse change. The directories above it each
            // contain a pinned child, so they cannot become reparse points.
            let parent = root.join(relative.parent().unwrap_or(Path::new("")));
            let directories = self.directories.read().expect("directory guards");
            for path in parent.ancestors() {
                if let Some(file) = directories.get(path) {
                    let info = file.metadata().map_err(|error| io(path, error))?;
                    if reparse(&info) {
                        return Err(DeployError::UnsafePath(path.into()));
                    }
                    break;
                }
                if path == root {
                    break;
                }
            }
        }
        Ok(guards)
    }

    #[cfg(windows)]
    pub(crate) fn link_parent(&self, root: &Path, relative: &Path) -> Result<Option<Arc<File>>> {
        self.guard_for_write(root, relative)?;
        let parent = root.join(relative.parent().unwrap_or(Path::new("")));
        Ok(self
            .directories
            .read()
            .expect("directory guards")
            .get(&parent)
            .cloned())
    }
}

pub(crate) fn validate_relative(path: &Path) -> Result<()> {
    for component in path.components() {
        let Component::Normal(part) = component else {
            return Err(DeployError::UnsafePath(path.to_path_buf()));
        };
        let Some(part) = part.to_str() else {
            return Err(DeployError::UnsafePath(path.to_path_buf()));
        };
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
        if device
            || part.ends_with(['.', ' '])
            || part.chars().any(|c| c < ' ' || r#"<>:"/\|?*"#.contains(c))
        {
            return Err(DeployError::UnsafePath(path.to_path_buf()));
        }
    }
    Ok(())
}

pub(crate) fn key(path: &Path) -> String {
    path.iter()
        .map(|part| part.to_string_lossy().to_lowercase())
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) enum Observed {
    Missing,
    File(Stamp),
    Other,
}

impl Observed {
    pub(crate) fn matches(&self, stamp: Stamp) -> bool {
        matches!(self, Self::File(actual) if *actual == stamp)
    }
}

/// Reads the stamp of the regular file at `path` without following links.
/// `None` when nothing is there or it is not a regular file. Read-only: other
/// components use it to check that a file they recorded hasn't been replaced.
pub fn file_stamp(path: &Path) -> std_io::Result<Option<Stamp>> {
    #[cfg(windows)]
    {
        match open_metadata(path) {
            Ok(file) => Stamp::read(&file),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
    #[cfg(unix)]
    match fs::symlink_metadata(path) {
        Ok(info) => stamp_from_metadata(&info),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn observe(path: &Path) -> Result<Observed> {
    #[cfg(windows)]
    {
        let file = match open_metadata(path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Observed::Missing),
            Err(error) => return Err(io(path, error)),
        };
        Ok(Stamp::read(&file)
            .map_err(|error| io(path, error))?
            .map_or(Observed::Other, Observed::File))
    }
    #[cfg(unix)]
    Ok(match metadata(path)? {
        Some(info) => stamp_from_metadata(&info)
            .map_err(|error| io(path, error))?
            .map_or(Observed::Other, Observed::File),
        None => Observed::Missing,
    })
}

pub(crate) fn directory_id(path: &Path) -> Result<FileIdentity> {
    let file = open(path, true, false).map_err(|error| io(path, error))?;
    let info = file.metadata().map_err(|error| io(path, error))?;
    if !info.is_dir() || reparse(&info) {
        return Err(DeployError::UnsafePath(path.to_path_buf()));
    }
    identity(&file).map_err(|error| io(path, error))
}

pub(crate) fn remove_file(path: &Path, expected: Stamp) -> Result<bool> {
    remove(path, false, |file| Ok(Stamp::read(file)? == Some(expected)))
}

pub(crate) fn remove_dir(path: &Path, expected: FileIdentity) -> Result<bool> {
    remove(path, true, |file| Ok(identity(file)? == expected))
}

fn remove(
    path: &Path,
    directory: bool,
    owns: impl FnOnce(&File) -> std_io::Result<bool>,
) -> Result<bool> {
    let Some(info) = metadata(path)? else {
        return Ok(true);
    };
    if reparse(&info) || (directory && !info.is_dir()) || (!directory && !info.is_file()) {
        return Ok(false);
    }
    let result: std_io::Result<bool> = (|| {
        let file = open_for_removal(path, directory)?;
        let info = file.metadata()?;
        if reparse(&info)
            || (directory && !info.is_dir())
            || (!directory && !info.is_file())
            || !owns(&file)?
        {
            return Ok(false);
        }
        unlink(path, &file, directory)?;
        Ok(true)
    })();
    match result {
        Ok(removed) => Ok(removed),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) if directory && error.kind() == ErrorKind::DirectoryNotEmpty => Ok(false),
        Err(error) => Err(io(path, error)),
    }
}

#[cfg(windows)]
fn open_for_removal(path: &Path, directory: bool) -> std_io::Result<File> {
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
    // Parallel jobs can be removing different names of the same hardlinked
    // file. A short retry allows the other identity-checked delete to finish.
    for attempt in 1..=8 {
        match open(path, directory, true) {
            Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
                std::thread::sleep(std::time::Duration::from_millis(attempt * 2));
            }
            result => return result,
        }
    }
    open(path, directory, true)
}

#[cfg(unix)]
fn open_for_removal(path: &Path, directory: bool) -> std_io::Result<File> {
    open(path, directory, true)
}

/// Publish a prepared file or directory atomically without overwriting a path.
pub(crate) fn publish(from: &Path, to: &Path) -> Result<bool> {
    match rename_new(from, to) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(io(to, error)),
    }
}

pub(crate) fn prepare_file(
    from: &Path,
    to: &Path,
    source: Stamp,
    allow_link: bool,
) -> Result<(Stamp, bool)> {
    // The link itself determines whether the filesystem supports it.
    let linked = allow_link && fs::hard_link(from, to).is_ok();
    if !linked {
        let mut input = open_copy_source(from).map_err(|error| io(from, error))?;
        if Stamp::read(&input).map_err(|error| io(from, error))? != Some(source) {
            return Err(DeployError::RecoveryFileChanged(from.into()));
        }
        copy(&mut input, from, to).map_err(|error| io(to, error))?;
        if Stamp::read(&input).map_err(|error| io(from, error))? != Some(source)
            || !observe(from)?.matches(source)
        {
            return Err(DeployError::RecoveryFileChanged(from.into()));
        }
    }
    match observe(to)? {
        Observed::File(stamp)
            if (linked && stamp == source) || (!linked && stamp.size == source.size) =>
        {
            Ok((stamp, linked))
        }
        _ => Err(DeployError::RecoveryFileChanged(to.into())),
    }
}

#[cfg(windows)]
pub(crate) fn open_link_source(path: &Path, expected: Stamp) -> Result<Option<File>> {
    let file = match open_metadata(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io(path, error)),
    };
    let stamp = Stamp::read(&file).map_err(|error| io(path, error))?;
    Ok((stamp == Some(expected)).then_some(file))
}

/// Link the verified source object into the pinned destination directory.
#[cfg(windows)]
pub(crate) fn link_file(
    source: &File,
    parent: &File,
    name: &std::ffi::OsStr,
) -> std_io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_LINK_INFORMATION, FileLinkInformation, NtSetInformationFile,
    };
    use windows_sys::Win32::{Foundation::RtlNtStatusToDosError, System::IO::IO_STATUS_BLOCK};

    let filename_bytes = name.encode_wide().count() * size_of::<u16>();
    let buffer_bytes = size_of::<FILE_LINK_INFORMATION>()
        .max(std::mem::offset_of!(FILE_LINK_INFORMATION, FileName) + filename_bytes);
    let mut buffer = vec![0_usize; buffer_bytes.div_ceil(size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_LINK_INFORMATION>();
    let mut status_block = IO_STATUS_BLOCK::default();
    // The zeroed, aligned allocation holds the header and counted UTF-16 tail.
    // ReplaceIfExists stays false. Both handles and the buffer remain live
    // until this synchronous operation returns.
    let status = unsafe {
        (*info).RootDirectory = parent.as_raw_handle();
        (*info).FileNameLength = filename_bytes as u32;
        let tail = buffer
            .as_mut_ptr()
            .cast::<u8>()
            .add(std::mem::offset_of!(FILE_LINK_INFORMATION, FileName))
            .cast::<u16>();
        for (index, unit) in name.encode_wide().enumerate() {
            tail.add(index).write(unit);
        }
        NtSetInformationFile(
            source.as_raw_handle(),
            &mut status_block,
            buffer.as_ptr().cast(),
            buffer_bytes as u32,
            FileLinkInformation,
        )
    };
    if status < 0 {
        // Convert the returned NTSTATUS to the Win32 error used by std::io.
        return Err(std_io::Error::from_raw_os_error(unsafe {
            RtlNtStatusToDosError(status) as i32
        }));
    }
    Ok(())
}

#[cfg(test)]
std::thread_local! {
    static COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Filesystem flushes and state files written on this thread, in order.
    static DURABLE: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn copies_on_thread() -> usize {
    COPIES.get()
}

#[cfg(test)]
pub(crate) fn note_durable(event: impl Into<String>) {
    DURABLE.with_borrow_mut(|events| events.push(event.into()));
}

#[cfg(test)]
pub(crate) fn take_durable() -> Vec<String> {
    DURABLE.take()
}

/// Whether each copy flushes its own bytes to disk. Linux copies don't:
/// flushing file by file is slow on SD cards and hard drives, so the deploy
/// engine flushes each filesystem that received copies once, before its
/// journal names them.
pub(crate) const COPIES_FLUSH_THEMSELVES: bool = !cfg!(target_os = "linux");

/// Writes everything waiting in memory for the filesystem holding `dir` to
/// disk. Linux 5.8 and later report a failed write here.
pub(crate) fn flush_filesystem(dir: &Path) -> Result<()> {
    #[cfg(test)]
    note_durable("flush");
    #[cfg(target_os = "linux")]
    {
        let handle = open_directory_guard(dir).map_err(|error| io(dir, error))?;
        rustix::fs::syncfs(&handle).map_err(|error| io(dir, error.into()))?;
    }
    // Elsewhere each copy flushed itself.
    #[cfg(not(target_os = "linux"))]
    let _ = dir;
    Ok(())
}

fn copy(_input: &mut File, _from: &Path, to: &Path) -> std_io::Result<()> {
    #[cfg(test)]
    COPIES.set(COPIES.get() + 1);
    #[cfg(windows)]
    {
        // CopyFile preserves Windows attributes, timestamps, and alternate streams.
        fs::copy(_from, to)?;
        let output = OpenOptions::new().write(true).open(to);
        match output {
            Ok(output) => output.sync_all()?,
            Err(error)
                if error.kind() == ErrorKind::PermissionDenied
                    && fs::metadata(to)?.permissions().readonly() => {}
            Err(error) => return Err(error),
        }
    }
    #[cfg(unix)]
    {
        let info = _input.metadata()?;
        let mut output = OpenOptions::new().write(true).create_new(true).open(to)?;
        std_io::copy(_input, &mut output)?;
        output.set_permissions(info.permissions())?;
        let times = fs::FileTimes::new()
            .set_modified(info.modified()?)
            .set_accessed(info.accessed()?);
        output.set_times(times)?;
        if COPIES_FLUSH_THEMSELVES {
            output.sync_all()?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn open(path: &Path, directory: bool, delete: bool) -> std_io::Result<File> {
    use windows_sys::Win32::Storage::FileSystem::*;
    let share = if directory {
        FILE_SHARE_READ | FILE_SHARE_WRITE
    } else if delete {
        FILE_SHARE_READ
    } else {
        FILE_SHARE_READ | FILE_SHARE_DELETE
    };
    open_windows(
        path,
        FILE_READ_ATTRIBUTES | if delete { DELETE } else { 0 },
        share,
    )
}

#[cfg(windows)]
fn open_metadata(path: &Path) -> std_io::Result<File> {
    use windows_sys::Win32::Storage::FileSystem::*;
    open_windows(
        path,
        FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    )
}

#[cfg(windows)]
fn open_directory_guard(path: &Path) -> std_io::Result<File> {
    use windows_sys::Win32::Storage::FileSystem::*;
    // Attribute-only handles do not enforce share flags.
    open_windows(
        path,
        FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )
}

#[cfg(windows)]
fn open_copy_source(path: &Path) -> std_io::Result<File> {
    use windows_sys::Win32::{Foundation::GENERIC_READ, Storage::FileSystem::FILE_SHARE_READ};
    open_windows(path, GENERIC_READ, FILE_SHARE_READ)
}

#[cfg(windows)]
fn open_windows(path: &Path, access: u32, share: u32) -> std_io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    OpenOptions::new()
        .access_mode(access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(windows)]
fn identity(file: &File) -> std_io::Result<FileIdentity> {
    Ok(windows_identity(&handle_info(file)?))
}

#[cfg(windows)]
fn handle_info(
    file: &File,
) -> std_io::Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The handle and output buffer are valid for the duration of this call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std_io::Error::last_os_error());
    }
    Ok(info)
}

#[cfg(windows)]
fn windows_identity(
    info: &windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION,
) -> FileIdentity {
    FileIdentity {
        volume: u64::from(info.dwVolumeSerialNumber),
        index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    }
}

#[cfg(windows)]
fn unlink(_path: &Path, file: &File, _directory: bool) -> std_io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;
    let info = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    // Delete the directory entry opened and verified by the caller.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )
    } != 0
    {
        return Ok(());
    }
    let error = std_io::Error::last_os_error();
    if !matches!(error.raw_os_error(), Some(1 | 50 | 87 | 120 | 124)) {
        return Err(error);
    }
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // Older filesystems support the original disposition class.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )
    } == 0
    {
        return Err(std_io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn rename_new(from: &Path, to: &Path) -> std_io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let (from, to) = (wide(from), wide(to));
    // Both buffers are NUL-terminated and no replacement flag is set.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(std_io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn open(path: &Path, _directory: bool, _delete: bool) -> std_io::Result<File> {
    use rustix::fs::{Mode, OFlags};
    Ok(rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?
    .into())
}

#[cfg(unix)]
fn open_directory_guard(path: &Path) -> std_io::Result<File> {
    use rustix::fs::{Mode, OFlags};
    Ok(rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::DIRECTORY,
        Mode::empty(),
    )?
    .into())
}

#[cfg(unix)]
fn open_copy_source(path: &Path) -> std_io::Result<File> {
    open(path, false, false)
}

#[cfg(unix)]
fn identity(file: &File) -> std_io::Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let info = file.metadata()?;
    Ok(FileIdentity {
        volume: info.dev(),
        index: info.ino(),
    })
}

#[cfg(unix)]
fn unlink(path: &Path, file: &File, directory: bool) -> std_io::Result<()> {
    if identity(file)? != identity(&open(path, directory, false)?)? {
        return Err(std_io::Error::other("file changed during removal"));
    }
    if directory {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn rename_new(from: &Path, to: &Path) -> std_io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_vendor = "apple"))
))]
fn rename_new(_from: &Path, _to: &Path) -> std_io::Result<()> {
    Err(std_io::Error::new(
        ErrorKind::Unsupported,
        "exclusive rename is unavailable",
    ))
}

pub(crate) fn volume(path: &Path) -> Option<u64> {
    let path = std::path::absolute(path).ok()?;
    for entry in path.ancestors().filter(|path| !path.as_os_str().is_empty()) {
        match fs::metadata(entry) {
            Ok(info) => {
                return identity(&open(entry, info.is_dir(), false).ok()?)
                    .ok()
                    .map(|id| id.volume);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return None,
        }
    }
    None
}
