//! What Hearth can tell about a downloaded mod from its files alone, before
//! it knows how the mod's game loads mods.

use crate::{InstallError, paths, simple};
use hearth_core::install_rules::Framework;
use serde::Serialize;
use std::fs;
use std::io::Read;
use std::path::Path;

const MAX_LIBRARIES: usize = 40;
const MAX_LIBRARY_BYTES: u64 = 32 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModSample {
    /// Every file, as its path inside the archive.
    pub files: Vec<SampleFile>,
    /// Mod loaders the mod's own code was built against.
    pub needs: Vec<Framework>,
    /// The archive is this mod loader itself, not a mod.
    pub loader: Option<&'static str>,
    /// It asks questions while it installs.
    pub has_installer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SampleFile {
    pub path: String,
    pub size: u64,
}

impl ModSample {
    /// Files someone would open to find out how to install the mod.
    pub fn text_files(&self) -> impl Iterator<Item = &SampleFile> {
        self.files.iter().filter(|file| is_text(&file.path))
    }

    /// Files that run when someone opens them.
    pub fn programs(&self) -> impl Iterator<Item = &SampleFile> {
        self.files.iter().filter(|file| {
            matches!(extension(&file.path).as_str(), "exe" | "msi" | "bat" | "cmd" | "ps1" | "vbs" | "com" | "scr")
        })
    }

    pub fn has_extension(&self, wanted: &str) -> bool {
        self.files.iter().any(|file| extension(&file.path) == wanted)
    }

    /// Names at the top of the archive, folders with a slash at the end.
    pub fn top_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for file in &self.files {
            let name = file.path.split_once('/').map_or_else(|| file.path.clone(), |(top, _)| format!("{top}/"));
            if names.last() != Some(&name) && !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}

/// Looks an extracted mod over. Nothing in it is run or changed.
pub fn inspect_mod(extracted: &Path) -> Result<ModSample, InstallError> {
    let mut sample = ModSample { has_installer: simple::has_fomod(extracted)?, ..Default::default() };
    let mut libraries = 0;
    for file in paths::files(extracted)? {
        let size = fs::metadata(&file.src).map_err(|error| InstallError::io(&file.src, error))?.len();
        if extension(&file.dst) == "dll" && libraries < MAX_LIBRARIES {
            libraries += 1;
            for framework in built_against(&file.src).map_err(|error| InstallError::io(&file.src, error))? {
                if !sample.needs.contains(&framework) {
                    sample.needs.push(framework);
                }
            }
        }
        sample.files.push(SampleFile { path: file.dst, size });
    }
    sample.loader = loader(&sample.files);
    if sample.loader.is_some() {
        // A loader's own files are built against itself.
        sample.needs.clear();
    }
    Ok(sample)
}

/// Reads one text file from an extracted mod, cut to `limit` bytes. The flag
/// says whether something was cut off.
pub fn read_mod_text(extracted: &Path, file: &str, limit: usize) -> Result<(String, bool), InstallError> {
    let relative = paths::relative(file)?;
    if !is_text(&relative) {
        return Err(InstallError::NotText(relative));
    }
    let path = paths::find(extracted, &relative)?;
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| InstallError::io(&path, error))?;
    let cut = bytes.len() > limit;
    bytes.truncate(limit);
    Ok((decode(&bytes), cut))
}

fn decode(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|pair| unit(*pair)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)).into_owned(),
    }
}

fn extension(path: &str) -> String {
    simple::extension(path.rsplit('/').next().unwrap_or(path)).to_ascii_lowercase()
}

fn is_text(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    matches!(
        extension(path).as_str(),
        "txt" | "md" | "nfo" | "json" | "ini" | "cfg" | "conf" | "toml" | "yaml" | "yml" | "xml" | "html" | "htm" | "log" | "csv" | "lua"
    ) || matches!(name.as_str(), "readme" | "install" | "license" | "licence" | "changelog")
}

fn loader(files: &[SampleFile]) -> Option<&'static str> {
    let has = |end: &str| {
        files.iter().any(|file| {
            let path = file.path.to_ascii_lowercase();
            path == end || path.ends_with(&format!("/{end}"))
        })
    };
    if has("bepinex/core/bepinex.dll") || has("bepinex/core/bepinex.core.dll") {
        Some("BepInEx")
    } else if has("melonloader/net6/melonloader.dll") || has("melonloader/net35/melonloader.dll") || has("melonloader/melonloader.dll") {
        Some("MelonLoader")
    } else if has("ue4ss.dll") {
        Some("UE4SS")
    } else {
        None
    }
}

/// .NET keeps the names of the libraries a file uses as plain text, each
/// between two zero bytes.
fn built_against(path: &Path) -> std::io::Result<Vec<Framework>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(MAX_LIBRARY_BYTES).read_to_end(&mut bytes)?;
    let names = |name: &[u8]| {
        bytes.windows(name.len() + 2).any(|window| window[0] == 0 && &window[1..=name.len()] == name && matches!(window[name.len() + 1], 0 | b'.'))
    };
    let mut found = Vec::new();
    if names(b"BepInEx") {
        found.push(Framework::BepInEx);
    }
    if names(b"MelonLoader") {
        found.push(Framework::MelonLoader);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extracted(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        for (file, content) in files {
            let path = temp.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        temp
    }

    #[test]
    fn a_mods_code_says_which_loader_it_needs() {
        for (code, expected) in [
            (&b"MZ..\0mscorlib\0BepInEx\0Harmony\0"[..], vec![Framework::BepInEx]),
            (b"MZ..\0BepInEx.Core\0", vec![Framework::BepInEx]),
            (b"MZ..\0MelonLoader\0", vec![Framework::MelonLoader]),
            (b"MZ..\0MelonLoader\0BepInEx\0", vec![Framework::BepInEx, Framework::MelonLoader]),
            // A sentence about a loader isn't a reference to it.
            (b"MZ..\0Doesn't work with BepInEx\0", vec![]),
            (b"MZ", vec![]),
            (b"", vec![]),
        ] {
            let temp = extracted(&[("Lanterns/Lanterns.dll", code)]);
            assert_eq!(inspect_mod(temp.path()).unwrap().needs, expected, "{}", String::from_utf8_lossy(code));
        }
    }

    #[test]
    fn a_mod_loader_is_not_mistaken_for_a_mod() {
        for (file, name) in [
            ("BepInEx/core/BepInEx.dll", "BepInEx"),
            ("BepInExPack/BepInEx/core/BepInEx.Core.dll", "BepInEx"),
            ("MelonLoader/net6/MelonLoader.dll", "MelonLoader"),
            ("ue4ss/UE4SS.dll", "UE4SS"),
        ] {
            let sample = inspect_mod(extracted(&[(file, b"\0BepInEx\0")]).path()).unwrap();
            assert_eq!((sample.loader, sample.needs.len()), (Some(name), 0), "{file}");
        }
        assert_eq!(inspect_mod(extracted(&[("NotUE4SS.dll", b"")]).path()).unwrap().loader, None);
    }

    #[test]
    fn a_sample_lists_what_matters_for_installing_it() {
        let temp = extracted(&[
            ("README", b"Put it in Mods."),
            ("Lanterns/mod.json", b"{}"),
            ("Lanterns/lamp.png", b"png"),
            ("tools/Patch.EXE", b"MZ"),
        ]);
        let sample = inspect_mod(temp.path()).unwrap();
        assert_eq!(sample.top_names(), ["Lanterns/", "README", "tools/"]);
        assert_eq!(sample.text_files().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["Lanterns/mod.json", "README"]);
        assert_eq!(sample.programs().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["tools/Patch.EXE"]);
        assert!(sample.has_extension("png") && !sample.has_extension("dll") && !sample.has_installer);
        let fomod = extracted(&[("fomod/ModuleConfig.xml", b"<config/>"), ("a.txt", b"")]);
        assert!(inspect_mod(fomod.path()).unwrap().has_installer);
    }

    #[test]
    fn only_text_inside_the_mod_can_be_read() {
        let temp = extracted(&[
            ("docs/Install.txt", b"\xEF\xBB\xBFCopy to Mods"),
            ("wide.txt", b"\xFF\xFEH\0i\0"),
            ("long.md", &[b'a'; 40]),
            ("Lanterns.dll", b"MZ"),
        ]);
        let root = temp.path();
        assert_eq!(read_mod_text(root, r"docs\install.txt", 100).unwrap(), ("Copy to Mods".into(), false));
        assert_eq!(read_mod_text(root, "wide.txt", 100).unwrap().0, "Hi");
        assert_eq!(read_mod_text(root, "long.md", 10).unwrap(), ("a".repeat(10), true));
        assert!(matches!(read_mod_text(root, "Lanterns.dll", 100), Err(InstallError::NotText(_))));
        assert!(matches!(read_mod_text(root, "../secret.txt", 100), Err(InstallError::UnsafePath(_))));
        assert!(matches!(read_mod_text(root, "missing.txt", 100), Err(InstallError::Io { .. })));
    }
}
