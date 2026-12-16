use crate::{Fix, Issue, ModCheck, Severity};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::fs;
use std::path::Path;
use walkdir::WalkDir;

const GUIDE: &str =
    "https://help.ea.com/en/articles/the-sims/the-sims-4/how-to-install-mods-the-sims-4/";

pub(super) fn check_mod(input: &ModCheck<'_>, issues: &mut Vec<Issue>) {
    let Some(mods) = input.external_mods else {
        return;
    };
    let mut packages = Vec::new();
    let mut scripts = false;
    for entry in WalkDir::new(input.staging_dir)
        .max_depth(8)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let ext = entry
            .path()
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        if ext.eq_ignore_ascii_case("package")
            && let Ok(path) = entry.path().strip_prefix(input.staging_dir)
        {
            packages.push(path.to_path_buf());
        }
        scripts |= ext.eq_ignore_ascii_case("ts4script");
    }
    if packages.is_empty() && !scripts {
        return;
    }
    check_options(mods, scripts, issues);
    if packages.is_empty() {
        return;
    }
    // https://modthesims.info/wiki.php?title=Game_Help:TS4_CC_Basics
    // The real Resource.cfg can use narrower rules than the standard layout.
    let Some(config) = fs::read_to_string(mods.join("Resource.cfg"))
        .ok()
        .and_then(|text| packed_files(&text))
    else {
        issues.push(Issue::new(
            "sims-resource-cfg-missing", Severity::Warning, "The Sims 4 needs Resource.cfg",
            "Start The Sims 4 and close it so it can set up its Mods folder. If Resource.cfg is still missing, restore it before playing with these packages.",
        ).with_fix(guide()));
        return;
    };
    if let Some(path) = packages.iter().find(|path| !config.is_match(path)) {
        issues.push(Issue::new(
            "sims-package-outside-resource-cfg", Severity::Warning, "The Sims 4 may skip a package",
            format!("Your Resource.cfg does not include {}. Reinstall with a shallower folder choice, or update Resource.cfg to include that folder.", path.display()),
        ).shared(
            "The Sims 4 may skip some packages",
            "Your Resource.cfg does not include folders these mods use. Reinstall them with a shallower folder choice, or update Resource.cfg to include those folders.",
        ).with_fix(guide()));
    }
}

fn check_options(mods: &Path, scripts: bool, issues: &mut Vec<Issue>) {
    let Some(game_data) = mods.parent() else {
        return;
    };
    let Ok(settings) = fs::read_to_string(game_data.join("Options.ini")) else {
        issues.push(Issue::new(
            "sims-options-not-created", Severity::Info, "Open The Sims 4 to finish setup",
            "Start The Sims 4 and open Game Options → Other. Enable Custom Content and Mods, then restart the game.",
        ).with_fix(guide()));
        return;
    };
    if is_setting(&settings, "modsdisabled", "1") {
        issues.push(Issue::new(
            "sims-mods-disabled", Severity::Warning, "Custom content and mods are turned off",
            "In The Sims 4, open Game Options → Other and turn on Enable Custom Content and Mods. Restart the game to load your mods.",
        ).with_fix(guide()));
    }
    if scripts && !is_setting(&settings, "scriptmodsenabled", "1") {
        issues.push(Issue::new(
            "sims-scripts-disabled", Severity::Warning, "Script mods are turned off",
            "In The Sims 4, open Game Options → Other and turn on Script Mods Allowed. Restart the game to load this script mod.",
        ).with_fix(guide()));
    }
}

fn is_setting(text: &str, key: &str, value: &str) -> bool {
    text.lines()
        .filter_map(|line| line.trim_start_matches('\u{feff}').split_once('='))
        .rfind(|(name, _)| name.trim().eq_ignore_ascii_case(key))
        .is_some_and(|(_, setting)| setting.trim() == value)
}

fn packed_files(config: &str) -> Option<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for line in config.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        let Some((command, pattern)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if !command.eq_ignore_ascii_case("PackedFile") {
            continue;
        }
        let pattern = pattern.trim().trim_matches('"').replace('\\', "/");
        if let Ok(glob) = GlobBuilder::new(&pattern)
            .literal_separator(true)
            .case_insensitive(true)
            .build()
        {
            builder.add(glob);
        }
    }
    builder.build().ok()
}

fn guide() -> Fix {
    Fix::OpenUrl { url: GUIDE.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_config_checks_each_package_path() {
        let rules = packed_files(
            "Priority 500\nPackedFile *.package\nPackedFile Custom Content\\*.package",
        )
        .unwrap();
        assert!(rules.is_match("Example.PACKAGE"));
        assert!(rules.is_match("Custom Content/Nested.package"));
        assert!(!rules.is_match("Custom Content/Deep/Nested.package"));
        assert!(!rules.is_match("Other/Nested.package"));
    }
}
