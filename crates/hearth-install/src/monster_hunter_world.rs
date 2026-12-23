//! Only a complete Stracker package may place DLLs beside the game executable.
use crate::{PlannedFile, extras};

/// A ReShade colour table by its usual names, such as lut.png or MultiLut_1.png.
fn colour_table(name: &str) -> bool {
    name.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| {
        let word = word.trim_end_matches(|c: char| c.is_ascii_digit());
        word.starts_with("lut") || word.ends_with("lut")
    })
}

pub(super) fn route(files: &mut Vec<PlannedFile>) -> bool {
    let mut pictures = Vec::new();
    files.retain(|file| {
        let loose = !file.dst.contains('/') && extras::picture(&file.dst);
        if loose {
            pictures.push(file.dst.to_ascii_lowercase());
        }
        !loose
    });
    if let [file] = files.as_slice()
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
        // A preset's textures belong in ReShade's own folder, not beside it.
        let lower = text.to_ascii_lowercase();
        if pictures
            .iter()
            .any(|name| colour_table(name) || lower.contains(name.as_str()))
        {
            return false;
        }
        return ["Techniques=", "TechniqueSorting="]
            .iter()
            .all(|key| text.lines().any(|line| line.trim_start().starts_with(key)));
    }
    let names: Vec<_> = files
        .iter()
        .map(|file| file.dst.to_ascii_lowercase())
        .collect();
    let loader = ["loader.dll", "loader-config.json", "dinput8.dll"];
    let complete = loader
        .iter()
        .all(|name| names.iter().any(|path| path == name));
    names.iter().all(|path| {
        path.starts_with("nativepc/") && !path.contains("/nativepc/")
            || complete && loader.contains(&path.as_str())
    })
}
