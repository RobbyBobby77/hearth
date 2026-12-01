use crate::error::NexusError;
use std::path::Path;

/// Register `exe` as the handler for `nxm://` links under
/// `HKCU\Software\Classes\nxm`.
///
/// Writes the URL Protocol value and `shell\open\command` =
/// `"<exe>" "%1"` on Windows. On Linux it writes a user desktop entry and
/// registers it with XDG MIME applications.
///
/// `exe` should be an absolute path. A path containing `"` is rejected so the
/// command line cannot be split.
pub fn register_nxm_handler(exe: &Path) -> Result<(), NexusError> {
    #[cfg(windows)]
    {
        write_handler(exe, r"Software\Classes\nxm")
    }
    #[cfg(target_os = "linux")]
    {
        crate::xdg::register(exe)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = exe;
        Err(NexusError::Unsupported(
            "nxm handler registration is only available on Windows".into(),
        ))
    }
}

/// Command stored at `shell\open\command`.
pub fn nxm_open_command(exe: &Path) -> Result<String, NexusError> {
    if exe.as_os_str().is_empty() {
        return Err(NexusError::Registry("executable path is empty".into()));
    }
    let rendered = exe.to_string_lossy();
    if rendered.contains('"') {
        return Err(NexusError::Registry(
            "executable path contains a quote".into(),
        ));
    }
    Ok(format!("\"{rendered}\" \"%1\""))
}

#[cfg(windows)]
fn write_handler(exe: &Path, key_path: &str) -> Result<(), NexusError> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

    let command = nxm_open_command(exe)?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey_with_flags(key_path, KEY_WRITE)
        .map_err(|err| NexusError::Registry(err.to_string()))?;
    key.set_value("", &"URL:NXM Protocol")
        .map_err(|err| NexusError::Registry(err.to_string()))?;
    key.set_value("URL Protocol", &"")
        .map_err(|err| NexusError::Registry(err.to_string()))?;
    let (command_key, _) = key
        .create_subkey_with_flags(r"shell\open\command", KEY_READ | KEY_WRITE)
        .map_err(|err| NexusError::Registry(err.to_string()))?;
    command_key
        .set_value("", &command)
        .map_err(|err| NexusError::Registry(err.to_string()))?;
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

    #[test]
    fn command_quotes_the_executable() {
        let command = nxm_open_command(Path::new(r"C:\Program Files\Hearth\hearth.exe")).unwrap();
        assert_eq!(command, r#""C:\Program Files\Hearth\hearth.exe" "%1""#);
    }

    #[test]
    fn rejects_a_quote_in_the_path() {
        let err = nxm_open_command(Path::new(r#"C:\bad"path\hearth.exe"#)).unwrap_err();
        assert!(matches!(err, NexusError::Registry(_)));
    }

    #[test]
    fn writes_and_removes_a_private_protocol_key() {
        let path = format!(
            r"Software\Classes\hearth-nxm-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let _guard = RegGuard(path.clone());
        let exe = Path::new(r"C:\Games\Hearth\hearth.exe");
        write_handler(exe, &path).unwrap();

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = hkcu.open_subkey_with_flags(&path, KEY_READ).unwrap();
        let default_value: String = key.get_value("").unwrap();
        let protocol: String = key.get_value("URL Protocol").unwrap();
        let command_key = key
            .open_subkey_with_flags(r"shell\open\command", KEY_READ)
            .unwrap();
        let command: String = command_key.get_value("").unwrap();
        assert_eq!(default_value, "URL:NXM Protocol");
        assert_eq!(protocol, "");
        assert_eq!(command, nxm_open_command(exe).unwrap());
    }

    struct RegGuard(String);

    impl Drop for RegGuard {
        fn drop(&mut self) {
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let _ = hkcu.delete_subkey_all(&self.0);
        }
    }
}

#[cfg(all(test, not(any(windows, target_os = "linux"))))]
mod tests {
    use super::*;

    #[test]
    fn registration_reports_unsupported() {
        let err = register_nxm_handler(Path::new("/usr/bin/hearth")).unwrap_err();
        assert!(matches!(err, NexusError::Unsupported(_)));
    }
}
