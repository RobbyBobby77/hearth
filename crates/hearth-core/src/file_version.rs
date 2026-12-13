//! Version resources of Windows executables.

use std::path::Path;

/// A file version from an executable's fixed version resource:
/// major, minor, build, revision.
pub type Version = [u16; 4];

/// Formats a version the way FOMOD conditions and Vortex write it.
pub fn to_string(version: Version) -> String {
    let [major, minor, build, revision] = version;
    format!("{major}.{minor}.{build}.{revision}")
}

/// Reads the file version of a Windows executable without running it. Other
/// platforms have no reader yet, so the version is unknown there.
#[cfg(windows)]
pub fn file_version(path: &Path) -> Option<Version> {
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };

    let absolute = std::path::absolute(path).ok()?;
    let mut name: Vec<_> = absolute.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return None;
    }
    name.push(0);
    // The Win32 version APIs read the executable as data without running it.
    // https://learn.microsoft.com/en-us/windows/win32/api/winver/nf-winver-verqueryvaluew
    // SAFETY: the filename is a live NUL-terminated UTF-16 buffer.
    let size = unsafe { GetFileVersionInfoSizeW(name.as_ptr(), ptr::null_mut()) };
    if size == 0 || size > 4 * 1024 * 1024 {
        return None;
    }
    let mut data = vec![0u32; (size as usize).div_ceil(size_of::<u32>())];
    // SAFETY: data is aligned and writable for at least size bytes.
    if unsafe { GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let mut fixed_info = ptr::null_mut();
    let mut length = 0;
    // SAFETY: data contains the version resource and both output pointers are
    // writable. The NUL-terminated backslash requests the fixed root block.
    if unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            [u16::from(b'\\'), 0].as_ptr(),
            &mut fixed_info,
            &mut length,
        )
    } == 0
        || fixed_info.is_null()
        || (length as usize) < size_of::<VS_FIXEDFILEINFO>()
    {
        return None;
    }
    // SAFETY: on success the API returned a pointer into data, which is still
    // live, to at least one complete fixed info structure.
    let info = unsafe { fixed_info.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    if info.dwSignature != 0xFEEF04BD {
        return None;
    }
    Some([
        (info.dwFileVersionMS >> 16) as u16,
        info.dwFileVersionMS as u16,
        (info.dwFileVersionLS >> 16) as u16,
        info.dwFileVersionLS as u16,
    ])
}

/// Reads the file version of a Windows executable. Not available here.
#[cfg(not(windows))]
pub fn file_version(_path: &Path) -> Option<Version> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_without_a_version_resource_have_no_version() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Game.exe");
        std::fs::write(&file, b"not an executable").unwrap();
        assert_eq!(file_version(&file), None);
        assert_eq!(file_version(&dir.path().join("missing.exe")), None);
        assert_eq!(to_string([1, 10, 984, 0]), "1.10.984.0");
    }

    #[cfg(windows)]
    #[test]
    fn reads_a_real_windows_executable() {
        let windows = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let version = file_version(&windows.join("System32/notepad.exe"))
            .expect("Notepad should have a fixed file version");
        assert!(version[0] > 0);
    }
}
