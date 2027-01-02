use std::collections::HashSet;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use esplugin::{GameId, ParseOptions, Plugin};
use hearth_core::GameDef;
use unicase::UniCase;

use crate::{Issue, Severity, missing_master_issue, required_names};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Oblivion,
    Fallout3,
    NewVegas,
    Skyrim,
    SkyrimSe,
    Fallout4,
}

impl Format {
    fn for_game(game: &GameDef) -> Option<Self> {
        match game.id.as_str() {
            "oblivion" | "oblivionremastered" => Some(Self::Oblivion),
            "fallout3" => Some(Self::Fallout3),
            "falloutnv" | "newvegas" => Some(Self::NewVegas),
            "skyrim" => Some(Self::Skyrim),
            "skyrimse" | "skyrimspecialedition" | "skyrimae" | "skyrimvr" | "enderalse" => {
                Some(Self::SkyrimSe)
            }
            "fallout4" | "fallout4vr" => Some(Self::Fallout4),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Oblivion => "Oblivion",
            Self::Fallout3 => "Fallout 3",
            Self::NewVegas => "Fallout: New Vegas",
            Self::Skyrim => "original Skyrim",
            Self::SkyrimSe => "Skyrim Special Edition",
            Self::Fallout4 => "Fallout 4",
        }
    }
}

pub(super) fn check(
    game: &GameDef,
    path: &Path,
    name: &str,
    available: &HashSet<UniCase<&str>>,
    issues: &mut Vec<Issue>,
) {
    if matches!(game.id.as_str(), "oblivion" | "oblivionremastered" | "fallout3" | "falloutnv" | "skyrim")
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("esl"))
    {
        issues.push(
            Issue::new(
                "unsupported-light-plugin",
                Severity::Error,
                "This game cannot load light plugins",
                format!(
                    "{name} is a light plugin. Install the edition of this mod made for {}.",
                    game.name
                ),
            )
            .for_plugin(name),
        );
        return;
    }
    let Some((format, masters)) = read_header(path) else {
        issues.push(Issue::new(
            "plugin-unreadable",
            Severity::Info,
            "Couldn’t check a plugin",
            format!("Firefellow couldn’t read {name} to check what it needs. If the mod fails to load, download it again or check the mod page for installation instructions."),
        ).for_plugin(name));
        return;
    };
    if let (Some(expected), Some(found)) = (Format::for_game(game), format)
        && expected != found
    {
        let issue = if expected == Format::SkyrimSe && found == Format::Skyrim {
            Issue::new(
                "skyrim-le-plugin",
                Severity::Warning,
                "This plugin looks like it’s for original Skyrim",
                format!(
                    "{name} looks like it was made for original Skyrim, so the plugin or parts of the mod may fail to load. Look for the release made for {} or follow the author’s conversion instructions.",
                    game.name
                ),
            )
        } else {
            Issue::new(
                "wrong-game-plugin",
                Severity::Error,
                "This plugin was made for another game",
                format!(
                    "{name} appears to be made for {}, so {} can’t use it. Install the version of the mod made for your game.",
                    found.name(),
                    game.name
                ),
            )
        };
        issues.push(issue.for_plugin(name));
    }
    let missing: Vec<_> = required_names(&masters)
        .into_iter()
        .filter_map(|(key, name)| (!available.contains(&key)).then_some(name))
        .collect();
    if !missing.is_empty() {
        issues.push(missing_master_issue(name, &missing, Severity::Warning));
    }
}

fn read_header(path: &Path) -> Option<(Option<Format>, Vec<String>)> {
    // esplugin allocates the payload size declared in the first record. Read
    // only that record, reject truncated sizes and put a ceiling on the work.
    const MAX_HEADER_PAYLOAD: usize = 4 * 1024 * 1024;
    let mut file = File::open(path).ok()?;
    let mut prefix = [0; 24];
    file.read_exact(&mut prefix).ok()?;
    if &prefix[..4] != b"TES4" {
        return None;
    }
    let payload_len = u32::from_le_bytes(prefix[4..8].try_into().ok()?) as usize;
    // Oblivion's TES4 record has a 20-byte header. Later games add the
    // two-byte form version and two-byte VCS field before its subrecords.
    // https://docs.rs/esplugin/6.1.4/src/esplugin/record.rs.html
    let is_oblivion = &prefix[20..24] == b"HEDR";
    let header_len = if is_oblivion { 20 } else { 24 };
    if payload_len > MAX_HEADER_PAYLOAD {
        return None;
    }
    let record_len = header_len + payload_len;
    if record_len < prefix.len() || file.metadata().ok()?.len() < record_len as u64 {
        return None;
    }
    let mut record = vec![0; record_len];
    record[..prefix.len()].copy_from_slice(&prefix);
    file.read_exact(&mut record[prefix.len()..]).ok()?;

    // For the TES4 header alone, the 24-byte formats share the subrecord
    // layout and MAST encoding. The parser does not inspect any game records.
    let parser_id = if is_oblivion {
        GameId::Oblivion
    } else {
        GameId::SkyrimSE
    };
    let mut plugin = Plugin::new(parser_id, path);
    plugin
        .parse_reader(Cursor::new(record), ParseOptions::header_only())
        .ok()?;
    let hedr = plugin
        .header_version()
        .filter(|version| version.is_finite())?;
    plugin.record_and_group_count()?;
    let form = (!is_oblivion).then(|| u16::from_le_bytes([prefix[20], prefix[21]]));
    Some((classify(hedr, form), plugin.masters().ok()?))
}

fn classify(hedr: f32, form: Option<u16>) -> Option<Format> {
    // Use both fields because HEDR is not unique to a game. These are
    // signatures, not version cutoffs. Unknown combinations are left alone.
    // xEdit game definitions (gdHEDRVersion and gdDefaultFormVersion):
    // https://github.com/TES5Edit/TES5Edit/blob/dev-4.1.6/Core/wbDefinitionsTES4.pas#L3597
    // https://github.com/TES5Edit/TES5Edit/blob/dev-4.1.6/Core/wbDefinitionsFO3.pas#L7580-L7581
    // https://github.com/TES5Edit/TES5Edit/blob/dev-4.1.6/Core/wbDefinitionsFNV.pas#L8784-L8785
    // https://github.com/TES5Edit/TES5Edit/blob/dev-4.1.6/Core/wbDefinitionsTES5.pas#L10583-L10589
    // https://github.com/TES5Edit/TES5Edit/blob/dev-4.1.6/Core/wbDefinitionsFO4.pas#L12844-L12850
    // esplugin's Oblivion and Skyrim fixtures also use HEDR 0.8 and 0.94:
    // https://docs.rs/esplugin/6.1.4/src/esplugin/plugin.rs.html
    // The TES4 record can carry an earlier form version than the CK's default
    // for other records (e.g. 2 in Fallout 3/New Vegas and 40 in Skyrim LE).
    // https://github.com/matiaszanolli/ByroRedux/blob/main/docs/engine/game-compatibility.md
    match (form, hedr) {
        (None, 0.8 | 1.0) => Some(Format::Oblivion),
        (Some(2 | 15), 0.94) => Some(Format::Fallout3),
        (Some(2 | 15), 1.34) => Some(Format::NewVegas),
        (Some(40..=43), 0.94 | 1.7) => Some(Format::Skyrim),
        (Some(44), 1.7 | 1.71) => Some(Format::SkyrimSe),
        (Some(131), 0.95 | 1.0) => Some(Format::Fallout4),
        _ => None,
    }
}
