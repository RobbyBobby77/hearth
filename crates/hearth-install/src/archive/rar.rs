use super::{Extraction, ExtractionBudget, cancelled};
use crate::{InstallError, Reporter};
use hearth_core::ProgressSink;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::atomic::AtomicBool;
use unrar::error::{Code, UnrarError, When};
use unrar_sys as rar;

pub(super) fn extract(
    path: &Path,
    output: &mut Extraction<'_>,
    progress: ProgressSink,
) -> Result<Reporter, InstallError> {
    let archive = Archive::open(path)?;
    let mut reporter = Reporter::new(progress, "Extracting RAR", None);
    let cancel = output.cancel;
    loop {
        cancelled(cancel)?;
        let mut header = rar::HeaderDataEx::default();
        // SAFETY: The handle is open and the native library writes only into
        // the initialized, correctly sized header and its configured buffers.
        let code = unsafe { rar::RARReadHeaderEx(archive.0.as_ptr(), &raw mut header) };
        if code == rar::ERAR_END_ARCHIVE {
            break;
        }
        check(code, When::Read)?;
        let name = entry_name(&header.filename_w)
            .ok_or_else(|| InstallError::UnsafePath(path.to_path_buf()))?;
        output.budget.entry(&name)?;
        const HOST_WIN32: u32 = 2;
        const HOST_UNIX: u32 = 3;
        if header.redir_type != 0
            || (header.host_os == HOST_WIN32 && header.file_attr & 0x400 != 0)
            || (header.host_os == HOST_UNIX && header.file_attr & 0xf000 == 0xa000)
        {
            return Err(InstallError::UnsafePath(name.into()));
        }
        if header.flags & rar::RHDF_DIRECTORY != 0 {
            output.directory(&name)?;
            archive.process(rar::RAR_SKIP, None)?;
        } else {
            let size = (u64::from(header.unp_size_high) << 32) | u64::from(header.unp_size);
            output.write_file(&name, |file, destination, budget| {
                let mut writer = EntryWriter {
                    file,
                    destination,
                    name: &name,
                    cancel,
                    budget,
                    remaining: size,
                    error: None,
                };
                // Test mode verifies the CRC and streams decompressed bytes
                // through the callback without giving UnRAR filesystem access
                // to the destination or extracting any archive link.
                let result = archive.process(rar::RAR_TEST, Some(&mut writer));
                if let Some(error) = writer.error {
                    return Err(error);
                }
                result?;
                if writer.remaining != 0 {
                    return Err(InstallError::RarEntrySize(name.clone().into()));
                }
                Ok(size)
            })?;
        }
        reporter.advance(name);
    }
    Ok(reporter)
}

struct Archive(NonNull<rar::Handle>);

impl Archive {
    fn open(path: &Path) -> Result<Self, InstallError> {
        let invalid = || InstallError::UnsafePath(path.to_path_buf());
        #[cfg(any(target_os = "linux", target_os = "netbsd"))]
        let name =
            std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| invalid())?;
        #[cfg(not(any(target_os = "linux", target_os = "netbsd")))]
        let name = {
            #[cfg(windows)]
            let mut name = {
                use std::os::windows::ffi::OsStrExt;
                path.as_os_str().encode_wide().collect::<Vec<_>>()
            };
            #[cfg(not(windows))]
            let mut name: Vec<rar::WCHAR> = path
                .to_str()
                .ok_or_else(invalid)?
                .chars()
                .map(|ch| ch as rar::WCHAR)
                .collect();
            if name.contains(&0) {
                return Err(invalid());
            }
            name.push(0);
            name
        };
        let mut data = rar::OpenArchiveDataEx::new(name.as_ptr(), rar::RAR_OM_EXTRACT);
        data.callback = Some(callback);
        // SAFETY: data and the NUL-terminated name are valid for this call.
        let raw = unsafe { rar::RAROpenArchiveEx(&raw mut data) };
        let archive = NonNull::new(raw.cast_mut()).map(Self);
        check(data.open_result as i32, When::Open)?;
        archive.ok_or_else(|| UnrarError::from(Code::EOpen, When::Open).into())
    }

    fn process(
        &self,
        operation: i32,
        writer: Option<&mut EntryWriter<'_>>,
    ) -> Result<(), InstallError> {
        let context = writer.map_or(0, |writer| ptr::from_mut(writer) as rar::LPARAM);
        // SAFETY: The callback is called synchronously. Clear its borrowed
        // context before leaving this call. Test and skip take no output paths.
        let code = unsafe {
            rar::RARSetCallback(self.0.as_ptr(), Some(callback), context);
            let code = rar::RARProcessFileW(self.0.as_ptr(), operation, ptr::null(), ptr::null());
            rar::RARSetCallback(self.0.as_ptr(), Some(callback), 0);
            code
        };
        check(code, When::Process)
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        // SAFETY: This is the sole owner of the native handle.
        unsafe { rar::RARCloseArchive(self.0.as_ptr()) };
    }
}

fn check(code: i32, when: When) -> Result<(), InstallError> {
    if code == rar::ERAR_SUCCESS {
        return Ok(());
    }
    Err(UnrarError::from(Code::from(code).unwrap_or(Code::Unknown), when).into())
}

fn entry_name(name: &[rar::WCHAR]) -> Option<String> {
    let end = name.iter().position(|&unit| unit == 0)?;
    #[cfg(windows)]
    return String::from_utf16(&name[..end]).ok();
    #[cfg(not(windows))]
    name[..end]
        .iter()
        .map(|&unit| char::from_u32(unit as u32))
        .collect()
}

struct EntryWriter<'a> {
    file: &'a mut File,
    destination: &'a Path,
    name: &'a str,
    cancel: &'a AtomicBool,
    budget: &'a mut ExtractionBudget,
    remaining: u64,
    error: Option<InstallError>,
}

extern "C" fn callback(
    message: rar::UINT,
    context: rar::LPARAM,
    parameter: rar::LPARAM,
    length: rar::LPARAM,
) -> i32 {
    match message {
        rar::UCM_CHANGEVOLUME | rar::UCM_CHANGEVOLUMEW if length == rar::RAR_VOL_ASK => -1,
        rar::UCM_NEEDPASSWORD | rar::UCM_NEEDPASSWORDW => -1,
        rar::UCM_PROCESSDATA if context != 0 => {
            // SAFETY: process installed this exclusive writer for this call.
            let writer = unsafe { &mut *(context as *mut EntryWriter<'_>) };
            let result = cancelled(writer.cancel).and_then(|()| {
                let Ok(length) = usize::try_from(length) else {
                    return Err(InstallError::RarEntrySize(writer.name.into()));
                };
                if length == 0 {
                    return Ok(());
                }
                writer.budget.expanded(length)?;
                if parameter == 0 || length as u64 > writer.remaining {
                    return Err(InstallError::RarEntrySize(writer.name.into()));
                }
                // SAFETY: UnRAR provides a live buffer of length bytes for
                // UCM_PROCESSDATA, valid until this callback returns.
                let bytes = unsafe { std::slice::from_raw_parts(parameter as *const u8, length) };
                writer
                    .file
                    .write_all(bytes)
                    .map_err(|e| InstallError::io(writer.destination, e))?;
                writer.remaining -= length as u64;
                Ok(())
            });
            if let Err(error) = result {
                writer.error = Some(error);
                return -1;
            }
            0
        }
        _ => 0,
    }
}
