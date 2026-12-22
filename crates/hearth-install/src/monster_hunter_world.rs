//! Only a complete Stracker package may place DLLs beside the game executable.
use crate::PlannedFile;
use std::collections::HashSet;

pub(super) fn route(files: &[PlannedFile], names: &HashSet<String>) -> bool {
    let loader = ["loader.dll", "loader-config.json", "dinput8.dll"];
    let complete = loader.iter().all(|name| names.contains(*name));
    if let [file] = files
        && !file.dst.contains('/')
        && file.dst.to_ascii_lowercase().ends_with(".ini")
    {
        // Presets need both ReShade keys. Never replace the runtime configuration.
        if matches!(
            file.dst.to_ascii_lowercase().as_str(),
            "reshade.ini" | "graphics_option.ini" | "graphics_option_preset.ini" | "config.ini"
        ) {
            return false;
        }
        let Ok(bytes) = crate::paths::read_metadata(&file.src, "ReShade preset", 512 << 10) else {
            return false;
        };
        let text = String::from_utf8_lossy(&bytes);
        return ["Techniques=", "TechniqueSorting="]
            .iter()
            .all(|key| text.lines().any(|line| line.trim_start().starts_with(key)));
    }
    names.iter().all(|path| {
        path.starts_with("nativepc/") && !path.contains("/nativepc/")
            || complete && loader.contains(&path.as_str())
    })
}
