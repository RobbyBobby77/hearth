use crate::DeployTarget;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRules {
    pub rules: Vec<InstallRule>,
    pub mod_types: Vec<ModTypeTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRule {
    /// Lower values take precedence. A tie with different destinations needs a manual choice.
    pub priority: u32,
    pub matcher: RuleMatch,
    pub target: RuleTarget,
    pub strip: StripFolders,
    /// An optional framework needed by files routed by this rule.
    pub framework: Option<Framework>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RuleMatch {
    Extension(String),
    /// DLL already under the target plugin directory. Never guess a Unity loader.
    PluginDll,
    /// A standalone PAK or a PAK with both IoStore sidecars.
    UnrealPak { io_store: bool },
    TopFolder(String),
    FileName(String),
    /// Matches files in the same subtree as this marker file.
    MarkerFile(String),
    /// Like `TopFolder`, and also sees through one folder around the whole
    /// archive, as in `My Mod 1.2/BepInEx/plugins/MyMod.dll`.
    UnwrappedFolder(String),
    /// Matches every file except top-level documentation. With the highest
    /// priority value it takes whatever no other rule did.
    Rest,
}

impl RuleMatch {
    /// The extension, file or folder name this looks for.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Extension(name)
            | Self::TopFolder(name)
            | Self::FileName(name)
            | Self::MarkerFile(name)
            | Self::UnwrappedFolder(name) => Some(name),
            Self::PluginDll | Self::UnrealPak { .. } | Self::Rest => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RuleTarget {
    Fixed(InstallLocation),
    ModType(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallLocation {
    pub base: DeployTarget,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModTypeTarget {
    pub name: String,
    pub location: InstallLocation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StripFolders {
    None,
    FileParent,
    /// Keep the named folder and all components below it.
    UpTo(String),
    /// Keep only components below the named folder.
    Through(String),
    /// Remove the marker's parent path from the destination.
    MarkerParent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Framework {
    BepInEx,
    MelonLoader,
    REFramework,
    UE4SS,
    AsiLoader,
}

impl Framework {
    /// UE4SS sits next to the shipping binary, below the game's launcher.
    /// Archives use Win64 even when Xbox deploys them under WinGDK.
    pub fn directory(self, location: &InstallLocation, xbox: bool) -> String {
        if self != Self::UE4SS {
            return String::new();
        }
        let dir = location.path.strip_suffix("ue4ss/Mods").unwrap_or("").trim_end_matches('/');
        if xbox && let Some(project) = dir.strip_suffix("/Binaries/Win64") {
            return format!("{project}/Binaries/WinGDK");
        }
        dir.to_owned()
    }

    pub fn details(self) -> (&'static str, &'static [&'static str], &'static str) {
        match self {
            Self::REFramework => ("REFramework", &["dinput8.dll"], "https://github.com/praydog/REFramework"),
            Self::UE4SS => ("UE4SS", &["ue4ss/UE4SS.dll", "UE4SS.dll"], "https://docs.ue4ss.com/"),
            Self::AsiLoader => ("ASI Loader", &["dinput8.dll", "version.dll"], "https://github.com/ThirteenAG/Ultimate-ASI-Loader"),
            Self::BepInEx => (
                "BepInEx",
                &["BepInEx/core/BepInEx.dll", "BepInEx/core/BepInEx.Core.dll"],
                "https://docs.bepinex.dev/articles/user_guide/installation/",
            ),
            Self::MelonLoader => (
                "MelonLoader",
                &[
                    "MelonLoader/net6/MelonLoader.dll",
                    "MelonLoader/net35/MelonLoader.dll",
                    "MelonLoader/MelonLoader.dll",
                ],
                "https://melonwiki.xyz/",
            ),
        }
    }
}

impl InstallRules {
    pub fn location<'a>(&'a self, target: &'a RuleTarget) -> Option<&'a InstallLocation> {
        match target {
            RuleTarget::Fixed(location) => Some(location),
            RuleTarget::ModType(name) => self
                .mod_types
                .iter()
                .find(|target| target.name == *name)
                .map(|target| &target.location),
        }
    }
}
