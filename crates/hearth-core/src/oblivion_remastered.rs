//! Game-relative paths shared by discovery, installation and health checks.

use std::path::Path;

pub const DATA: &str = "OblivionRemastered/Content/Dev/ObvData/Data";
pub const PAKS: &str = "OblivionRemastered/Content/Paks";
pub const WIN64: &str = "OblivionRemastered/Binaries/Win64";
pub const WINGDK: &str = "OblivionRemastered/Binaries/WinGDK";
pub const STEAM_SHIPPING: &str =
    "OblivionRemastered/Binaries/Win64/OblivionRemastered-Win64-Shipping.exe";
pub const XBOX_SHIPPING: &str =
    "OblivionRemastered/Binaries/WinGDK/OblivionRemastered-WinGDK-Shipping.exe";
pub const XBOX_LAUNCHER: &str = "gamelaunchhelper.exe";
pub const OBSE_LOADER: &str = "OblivionRemastered/Binaries/Win64/obse64_loader.exe";

pub fn is_xbox(install: &Path) -> bool {
    install.join(XBOX_LAUNCHER).is_file() || install.join(XBOX_SHIPPING).is_file()
}
