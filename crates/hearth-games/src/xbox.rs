//! Best-effort Xbox / Game Pass discovery.
//!
//! Looks at `XboxGames` (including the folder named by a drive's `.GamingRoot`)
//! and at `ModifiableWindowsApps` / `WindowsApps`. A package is identified by
//! the `Identity Name` in `appxmanifest.xml` when that file is present.

use std::path::{Path, PathBuf};

use hearth_core::{GameDef, GameStore};

use crate::DetectedInstall;
use crate::util::{is_not_found, push_install, read_text, warn_skip};

const SKIP_DIRS: &[&str] = &[
    "data", "meshes", "textures", "sound", "sounds", "music", "video", "videos",
];

pub(crate) fn parse_gaming_root(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() < 8 || &bytes[..4] != b"RGBX" {
        return Err("not an RGBX .GamingRoot".to_string());
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 1 {
        return Err(format!("unsupported .GamingRoot version {version}"));
    }
    let units: Vec<u16> = bytes[8..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| u16::from_le_bytes(*chunk))
        .collect();
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    let path = String::from_utf16_lossy(&units[..end]);
    let path = path.trim_end_matches('\0').to_string();
    if path.is_empty() {
        return Err("empty .GamingRoot path".to_string());
    }
    Ok(path)
}

pub(crate) fn scan_xbox_roots(roots: &[PathBuf], defs: &[GameDef]) -> Vec<DetectedInstall> {
    let mut found = Vec::new();
    for root in roots {
        if !root.exists() {
            continue;
        }
        let windows_apps = is_windows_apps(root);
        consider_package(root, defs, &mut found);
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(err) if is_not_found(&err) => continue,
            Err(err) => {
                warn_skip("xbox root", root, &err);
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    warn_skip("xbox root", root, &err);
                    continue;
                }
            };
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(err) => {
                    warn_skip("xbox entry", &entry.path(), &err);
                    continue;
                }
            };
            if file_type.is_symlink() || !file_type.is_dir() {
                continue;
            }
            if windows_apps {
                let name = entry.file_name();
                if !folder_names_xbox_game(&name.to_string_lossy(), defs) {
                    continue;
                }
            }
            consider_package(&entry.path(), defs, &mut found);
        }
    }
    found
}

#[cfg(windows)]
pub(crate) fn scan_installed(defs: &[GameDef]) -> Vec<DetectedInstall> {
    #[cfg(windows)]
    {
        scan_xbox_roots(&xbox_roots(), defs)
    }
    #[cfg(not(windows))]
    {
        let _ = defs;
        Vec::new()
    }
}

/// Games in `XboxGames` folders: the folder's name, where the game is, and
/// the package's identity. `WindowsApps` doesn't let other programs look.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn titles_in(root: &Path) -> Vec<(String, PathBuf, Option<String>)> {
    let entries = std::fs::read_dir(root).into_iter().flatten().filter_map(Result::ok);
    entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let content = entry.path().join("Content");
            let manifest = content.join("appxmanifest.xml");
            let identity = manifest.is_file().then(|| read_identity(&manifest)).flatten();
            Some((entry.file_name().into_string().ok()?, content.is_dir().then_some(content)?, identity))
        })
        .collect()
}

#[cfg(windows)]
pub(crate) fn installed_titles() -> Vec<(String, PathBuf, Option<String>)> {
    xbox_roots()
        .iter()
        .filter(|root| !is_windows_apps(root))
        .flat_map(|root| titles_in(root))
        .collect()
}

#[cfg(windows)]
fn xbox_roots() -> Vec<PathBuf> {
    use crate::util::push_unique;

    let mut roots = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(dir) = std::env::var_os(var) {
            let dir = PathBuf::from(dir);
            push_unique(&mut roots, dir.join("ModifiableWindowsApps"));
            push_unique(&mut roots, dir.join("WindowsApps"));
        }
    }
    for drive in crate::winutil::fixed_drive_roots() {
        push_unique(&mut roots, drive.join("XboxGames"));
        let marker = drive.join(".GamingRoot");
        match std::fs::read(&marker) {
            Ok(bytes) => match parse_gaming_root(&bytes) {
                Ok(relative) => {
                    let relative = relative.trim_matches(['\\', '/']);
                    if !relative.is_empty() {
                        push_unique(&mut roots, drive.join(relative));
                    }
                }
                Err(err) => {
                    tracing::warn!(path = %marker.display(), error = %err, "skipping .GamingRoot")
                }
            },
            Err(err) if is_not_found(&err) => {}
            Err(err) => {
                tracing::warn!(path = %marker.display(), error = %err, "skipping .GamingRoot")
            }
        }
    }
    roots
}

fn consider_package(dir: &Path, defs: &[GameDef], out: &mut Vec<DetectedInstall>) {
    // `XboxGames\<Name>\Content\appxmanifest.xml` is the usual layout; a
    // package root can also hold the manifest itself.
    let manifest = [dir.join("appxmanifest.xml"), dir.join("Content").join("appxmanifest.xml")]
        .into_iter()
        .find(|path| path.is_file());
    if let Some(manifest) = manifest {
        if let Some(name) = read_identity(&manifest)
            && let Some(def) = find_xbox_def(defs, &name)
        {
            match xbox_install(dir, def).or_else(|| find_exe(dir, def, 3)) {
                Some(install) => push_install(out, &def.id, install, GameStore::Xbox),
                None => tracing::warn!(
                    path = %dir.display(),
                    identity = %name,
                    "xbox package matched but the executable was not found"
                ),
            }
        }
        return;
    }

    // No manifest: only a game-specific executable counts. Every Game Pass
    // title ships the shared gamelaunchhelper.exe.
    for def in defs {
        if def.store_ids.xbox.is_empty() {
            continue;
        }
        if let Some(install) = xbox_install(dir, def)
            && !crate::launch::is_shared_xbox_launcher(&crate::launch::game_executable(def, &install))
        {
            push_install(out, &def.id, install, GameStore::Xbox);
        }
    }
}

fn find_xbox_def<'a>(defs: &'a [GameDef], identity: &str) -> Option<&'a GameDef> {
    defs.iter().find(|def| {
        def.store_ids
            .xbox
            .iter()
            .any(|id| id.eq_ignore_ascii_case(identity))
    })
}

pub(crate) fn read_identity(path: &Path) -> Option<String> {
    let text = match read_text(path) {
        Ok(text) => text,
        Err(err) if is_not_found(&err) => return None,
        Err(err) => {
            warn_skip("appxmanifest", path, &err);
            return None;
        }
    };
    match appx_identity_name(&text) {
        Some(name) => Some(name),
        None => {
            tracing::warn!(path = %path.display(), "appxmanifest has no Identity Name");
            None
        }
    }
}

fn appx_identity_name(xml: &str) -> Option<String> {
    let lower = xml.to_ascii_lowercase();
    let start = lower.find("<identity")?;
    let after = xml.get(start..)?;
    let end = after.find('>')?;
    let name = xml_attr(&after[..end], "name")?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Attribute value inside one tag. `name` matches `Name` and ignores a longer
/// attribute that merely contains those letters.
fn xml_attr<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let key = key.to_ascii_lowercase();
    let mut from = 0;
    while let Some(relative) = lower[from..].find(&key) {
        let at = from + relative;
        let boundary = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric();
        let after = at + key.len();
        if boundary && after <= tag.len() {
            let rest_lower = &lower[after..];
            let rest = &tag[after..];
            let trimmed = rest_lower.trim_start();
            if let Some(stripped) = trimmed.strip_prefix('=') {
                let spaces = rest_lower.len() - trimmed.len();
                let value = rest[spaces + 1..].trim_start();
                // `stripped` is only used to confirm the '='. The value is read
                // from the original tag so the identity keeps its case.
                let _ = stripped;
                let mut chars = value.chars();
                let quote = chars.next()?;
                if quote == '"' || quote == '\'' {
                    let value = &value[quote.len_utf8()..];
                    let end = value.find(quote)?;
                    return Some(&value[..end]);
                }
            }
        }
        from = at + key.len();
    }
    None
}

fn xbox_install(dir: &Path, def: &GameDef) -> Option<PathBuf> {
    let content = dir.join("Content");
    [dir.to_path_buf(), content.clone()]
        .into_iter()
        .find_map(|root| {
            if crate::verify_install(def, &root) {
                Some(root)
            } else {
                crate::util::localized_install(def, &root)
            }
        })
        .or_else(|| {
            std::fs::read_dir(content)
                .ok()?
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .find(|path| crate::verify_install(def, path))
        })
}

fn find_exe(dir: &Path, def: &GameDef, depth: u32) -> Option<PathBuf> {
    if crate::verify_install(def, dir) {
        return Some(dir.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let file_type = entry.file_type().ok()?;
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if SKIP_DIRS.iter().any(|skip| name.eq_ignore_ascii_case(skip)) {
            continue;
        }
        if let Some(found) = find_exe(&entry.path(), def, depth - 1) {
            return Some(found);
        }
    }
    None
}

fn is_windows_apps(root: &Path) -> bool {
    root.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("WindowsApps"))
}

fn folder_names_xbox_game(name: &str, defs: &[GameDef]) -> bool {
    let lower = name.to_ascii_lowercase();
    defs.iter().any(|def| {
        def.store_ids
            .xbox
            .iter()
            .any(|id| lower.contains(&id.to_ascii_lowercase()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin_games;
    use hearth_core::GameId;

    #[test]
    fn kingdom_come_xbox_requires_the_package_identity() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["Other Game", "Kingdom Come"] {
            let content = temp.path().join(name).join("Content");
            std::fs::create_dir_all(&content).unwrap();
            std::fs::write(content.join("gamelaunchhelper.exe"), []).unwrap();
        }
        std::fs::write(
            temp.path().join("Kingdom Come/Content/appxmanifest.xml"),
            r#"<Package><Identity Name="DeepSilver.77536C3FE941" /></Package>"#,
        ).unwrap();
        let def = crate::find_game(&GameId::new("kingdomcomedeliverance2")).unwrap();
        let found = scan_xbox_roots(&[temp.path().to_path_buf()], &[def]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, temp.path().join("Kingdom Come/Content"));
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .collect()
    }

    #[test]
    fn gaming_root_is_rgbx_plus_utf16() {
        let mut bytes = b"RGBX".to_vec();
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend(utf16("XboxGames\\"));
        bytes.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(parse_gaming_root(&bytes).unwrap(), "XboxGames\\");
        assert!(parse_gaming_root(b"nope").is_err());
    }

    #[test]
    fn identity_name_ignores_other_tags() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<Package>
  <Properties><DisplayName>Name="not-the-package"</DisplayName></Properties>
  <Identity
    Name="BethesdaSoftworks.SkyrimSE-PC"
    Publisher="CN=Microsoft Corporation"
    Version="1.0.0.0" />
</Package>"#;
        assert_eq!(
            appx_identity_name(xml).as_deref(),
            Some("BethesdaSoftworks.SkyrimSE-PC")
        );
    }

    #[test]
    fn finds_a_package_and_a_locale_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("XboxGames");
        let content = root.join("Skyrim").join("Content");
        std::fs::create_dir_all(&content).unwrap();
        std::fs::write(content.join("SkyrimSE.exe"), b"").unwrap();
        std::fs::write(
            root.join("Skyrim").join("appxmanifest.xml"),
            r#"<Package><Identity Name="BethesdaSoftworks.SkyrimSE-PC" /></Package>"#,
        )
        .unwrap();

        let locale = root
            .join("NewVegas")
            .join("Content")
            .join("Fallout New Vegas English");
        std::fs::create_dir_all(&locale).unwrap();
        std::fs::write(locale.join("FalloutNV.exe"), b"").unwrap();

        let found = scan_xbox_roots(&[root], &builtin_games());
        assert!(found.iter().any(|install| {
            install.game == GameId::new("skyrimse")
                && install.store == GameStore::Xbox
                && install.path == content
        }));
        assert!(
            found.iter().any(|install| {
                install.game == GameId::new("falloutnv") && install.path == locale
            })
        );
    }

    #[test]
    fn finds_oblivion_remastered_xbox_content_and_windowsapps_package() {
        use hearth_core::oblivion_remastered as obr;

        let temp = tempfile::tempdir().unwrap();
        let xbox = temp.path().join("XboxGames");
        let retail = xbox.join("The Elder Scrolls IV- Oblivion Remastered/Content");
        let other = xbox.join("Other Game/Content");
        let windows_apps = temp.path().join("WindowsApps");
        let package = windows_apps.join("BethesdaSoftworks.ProjectAltar_1.0.0.0_x64");
        for install in [&retail, &package] {
            let exe = install.join(obr::XBOX_SHIPPING);
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, []).unwrap();
        }
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join(obr::XBOX_LAUNCHER), []).unwrap();
        std::fs::write(
            package.join("appxmanifest.xml"),
            r#"<Package><Identity Name="BethesdaSoftworks.ProjectAltar" /></Package>"#,
        )
        .unwrap();
        let def = crate::find_game(&GameId::new("oblivionremastered")).unwrap();
        let found = scan_xbox_roots(&[xbox, windows_apps], &[def]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].path, retail);
        assert_eq!(found[1].path, package);
        assert!(found.iter().all(|item| item.store == GameStore::Xbox));
    }
}
