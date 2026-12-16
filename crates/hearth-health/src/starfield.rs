use crate::{Fix, Issue, ModCheck, Severity};
use hearth_core::DeployTarget;

pub(super) fn check_mod(input: &ModCheck<'_>) -> Option<Issue> {
    let data = match input.target {
        DeployTarget::ModDir => input.staging_dir.to_path_buf(),
        DeployTarget::GameRoot => input.staging_dir.join(&input.game.mod_dir),
    };
    let loose_files = ["Textures", "Meshes", "Geometries", "Interface", "Scripts"]
        .iter()
        .any(|directory| data.join(directory).is_dir());
    if !loose_files {
        return None;
    }
    let settings = input.my_games?.join("StarfieldCustom.ini");
    let enabled = std::fs::read_to_string(settings).is_ok_and(|text| loose_files_enabled(&text));
    (!enabled).then(|| Issue::new(
        "starfield-loose-files", Severity::Warning, "Starfield may skip some of this mod’s files",
        "In Documents, open My Games → Starfield → StarfieldCustom.ini. Under [Archive], set bInvalidateOlderFiles=1 and add sResourceDataDirsFinal= on its own line.",
    ).shared(
        "Starfield may skip some mod files",
        "In Documents, open My Games → Starfield → StarfieldCustom.ini. Under [Archive], set bInvalidateOlderFiles=1 and add sResourceDataDirsFinal= on its own line.",
    ).with_fix(Fix::OpenUrl {
        url: "https://github.com/Nexus-Mods/game-starfield#loose-files".into(),
    }))
}

fn loose_files_enabled(text: &str) -> bool {
    // https://github.com/Nexus-Mods/game-starfield/blob/master/src/common.ts
    let mut archive = false;
    let mut invalidate = false;
    let mut resources = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
        {
            archive = section.eq_ignore_ascii_case("Archive");
        } else if archive && let Some((key, value)) = line.split_once('=') {
            let value = value.split(';').next().unwrap_or_default().trim();
            if key.trim().eq_ignore_ascii_case("bInvalidateOlderFiles") {
                invalidate = value == "1";
            } else if key.trim().eq_ignore_ascii_case("sResourceDataDirsFinal") {
                resources = value.is_empty();
            }
        }
    }
    invalidate && resources
}

#[cfg(test)]
mod tests {
    use super::loose_files_enabled;

    #[test]
    fn requires_both_settings_in_archive_section() {
        assert!(loose_files_enabled(
            "[arCHIVE]\nbInvalidateOlderFiles = 1\nsResourceDataDirsFinal = ; use all directories"
        ));
        assert!(!loose_files_enabled(
            "[Graphics]\nbInvalidateOlderFiles=1\nsResourceDataDirsFinal="
        ));
        assert!(!loose_files_enabled(
            "[Archive]\nbInvalidateOlderFiles=1\nsResourceDataDirsFinal=STRINGS\\"
        ));
    }
}
