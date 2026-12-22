use std::io;
use std::path::{Path, PathBuf};

use crate::{DetectedInstall, GameId};
use hearth_core::GameStore;

pub(crate) fn read_text(path: &Path) -> io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(decode_bytes(&bytes))
}

/// UTF-8 (optional BOM) or UTF-16 LE (BOM, or a NUL-heavy even-length buffer).
pub(crate) fn decode_bytes(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16_le(rest);
    }
    let sample = &bytes[..bytes.len().min(64)];
    let nulls = sample.iter().filter(|byte| **byte == 0).count();
    if bytes.len() >= 4 && bytes.len().is_multiple_of(2) && nulls > sample.len() / 4 {
        return utf16_le(bytes);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn utf16_le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| u16::from_le_bytes(*chunk))
        .collect();
    String::from_utf16_lossy(&units)
}

pub(crate) fn is_not_found(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::NotFound
}

pub(crate) fn warn_skip(step: &str, path: &Path, err: &dyn std::fmt::Display) {
    tracing::warn!(
        step,
        path = %path.display(),
        error = %err,
        "skipping game detection step"
    );
}

/// Comparison key. Slashes and the `\\?\` prefix are normalized. On Windows
/// the key is ASCII-lowercased.
pub(crate) fn path_key(path: &Path) -> String {
    let mut text = path.to_string_lossy().replace('/', "\\");
    let verbatim = text.starts_with(r"\\?\");
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        text = rest.to_string();
    }
    if verbatim && let Some(rest) = text.strip_prefix(r"UNC\") {
        text = format!(r"\\{rest}");
    }
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    #[cfg(windows)]
    {
        text.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        text
    }
}

pub(crate) fn identity_key(path: &Path) -> String {
    match std::fs::canonicalize(path) {
        Ok(canonical) => path_key(&canonical),
        Err(_) => path_key(path),
    }
}

/// Trim whitespace, one pair of surrounding quotes, and a trailing slash.
/// `C:\` stays a drive root. Empty input is `None`.
#[cfg(any(windows, test))]
pub(crate) fn trim_path(raw: &str) -> Option<PathBuf> {
    let text = raw.trim().trim_matches('"').trim();
    if text.is_empty() {
        return None;
    }
    let trimmed = text.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return Some(PathBuf::from(format!("{trimmed}\\")));
    }
    Some(PathBuf::from(trimmed))
}

/// Letters and digits only, in lower case, for comparing names people type.
pub(crate) fn normalized(name: &str) -> String {
    name.chars().filter(|character| character.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// A path inside a folder, with `/` between its parts. `None` when it could
/// lead out of that folder or has a name Windows can't store.
pub(crate) fn inside(text: &str) -> Option<String> {
    let text = text.trim();
    let fits = |part: &&str| {
        !part.ends_with(['.', ' '])
            && !part.chars().any(|character| character.is_control() || "<>:\"|?*".contains(character))
            && !reserved_device(part)
    };
    let parts: Vec<&str> = text.split(['/', '\\']).filter(|part| !matches!(*part, "" | ".")).collect();
    (!text.starts_with(['/', '\\']) && !parts.is_empty() && parts.iter().all(fits)).then(|| parts.join("/"))
}

/// Names such as `NUL` and `COM1.txt`, which Windows treats as devices.
fn reserved_device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|port| {
            stem.strip_prefix(port).is_some_and(|number| matches!(number.as_bytes(), [b'1'..=b'9']))
        })
}

/// Whether any folder in this path is for saves or personal files.
pub(crate) fn personal(path: &str) -> bool {
    const NAMES: [&str; 12] = [
        "save", "saves", "saved", "savegame", "savegames", "savedata", "savedgames", "savefiles", "profiles", "documents",
        "mydocuments", "appdata",
    ];
    path.split('/').any(|part| part.is_ascii() && NAMES.contains(&part.to_ascii_lowercase().replace([' ', '_', '-'], "").as_str()))
}

pub(crate) fn push_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    let key = path_key(&path);
    if paths.iter().any(|existing| path_key(existing) == key) {
        return;
    }
    paths.push(path);
}

pub(crate) fn push_install(
    out: &mut Vec<DetectedInstall>,
    game: &GameId,
    path: PathBuf,
    store: GameStore,
) {
    if path.is_dir() {
        out.push(DetectedInstall {
            game: game.clone(),
            path,
            store,
        });
    } else {
        tracing::debug!(
            path = %path.display(),
            store = ?store,
            "install path is not a directory"
        );
    }
}

/// Older Bethesda releases put each translated game in a separate directory.
/// Use the English release if present, matching Vortex's default, then try
/// the other shipped editions in a stable order.
#[cfg(any(windows, test))]
pub(crate) fn localized_install(def: &hearth_core::GameDef, root: &Path) -> Option<PathBuf> {
    let prefix = match def.id.as_str() {
        "fallout3" => "Fallout 3 GOTY",
        "oblivion" => "Oblivion GOTY",
        _ => return None,
    };
    ["English", "French", "German", "Italian", "Spanish"]
        .into_iter()
        .map(|language| root.join(format!("{prefix} {language}")))
        .find(|path| crate::verify_install(def, path))
}
