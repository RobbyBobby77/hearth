use std::path::Path;

#[cfg(not(windows))]
pub fn recycle(path: &Path) -> std::io::Result<()> {
    trash::delete(path).map_err(std::io::Error::other)
}

#[cfg(windows)]
pub fn recycle(path: &Path) -> std::io::Result<()> {
    recycle_windows(path).map_err(std::io::Error::other)
}

#[cfg(windows)]
fn recycle_windows(path: &Path) -> windows::core::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{
        BHID_Transfer, FOLDERID_RecycleBinFolder, IShellItem, ITransferSource, KF_FLAG_DEFAULT,
        SHCreateItemFromParsingName, SHGetKnownFolderItem, TSF_NORMAL,
    };
    use windows::core::PCWSTR;

    struct ComApartment;
    impl Drop for ComApartment {
        fn drop(&mut self) {
            // SAFETY: This guard only exists after successful initialization on this thread.
            unsafe { CoUninitialize() };
        }
    }

    // Canonical Windows paths use verbatim prefixes. The Shell wants the
    // corresponding drive or UNC parsing name.
    let mut components = path.components();
    let parsing_name = match components.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::VerbatimDisk(letter) => {
                let mut name = std::ffi::OsString::from(format!("{}:", char::from(letter)));
                name.push(components.as_path());
                name
            }
            Prefix::VerbatimUNC(server, share) => {
                let mut name = std::ffi::OsString::from(r"\\");
                name.push(server);
                name.push(r"\");
                name.push(share);
                name.push(components.as_path());
                name
            }
            _ => path.as_os_str().to_owned(),
        },
        _ => path.as_os_str().to_owned(),
    };
    let path: Vec<_> = parsing_name.encode_wide().chain([0]).collect();
    // SAFETY: The path is NUL-terminated and lives for the duration of the call.
    // The apartment remains initialized until all Shell interfaces are dropped.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = ComApartment;
        let source: IShellItem = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)?;
        let parent = source.GetParent()?;
        let transfer: ITransferSource = parent.BindToHandler(None, &BHID_Transfer)?;
        let bin: IShellItem = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        transfer.RecycleItem(&source, &bin, TSF_NORMAL.0 as u32)?;
    }
    Ok(())
}
