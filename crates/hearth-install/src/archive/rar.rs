use super::{ExtractCancel, Extraction, cancelled};
use crate::{InstallError, Reporter};
use hearth_core::ProgressSink;
use hearth_libarchive_sys as sys;
use std::ffi::{CStr, c_void};
use std::fs::File;
use std::io::{self, Read};
use std::ptr::{self, NonNull};

pub(super) fn extract(
    input: File,
    output: &mut Extraction<'_>,
    progress: ProgressSink,
) -> Result<Reporter, InstallError> {
    #[cfg(target_os = "linux")]
    let _locale = Utf8Locale::activate()?;
    let cancel = output.cancel;
    let mut archive = Archive::open(input, cancel)?;
    let mut reporter = Reporter::new(progress, "Extracting RAR", None);
    while let Some(entry) = archive.next()? {
        output.budget.entry(&entry.name)?;
        match entry.kind {
            1 => {
                let result = output.file(&entry.name, &mut archive);
                cancelled(cancel)?;
                if result.is_err()
                    && let Some(error) = archive.data_error.take()
                {
                    return Err(error);
                }
                result?;
            }
            2 => output.directory(&entry.name)?,
            _ => return Err(InstallError::UnsafePath(entry.name.into())),
        }
        reporter.advance(entry.name);
    }
    Ok(reporter)
}

// libarchive converts RAR4 Unicode names through the active C locale.
#[cfg(target_os = "linux")]
struct Utf8Locale {
    locale: libc::locale_t,
    previous: libc::locale_t,
}

#[cfg(target_os = "linux")]
impl Utf8Locale {
    fn activate() -> Result<Self, InstallError> {
        let error = || {
            InstallError::Rar(format!(
                "couldn't select the UTF-8 locale: {}",
                io::Error::last_os_error()
            ))
        };
        // SAFETY: The C string is static and the null base requests a new
        // locale. uselocale changes only the current thread's locale.
        unsafe {
            let locale = libc::newlocale(libc::LC_CTYPE_MASK, c"C.UTF-8".as_ptr(), ptr::null_mut());
            if locale.is_null() {
                return Err(error());
            }
            let previous = libc::uselocale(locale);
            if previous.is_null() {
                let error = error();
                libc::freelocale(locale);
                return Err(error);
            }
            Ok(Self { locale, previous })
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for Utf8Locale {
    fn drop(&mut self) {
        // SAFETY: This guard stays on the originating thread. Restore the
        // previous locale before freeing the one the guard owns.
        unsafe {
            libc::uselocale(self.previous);
            libc::freelocale(self.locale);
        }
    }
}

struct Entry {
    name: String,
    kind: std::ffi::c_int,
}

struct Archive<'a> {
    raw: NonNull<sys::Archive>,
    input: NonNull<Input<'a>>,
    data_error: Option<InstallError>,
}

struct Input<'a> {
    file: File,
    cancel: ExtractCancel<'a>,
    buffer: [u8; 64 * 1024],
    error: Option<io::Error>,
}

impl<'a> Archive<'a> {
    fn open(file: File, cancel: ExtractCancel<'a>) -> Result<Self, InstallError> {
        // SAFETY: libarchive returns an owned handle or null.
        let raw = NonNull::new(unsafe { sys::archive_read_new() })
            .ok_or(InstallError::ArchiveMemoryLimit)?;
        let input = NonNull::from(Box::leak(Box::new(Input {
            file,
            cancel,
            buffer: [0; 64 * 1024],
            error: None,
        })));
        let mut archive = Self {
            raw,
            input,
            data_error: None,
        };
        // SAFETY: The handle is valid and unused. Only these two format
        // readers are registered. The boxed input lives until after read_free.
        unsafe {
            archive.check(sys::archive_read_support_format_rar(raw.as_ptr()))?;
            archive.check(sys::archive_read_support_format_rar5(raw.as_ptr()))?;
            archive.check(sys::archive_read_open2(
                raw.as_ptr(),
                input.as_ptr().cast(),
                None,
                Some(read_input),
                None,
                None,
            ))?;
        }
        Ok(archive)
    }

    fn next(&mut self) -> Result<Option<Entry>, InstallError> {
        // SAFETY: Only this reader owns the input and callbacks are synchronous.
        cancelled(unsafe { (*self.input.as_ptr()).cancel })?;
        let mut entry = ptr::null_mut();
        // SAFETY: The entry is owned by the reader, and its fields are
        // copied here before another read can invalidate them.
        unsafe {
            let status = sys::archive_read_next_header(self.raw.as_ptr(), &raw mut entry);
            if status == sys::EOF {
                return Ok(None);
            }
            self.check(status)?;
            let entry =
                NonNull::new(entry).ok_or_else(|| InstallError::Rar("missing entry".into()))?;
            if sys::archive_entry_is_encrypted(entry.as_ptr()) != 0 {
                return Err(InstallError::EncryptedRar);
            }
            let name = sys::archive_entry_pathname_utf8(entry.as_ptr());
            if name.is_null() {
                return Err(InstallError::Rar("a file name could not be decoded".into()));
            }
            let name = CStr::from_ptr(name)
                .to_str()
                .map_err(|_| InstallError::Rar("a file name is invalid".into()))?
                .to_owned();
            Ok(Some(Entry {
                name,
                kind: sys::hearth_rar_entry_kind(entry.as_ptr()),
            }))
        }
    }

    fn check(&mut self, status: std::ffi::c_int) -> Result<(), InstallError> {
        if status == sys::OK {
            Ok(())
        } else {
            Err(self.error())
        }
    }

    fn error(&mut self) -> InstallError {
        // SAFETY: Borrow only these fields. Libarchive may still hold a
        // pointer into the separate input buffer until the next callback.
        if unsafe { (*self.input.as_ptr()).cancel }.is_cancelled() {
            return InstallError::Cancelled;
        }
        if let Some(error) = unsafe { (*self.input.as_ptr()).error.take() } {
            return InstallError::Rar(error.to_string());
        }
        // SAFETY: The status and error string belong to the live handle.
        let encrypted = unsafe { sys::archive_read_has_encrypted_entries(self.raw.as_ptr()) };
        if encrypted > 0 {
            return InstallError::EncryptedRar;
        }
        let message = unsafe { sys::archive_error_string(self.raw.as_ptr()) };
        if message.is_null() {
            return InstallError::Rar("couldn't read the archive".into());
        }
        let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
        match message.as_ref() {
            "RAR solid archive support unavailable" => InstallError::SolidRar4,
            "Multi-volume RAR archives are not supported" => InstallError::MultiVolumeRar,
            "Unsafe RAR reparse point" | "Unsafe RAR link" => {
                InstallError::UnsafePath("RAR link or reparse point".into())
            }
            _ => InstallError::Rar(message.into_owned()),
        }
    }
}

impl Read for Archive<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // SAFETY: libarchive writes into the borrowed buffer for this call only.
        let size = unsafe {
            sys::archive_read_data(self.raw.as_ptr(), buffer.as_mut_ptr().cast(), buffer.len())
        };
        if size < 0 {
            let error = self.error();
            let message = error.to_string();
            self.data_error = Some(error);
            return Err(io::Error::new(io::ErrorKind::InvalidData, message));
        }
        Ok(size as usize)
    }
}

impl Drop for Archive<'_> {
    fn drop(&mut self) {
        // SAFETY: This is the only owner. The input remains live through free.
        unsafe {
            sys::archive_read_free(self.raw.as_ptr());
            drop(Box::from_raw(self.input.as_ptr()));
        };
    }
}

unsafe extern "C" fn read_input(
    _archive: *mut sys::Archive,
    context: *mut c_void,
    data: *mut *const c_void,
) -> isize {
    // SAFETY: open2 registered this boxed input. Libarchive calls it
    // synchronously and borrows its buffer until the next callback.
    let input = unsafe { &mut *context.cast::<Input<'_>>() };
    if input.cancel.is_cancelled() {
        return -1;
    }
    loop {
        match input.file.read(&mut input.buffer) {
            Ok(count) => {
                unsafe { *data = input.buffer.as_ptr().cast() };
                return count as isize;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                input.error = Some(error);
                return -1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    unsafe extern "C" {
        fn archive_read_data_block(
            archive: *mut sys::Archive,
            data: *mut *const c_void,
            size: *mut usize,
            offset: *mut i64,
        ) -> std::ffi::c_int;
    }

    #[test]
    fn rar5_stored_reports_the_unpacked_offset_at_eof() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("stored.rar");
        for bytes in [
            include_bytes!("../../tests/fixtures/rar5-stored.rar").as_slice(),
            include_bytes!("../../tests/fixtures/rar5-stored-unknown-size.rar").as_slice(),
        ] {
            std::fs::write(&path, bytes).unwrap();
            let flag = AtomicBool::new(false);
            let mut archive = Archive::open(File::open(&path).unwrap(), (&flag).into()).unwrap();
            assert_eq!(archive.next().unwrap().unwrap().name, "stored.txt");
            let mut data = ptr::null();
            let mut size = 0;
            let mut offset = -1;
            // SAFETY: The archive and out parameters are live for both calls.
            let status = unsafe {
                archive_read_data_block(archive.raw.as_ptr(), &mut data, &mut size, &mut offset)
            };
            assert_eq!((status, size, offset), (sys::OK, 19, 0));
            let status = unsafe {
                archive_read_data_block(archive.raw.as_ptr(), &mut data, &mut size, &mut offset)
            };
            assert_eq!((status, size, offset), (sys::EOF, 0, 19));
        }
    }
}
