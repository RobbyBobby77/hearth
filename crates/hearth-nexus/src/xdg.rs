use crate::NexusError;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const DESKTOP: &str = "app.hearth.modmanager-nxm.desktop";
const SCHEME: &str = "x-scheme-handler/nxm";

fn desktop_path() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("applications").join(DESKTOP))
}

fn desktop_entry(exe: &Path) -> Result<String, NexusError> {
    let path = exe
        .to_str()
        .filter(|path| exe.is_absolute() && !path.chars().any(char::is_control))
        .ok_or_else(|| {
            NexusError::Unsupported("The launcher needs an absolute UTF-8 path.".into())
        })?;
    // Exec quoting happens after desktop-entry value unescaping.
    let quoted = path.chars().fold(String::new(), |mut text, ch| {
        match ch {
            '\\' => text.push_str("\\\\\\\\"),
            '`' | '$' | '"' => {
                text.push_str("\\\\");
                text.push(ch);
            }
            '%' => text.push_str("%%"),
            _ => text.push(ch),
        }
        text
    });
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Hearth\nExec=\"{quoted}\" %u\nNoDisplay=true\nMimeType={SCHEME};\n"
    ))
}

fn mime_command(args: &[&str]) -> Result<Output, NexusError> {
    let output = Command::new("xdg-mime")
        .args(args)
        .output()
        .map_err(|error| NexusError::Unsupported(format!("Couldn't run xdg-mime: {error}")))?;
    if !output.status.success() {
        return Err(NexusError::Unsupported(
            "Couldn't register the NXM link handler with xdg-mime.".into(),
        ));
    }
    Ok(output)
}

pub(crate) fn register(exe: &Path) -> Result<(), NexusError> {
    let entry = desktop_entry(exe)?;
    let path = desktop_path().ok_or_else(|| {
        NexusError::Unsupported("Couldn't locate the desktop applications folder.".into())
    })?;
    let directory = path.parent().expect("desktop entry has a parent");
    // Amethyst's Nexus/nxm_handler.py uses the same per-user XDG registration.
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(entry.as_bytes())?;
        file.as_file()
            .set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
        file.persist(&path)?;
        Ok(())
    };
    write().map_err(|error| {
        NexusError::Unsupported(format!("Couldn't write the NXM desktop entry: {error}"))
    })?;
    mime_command(&["default", DESKTOP, SCHEME])?;
    Ok(())
}

pub fn nxm_handler_is_registered(exe: &Path) -> bool {
    let Some(path) = desktop_path() else {
        return false;
    };
    let Ok(expected) = desktop_entry(exe) else {
        return false;
    };
    std::fs::read_to_string(path).is_ok_and(|entry| entry == expected)
        && mime_command(&["query", "default", SCHEME])
            .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).trim() == DESKTOP)
}
