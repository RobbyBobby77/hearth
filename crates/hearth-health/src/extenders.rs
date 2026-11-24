use std::fs::{self, DirEntry};
use std::path::{Path, PathBuf};

use hearth_core::{DeployTarget, GameDef, GameStore};

use crate::{Fix, Issue, ModCheck, SetupCheck, Severity};

#[derive(Clone, Copy)]
struct NexusMod {
    domain: &'static str,
    id: u64,
    name: &'static str,
}

impl NexusMod {
    fn fix(self) -> Fix {
        Fix::OpenNexusMod {
            domain: self.domain.into(),
            mod_id: self.id,
            name: self.name.into(),
        }
    }
}

// Extender IDs are verified in vortex/extensions/script-extender-installer/src/gameSupport.ts.
const SKSE: NexusMod = NexusMod {
    domain: "skyrimspecialedition",
    id: 30379,
    name: "Skyrim Script Extender (SKSE)",
};
// https://www.nexusmods.com/skyrim/mods/100216
const SKSE_CLASSIC: NexusMod = NexusMod {
    domain: "skyrim",
    id: 100216,
    name: "Skyrim Script Extender (SKSE)",
};
const F4SE: NexusMod = NexusMod {
    domain: "fallout4",
    id: 42147,
    name: "Fallout 4 Script Extender (F4SE)",
};

// https://www.nexusmods.com/fallout3/mods/8606
const FOSE: NexusMod = NexusMod {
    domain: "fallout3",
    id: 8606,
    name: "Fallout Script Extender (FOSE)",
};

// https://www.nexusmods.com/oblivion/mods/37952
const OBSE: NexusMod = NexusMod {
    domain: "oblivion",
    id: 37952,
    name: "Oblivion Script Extender (xOBSE)",
};

// https://www.nexusmods.com/fallout3/mods/24913
const FALLOUT_ANNIVERSARY_PATCHER: NexusMod = NexusMod {
    domain: "fallout3",
    id: 24913,
    name: "Fallout Anniversary Patcher",
};

// https://www.nexusmods.com/starfield/mods/106
const SFSE: NexusMod = NexusMod {
    domain: "starfield",
    id: 106,
    name: "Starfield Script Extender (SFSE)",
};

// https://www.nexusmods.com/starfield/mods/3256
const SFSE_ADDRESS_LIBRARY: NexusMod = NexusMod {
    domain: "starfield",
    id: 3256,
    name: "Address Library for SFSE Plugins",
};

// These Address Library IDs are absent from the local Vortex clone.
// https://www.nexusmods.com/skyrimspecialedition/mods/32444
// https://github.com/loot/fallout4/blob/v0.29/masterlist.yaml (BakaFramework.esm)
const SKSE_ADDRESS_LIBRARY: NexusMod = NexusMod {
    domain: "skyrimspecialedition",
    id: 32444,
    name: "Address Library for SKSE Plugins",
};
const F4SE_ADDRESS_LIBRARY: NexusMod = NexusMod {
    domain: "fallout4",
    id: 47327,
    name: "Address Library for F4SE Plugins",
};

struct Extender {
    name: &'static str,
    runtime_prefix: &'static str,
    mismatch_code: &'static str,
    url: &'static str,
    nexus: Option<NexusMod>,
    address_library: Option<NexusMod>,
}

impl Extender {
    fn for_game(game: &GameDef) -> Option<Self> {
        let skse_se = Self {
            name: "SKSE",
            runtime_prefix: "skse64_",
            mismatch_code: "skse-version-mismatch",
            url: "https://skse.silverlock.org/",
            nexus: Some(SKSE),
            address_library: Some(SKSE_ADDRESS_LIBRARY),
        };
        let f4se = Self {
            name: "F4SE",
            runtime_prefix: "f4se_",
            mismatch_code: "f4se-version-mismatch",
            url: "https://f4se.silverlock.org/",
            nexus: Some(F4SE),
            address_library: Some(F4SE_ADDRESS_LIBRARY),
        };
        match game.id.as_str() {
            "skyrimse" | "skyrimspecialedition" | "skyrimae" => Some(skse_se),
            "skyrimvr" => Some(Self {
                runtime_prefix: "sksevr_",
                nexus: None,
                address_library: None,
                ..skse_se
            }),
            "enderalse" => Some(Self {
                nexus: None,
                address_library: None,
                url: "https://mod.pub/enderal-se/38-enderal-se",
                ..skse_se
            }),
            // The original Skyrim's runtime DLL version is the SKSE release
            // version. It does not identify the game executable version.
            "skyrim" => Some(Self {
                runtime_prefix: "",
                nexus: Some(SKSE_CLASSIC),
                address_library: None,
                ..skse_se
            }),
            "fallout4" => Some(f4se),
            "fallout4vr" => Some(Self {
                runtime_prefix: "f4sevr_",
                nexus: None,
                address_library: None,
                ..f4se
            }),
            "fallout3" => Some(Self {
                name: "FOSE",
                runtime_prefix: "",
                mismatch_code: "fose-version-mismatch",
                url: "https://fose.silverlock.org/",
                nexus: Some(FOSE),
                address_library: None,
            }),
            "oblivion" => Some(Self {
                name: "OBSE",
                runtime_prefix: "",
                mismatch_code: "obse-version-mismatch",
                url: "https://github.com/llde/xOBSE/releases",
                nexus: Some(OBSE),
                address_library: None,
            }),
            "starfield" => Some(Self {
                name: "SFSE",
                runtime_prefix: "sfse_",
                mismatch_code: "sfse-version-mismatch",
                url: "https://sfse.silverlock.org/",
                nexus: Some(SFSE),
                address_library: Some(SFSE_ADDRESS_LIBRARY),
            }),
            "falloutnv" | "newvegas" => Some(Self {
                name: "NVSE",
                runtime_prefix: "nvse_",
                mismatch_code: "nvse-version-mismatch",
                url: "https://github.com/xNVSE/NVSE/releases",
                nexus: None,
                address_library: None,
            }),
            _ => None,
        }
    }

    fn fix(&self) -> Fix {
        self.nexus
            .map(NexusMod::fix)
            .unwrap_or_else(|| Fix::OpenUrl {
                url: self.url.into(),
            })
    }
}

pub(super) fn check_mod(input: &ModCheck<'_>, issues: &mut Vec<Issue>) {
    let Some(extender) = Extender::for_game(input.game) else {
        return;
    };
    let staging_data = match input.target {
        DeployTarget::ModDir => input.staging_dir.to_path_buf(),
        DeployTarget::GameRoot => child(input.staging_dir, &input.game.mod_dir),
    };
    let (mut has_dll, mut ships_library) = (false, false);
    for entry in entries(&plugins_dir(&staging_data, extender.name)).filter(is_file) {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        has_dll |= name.ends_with(".dll");
        ships_library |= is_address_library(&name);
    }
    // Classic SkyUI also needs SKSE for its scripts even though it does
    // not ship a DLL. https://www.nexusmods.com/skyrim/mods/3863
    let classic_skyui =
        input.game.id.as_str() == "skyrim" && child(&staging_data, "SkyUI.esp").is_file();
    if !has_dll && !classic_skyui {
        return;
    }
    if extender.name == "SFSE" && input.store == GameStore::Xbox {
        issues.push(Issue::new(
            "sfse-unsupported-store", Severity::Error, "This mod needs the Steam version of Starfield",
            "This mod uses Starfield Script Extender, which only works on Steam. Look for an Xbox-compatible version on the mod page, or disable the mod.",
        ));
        return;
    }
    if let Some(loader) = &input.game.script_extender
        && !std::iter::once(input.game_root)
            .chain(input.other_enabled_staging.iter().copied())
            .any(|root| {
                child(root, loader).is_file()
                    || (extender.name == "OBSE" && child(root, "obse_steam_loader.dll").is_file())
            })
    {
        let title = needs_extender_title(input.mod_name, extender.name);
        issues.push(Issue::new(
            "script-extender-missing", Severity::Warning, &title,
            format!("{} uses files that need {} to run. Install {} for your game version, then start the game with Play.",
                input.mod_name, extender.name, extender.name),
        ).with_fix(extender.fix()));
    }
    if let Some(library) = extender.address_library
        && !ships_library
        && !std::iter::once(child(input.game_root, &input.game.mod_dir))
            .chain(
                input
                    .other_enabled_staging
                    .iter()
                    .flat_map(|root| [root.to_path_buf(), child(root, &input.game.mod_dir)]),
            )
            .any(|root| {
                entries(&plugins_dir(&root, extender.name))
                    .filter(is_file)
                    .any(|entry| {
                        is_address_library(
                            &entry.file_name().to_string_lossy().to_ascii_lowercase(),
                        )
                    })
            })
    {
        issues.push(Issue::new(
            "address-library-missing", Severity::Info, "This mod may need Address Library",
            format!("Some mods that use {} need Address Library before they can load. Check the mod’s requirements and install {} for your game version if it’s listed.",
                extender.name, library.name),
        ).with_fix(library.fix()));
    }
}

fn needs_extender_title(mod_name: &str, extender: &str) -> String {
    let suffix = format!(" needs {extender}");
    let mut name = mod_name.trim();
    if name.is_empty() {
        name = "This mod";
    }
    let max_name = 60 - suffix.len();
    if let Some((end, _)) = name.char_indices().nth(max_name) {
        let ellipsis_start = name[..end]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index);
        return format!("{}…{suffix}", name[..ellipsis_start].trim_end());
    }
    format!("{name}{suffix}")
}

fn plugins_dir(data: &Path, extender: &str) -> PathBuf {
    child(&child(data, extender), "Plugins")
}

fn is_address_library(name: &str) -> bool {
    name.ends_with(".bin") && (name.starts_with("versionlib-") || name.starts_with("version-"))
}

fn entries(dir: &Path) -> impl Iterator<Item = DirEntry> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
}

fn is_file(entry: &DirEntry) -> bool {
    entry
        .file_type()
        .is_ok_and(|kind| kind.is_file() || (kind.is_symlink() && entry.path().is_file()))
}

fn child(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    // Normal Windows installs already resolve the literal path ignoring case.
    if path.exists() {
        return path;
    }
    entries(dir)
        .find(|entry| entry.file_name().eq_ignore_ascii_case(name))
        .map_or(path, |entry| entry.path())
}

type Version = [u16; 4];

pub(super) fn check_setup(input: &SetupCheck<'_>) -> Option<Issue> {
    let extender = Extender::for_game(input.game)?;
    if extender.name == "FOSE" {
        let loader = input.game.script_extender.as_deref()?;
        if !child(input.game_root, loader).is_file() {
            return None;
        }
        let no_gore = child(input.game_root, "Fallout3ng.exe");
        let executable = if no_gore.is_file() {
            no_gore
        } else {
            child(input.game_root, &input.game.executable)
        };
        if file_version(&executable)? == [1, 7, 0, 4] {
            return Some(Issue::new(
                extender.mismatch_code,
                Severity::Error,
                "FOSE needs an earlier Fallout 3 version",
                "Fallout 3 version 1.7.0.4 cannot load FOSE. On Steam or Epic, follow the Fallout Anniversary Patcher instructions, then use Play to start Fallout 3.",
            ).with_fix(FALLOUT_ANNIVERSARY_PATCHER.fix()));
        }
        return None;
    }
    if extender.runtime_prefix.is_empty() {
        return None;
    }
    let versions: Vec<_> = entries(input.game_root)
        .filter(is_file)
        .filter_map(|entry| runtime_version(&extender, &entry.file_name().to_string_lossy()))
        .collect();
    if versions.is_empty() {
        return None;
    }
    let game_version = file_version(&input.game_root.join(&input.game.executable))?;
    version_issue(&extender, game_version, &versions)
}

fn runtime_version(extender: &Extender, filename: &str) -> Option<Version> {
    let lower = filename.to_ascii_lowercase();
    let suffix = lower
        .strip_prefix(extender.runtime_prefix)?
        .strip_suffix(".dll")?;
    if extender.name == "NVSE" {
        // xNVSE calls its New Vegas 1.4.0.525 runtime DLL nvse_1_4.dll
        // (or nvse_1_4ng.dll for the no-gore build).
        // https://github.com/xNVSE/NVSE/blob/master/nvse/loader_common/IdentifyEXE.cpp
        return matches!(suffix, "1_4" | "1_4ng").then_some([1, 4, 0, 525]);
    }

    // SKSE64 and F4SE name their runtime DLL using the first three parts of
    // the game version (e.g. skse64_1_6_1170.dll and f4se_1_10_984.dll).
    // https://skse.silverlock.org/ and https://f4se.silverlock.org/
    let mut parts = suffix.split('_');
    let mut version = [0; 4];
    for part in &mut version[..3] {
        let text = parts.next()?;
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *part = text.parse().ok()?;
    }
    (parts.next().is_none() && version[0] != 0).then_some(version)
}

fn version_issue(extender: &Extender, game: Version, runtimes: &[Version]) -> Option<Issue> {
    let compatible = if extender.name == "NVSE" {
        // The Epic executable can be patched without changing its file
        // version. The version resource alone cannot tell whether it works.
        game == [1, 4, 0, 1338] || runtimes.contains(&game)
    } else {
        runtimes.iter().any(|runtime| runtime[..3] == game[..3])
    };
    if compatible || runtimes.is_empty() || game == [0; 4] {
        return None;
    }
    let [major, minor, build, revision] = game;
    let name = extender.name;
    Some(Issue::new(
        extender.mismatch_code,
        Severity::Error,
        &format!("{name} doesn't match your game version"),
        format!("The installed {name} files don’t match game version {major}.{minor}.{build}.{revision}, so mods that need it won’t run. Install the {name} release that matches your game version."),
    ).with_fix(extender.fix()))
}

#[cfg(windows)]
fn file_version(path: &Path) -> Option<Version> {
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

#[cfg(not(windows))]
fn file_version(_path: &Path) -> Option<Version> {
    None
}

#[cfg(test)]
mod tests;
