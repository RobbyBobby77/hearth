//! Drive queries used so detection does not touch an empty optical drive.
//! Windows-only. Callers wrap the scan in [`quiet_io`] so a missing removable
//! disk fails the read instead of raising a system dialog.

use std::path::{Path, PathBuf};

const DRIVE_NO_ROOT_DIR: u32 = 1;
const DRIVE_FIXED: u32 = 3;
const DRIVE_CDROM: u32 = 5;
const DRIVE_RAMDISK: u32 = 6;

const SEM_FAILCRITICALERRORS: u32 = 0x0001;
const SEM_NOOPENFILEERRORBOX: u32 = 0x8000;

pub(crate) struct QuietIo {
    previous: u32,
}

impl Drop for QuietIo {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Diagnostics::Debug::SetErrorMode(self.previous);
        }
    }
}

/// Suppress "insert a disk" dialogs for the rest of this guard's life.
pub(crate) fn quiet_io() -> QuietIo {
    // SAFETY: SetErrorMode has no pointer arguments and no preconditions.
    let previous = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::SetErrorMode(
            SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX,
        )
    };
    QuietIo { previous }
}

/// False for a drive letter that is absent, has no media, or is a CD/DVD.
/// UNC paths return true; the later read reports the error.
pub(crate) fn drive_readable(path: &Path) -> bool {
    let Some(index) = drive_index(path) else {
        return true;
    };
    if logical_drives() & (1 << index) == 0 {
        return false;
    }
    let kind = drive_type(index);
    kind != DRIVE_NO_ROOT_DIR && kind != DRIVE_CDROM
}

pub(crate) fn fixed_drive_roots() -> Vec<PathBuf> {
    let mask = logical_drives();
    let mut roots = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let kind = drive_type(index);
        if kind == DRIVE_FIXED || kind == DRIVE_RAMDISK {
            roots.push(drive_root_path(index));
        }
    }
    roots
}

fn logical_drives() -> u32 {
    // SAFETY: GetLogicalDrives takes no arguments.
    unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() }
}

fn drive_type(index: u32) -> u32 {
    let root = drive_root_wide(index);
    // SAFETY: `root` is a null-terminated UTF-16 drive root such as `C:\`.
    unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) }
}

fn drive_index(path: &Path) -> Option<u32> {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        Some(u32::from(bytes[0].to_ascii_uppercase() - b'A'))
    } else {
        None
    }
}

fn drive_root_path(index: u32) -> PathBuf {
    let letter = char::from(b'A' + index as u8);
    PathBuf::from(format!("{letter}:\\"))
}

fn drive_root_wide(index: u32) -> [u16; 4] {
    let letter = u16::from(b'A') + index as u16;
    [letter, u16::from(b':'), u16::from(b'\\'), 0]
}
