//! Health checks for Kingdom Come: Deliverance II.
//!
//! Paks are zip files. The game overlays entries by path and the mod listed
//! last in `Mods/mod_order.txt` wins (Warhorse KM-A-56, via
//! <https://github.com/muyuanjin/kcd2-mod-docs>). A missing or unreadable
//! `mod.manifest` keeps that mod out of the whitelist. `user.cfg` is one file
//! at the game root; Vortex and Hearth both replace it rather than merging
//! cvars. Game Pass (`gamelaunchhelper.exe`) reads
//! `Documents\\kingdomcome_mods` instead of the install's `Mods` folder
//! (Vortex's KCD2 extension).

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::hash::Hasher;
use std::io::{BufReader, Read};
use std::path::Path;

use hearth_core::kcd;

use super::{Issue, Severity};

const RETAIL_EXES: &[&str] = &[
    "Bin/Win64MasterMasterSteamPGO/KingdomCome.exe",
    "Bin/Win64MasterMasterEpicPGO/KingdomCome.exe",
    "Bin/Win64MasterMasterGogPGO/KingdomCome.exe",
];

pub(super) fn check_mod(staging: &Path, issues: &mut Vec<Issue>) {
    let (manifests, paks) = scan(staging);
    if paks == 0 && manifests.is_empty() {
        return;
    }
    if manifests.is_empty() {
        issues.push(Issue::new(
            "missing-mod-manifest",
            Severity::Warning,
            "This mod has no mod.manifest",
            "Kingdom Come: Deliverance II loads each mod from Mods/<id>/mod.manifest. Reinstall it. A Data folder of .pak files is wrapped automatically; anything else needs the folder that contains mod.manifest.",
        ).shared(
            "These mods have no mod.manifest",
            "Kingdom Come: Deliverance II loads each mod from Mods/<id>/mod.manifest. Reinstall them. A Data folder of .pak files is wrapped automatically; anything else needs the folder that contains mod.manifest.",
        ));
        return;
    }
    if manifests.iter().all(|path| kcd::read_manifest(path).is_none()) {
        issues.push(Issue::new(
            "broken-mod-manifest",
            Severity::Warning,
            "mod.manifest has no mod id",
            "The manifest needs a <modid> or a <name>. Firefellow kept the file the mod shipped and used the folder name as a fallback, but the game may skip a manifest it cannot read.",
        ));
    }
}

pub(super) fn xbox_issues(game_root: &Path) -> Vec<Issue> {
    let retail = RETAIL_EXES.iter().any(|rel| game_root.join(rel).is_file());
    if retail || !game_root.join("gamelaunchhelper.exe").is_file() {
        return Vec::new();
    }
    vec![Issue::new(
        "xbox-mods-folder",
        Severity::Warning,
        "Game Pass loads mods from Documents",
        "This copy starts with gamelaunchhelper.exe. The Game Pass version reads mods from Documents\\kingdomcome_mods, and Firefellow deploys into the game's Mods folder. Use the Steam, GOG, or Epic copy to load mods Firefellow deploys.",
    )]
}

/// Internal zip paths in every `.pak` under `dir`, with a content hash.
/// The bool is true when a pak could not be read as a zip. Unreadable paks
/// add no paths and do not fail the check. Official paks are stored zips;
/// deflate is accepted because some authors compress them anyway.
/// `mod.manifest` and `mod.cfg` inside a pak are not loaded (those files are
/// loose-only), and identical bytes are not an override. Paths inside a
/// `Localization/*.pak` are keyed by that pak's name too: every language pak
/// holds the same file names, and only paks of the same language compete.
pub fn read_pak_paths(dir: &Path) -> (BTreeMap<String, u64>, bool) {
    let mut paths = BTreeMap::new();
    let mut unreadable = false;
    let mut paks = Vec::new();
    collect_paks(dir, &mut paks, 0);
    // These are diagnostic scans. Bound the retained paths and the total
    // number of decoded bytes hashed across this mod's PAK files.
    let mut budget = PakBudget {
        entries: 50_000,
        name_bytes: 16 << 20,
        decoded_bytes: 2 << 30,
    };
    for pak in paks {
        if budget.entries == 0 || budget.name_bytes == 0 || budget.decoded_bytes == 0 {
            unreadable = true;
            break;
        }
        match pak_paths(&pak, &mut budget) {
            Some(found) => match localization_pak(&pak) {
                // normalize_entry never yields "//", so these keys can't meet a Data path.
                Some(language) => paths.extend(
                    found.into_iter().map(|(path, hash)| (format!("{language}//{path}"), hash)),
                ),
                None => paths.extend(found),
            },
            None => unreadable = true,
        }
    }
    (paths, unreadable)
}

/// `ordered` is load order, first to last. The later mod wins a shared path
/// only when the bytes differ.
pub fn pak_pairs(ordered: &[(&str, &BTreeMap<String, u64>)]) -> Vec<crate::ArchiveOverride> {
    let mut owner: HashMap<&str, (usize, u64)> = HashMap::new();
    let mut counts: HashMap<(usize, usize), u64> = HashMap::new();
    for (index, (_, paths)) in ordered.iter().enumerate() {
        for (path, hash) in *paths {
            if let Some((previous, previous_hash)) = owner.get(path.as_str())
                && *previous != index
                && previous_hash != hash
            {
                *counts.entry((index, *previous)).or_insert(0) += 1;
            }
            owner.insert(path.as_str(), (index, *hash));
        }
    }
    let mut pairs: Vec<_> = counts
        .into_iter()
        .map(|((winner, loser), files)| crate::ArchiveOverride {
            winner: ordered[winner].0.to_string(),
            loser: ordered[loser].0.to_string(),
            files,
        })
        .filter(|pair| pair.files > 0 && pair.winner != pair.loser)
        .collect();
    pairs.sort_by(|left, right| left.winner.cmp(&right.winner).then(left.loser.cmp(&right.loser)));
    pairs
}

pub fn pak_override_issues(pairs: &[crate::ArchiveOverride]) -> Vec<Issue> {
    pairs
        .iter()
        .filter(|pair| pair.files > 0 && pair.winner != pair.loser)
        .map(|pair| {
            let files = if pair.files == 1 {
                "1 file".to_string()
            } else {
                format!("{} files", pair.files)
            };
            Issue::new(
                "pak-file-override",
                Severity::Warning,
                &format!("{} overrides {files} from {}", pair.winner, pair.loser),
                format!(
                    "Both mods include the same path inside a .pak. Kingdom Come: Deliverance II uses the copy from the mod that loads last ({}). The copies in {} do nothing. Drag {} below {} on the Load order page to use its files instead.",
                    pair.winner, pair.loser, pair.loser, pair.winner
                ),
            )
        })
        .collect()
}

pub fn duplicate_mod_id_issues(groups: &[(String, Vec<String>)]) -> Vec<Issue> {
    groups
        .iter()
        .filter(|(_, names)| names.len() > 1)
        .map(|(id, names)| {
            Issue::new(
                "duplicate-mod-id",
                Severity::Warning,
                &format!("More than one mod uses the id {id}"),
                format!(
                    "{} all use {id}. The game keeps one Mods folder per id, so only the last of them in the load order is the copy that loads. Give one mod a different modid if both should load.",
                    names.join(", ")
                ),
            )
        })
        .collect()
}

/// `names` is every enabled mod that ships `user.cfg`, low priority first.
/// The last one replaces the whole file. Any `user.cfg` needs launch options
/// the game does not add by itself; Hearth does not edit store launch options.
pub fn user_cfg_issues(names: &[&str]) -> Vec<Issue> {
    let mut issues = Vec::new();
    if names.len() >= 2 {
        let winner = names[names.len() - 1];
        let earlier = names[..names.len() - 1].join(", ");
        issues.push(Issue::new(
            "user-cfg-conflict",
            Severity::Warning,
            "user.cfg is replaced, not merged",
            format!(
                "{winner}'s user.cfg replaces the whole file from {earlier}. Firefellow does not merge cvars. Put the lines you want into the mod that should win, and give that mod the higher priority."
            ),
        ));
    }
    if !names.is_empty() {
        issues.push(Issue::new(
            "user-cfg-launch-options",
            Severity::Info,
            "user.cfg needs launch options",
            "Add -devmode +exec user.cfg to the game's launch options when a mod page asks for them. -devmode also opens the console. Some mods only need +exec user.cfg. Firefellow does not change Steam, GOG, or Epic launch options.",
        ));
    }
    issues
}

fn scan(dir: &Path) -> (Vec<std::path::PathBuf>, usize) {
    let mut manifests = Vec::new();
    let mut paks = 0usize;
    let mut pending = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = pending.pop() {
        if seen > 4000 {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                if super::is_directory_link(&entry).ok() != Some(true) {
                    pending.push(entry.path());
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.eq_ignore_ascii_case("mod.manifest") {
                manifests.push(entry.path());
            } else if name.to_ascii_lowercase().ends_with(".pak") {
                paks += 1;
            }
        }
    }
    (manifests, paks)
}

fn collect_paks(dir: &Path, out: &mut Vec<std::path::PathBuf>, depth: usize) {
    if depth > 8 || out.len() >= 200 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if out.len() >= 200 {
            break;
        }
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            if super::is_directory_link(&entry).ok() != Some(true) {
                collect_paks(&entry.path(), out, depth + 1);
            }
            continue;
        }
        let name = entry.file_name();
        if name.to_string_lossy().to_ascii_lowercase().ends_with(".pak") {
            out.push(entry.path());
        }
    }
}

struct PakBudget {
    entries: usize,
    name_bytes: usize,
    decoded_bytes: u64,
}

fn pak_paths(path: &Path, budget: &mut PakBudget) -> Option<BTreeMap<String, u64>> {
    let file = File::open(path).ok()?;
    let mut archive = zip::unstable::read::ZipIterable::try_new(
        BufReader::new(file), Default::default(),
    ).ok()?;
    budget.entries = budget.entries.checked_sub(archive.len())?;
    let mut paths = BTreeMap::new();
    let entries = archive.files().ok()?;
    while let Some(entry) = entries.next() {
        let entry = entry.ok()?;
        let entry_name = entry.name().ok()?;
        budget.name_bytes = budget.name_bytes.checked_sub(entry_name.len())?;
        let Some(name) = normalize_entry(&entry_name) else { continue };
        if is_packed_metadata(&name) {
            continue;
        }
        let mut reader = entry.with_reader(entries.reader_mut(), zip::ZipReadOptions::new()).ok()?;
        paths.insert(name, hash_reader(&mut reader, &mut budget.decoded_bytes)?);
    }
    Some(paths)
}

/// The lowercased file name of a pak that sits directly in `Localization/`.
fn localization_pak(pak: &Path) -> Option<String> {
    let folder = pak.parent()?.file_name()?.to_str()?;
    if !folder.eq_ignore_ascii_case("localization") {
        return None;
    }
    pak.file_name()?.to_str().map(str::to_ascii_lowercase)
}

fn is_packed_metadata(path: &str) -> bool {
    matches!(path.rsplit('/').next(), Some("mod.manifest" | "mod.cfg"))
}

fn hash_reader(reader: &mut impl Read, remaining: &mut u64) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    let mut buf = [0u8; 8192];
    loop {
        let need = remaining.saturating_add(1).min(buf.len() as u64) as usize;
        match reader.read(&mut buf[..need]) {
            Ok(0) => return Some(hasher.finish()),
            Ok(n) => {
                let Some(left) = remaining.checked_sub(n as u64) else {
                    *remaining = 0;
                    return None;
                };
                *remaining = left;
                hasher.write(&buf[..n]);
            }
            Err(_) => return None,
        }
    }
}

fn normalize_entry(name: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in name.replace('\\', "/").split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        parts.push(part.to_ascii_lowercase());
    }
    if parts.is_empty() || name.ends_with(['/', '\\']) {
        None
    } else {
        Some(parts.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModCheck, SetupCheck, check_mod, check_setup};
    use hearth_core::{DeployTarget, GameDef, GameFamily, GameId, GameStore, StoreIds};
    use std::path::PathBuf;

    fn game() -> GameDef {
        GameDef {
            id: GameId::new("kingdomcomedeliverance2"),
            name: "Kingdom Come: Deliverance II".into(),
            nexus_domain: "kingdomcomedeliverance2".into(),
            family: GameFamily::KingdomCome,
            support: hearth_core::GameSupport::Full,
            store_ids: StoreIds::default(),
            executable: "Bin/Win64MasterMasterSteamPGO/KingdomCome.exe".into(),
            required_files: vec![],
            mod_dir: "Mods".into(),
            install_rules: Default::default(),
            script_extender: None,
            local_app_data_dir: None,
            my_games_dir: None,
        }
    }

    fn touch(dir: &Path, rel: &str, bytes: &[u8]) {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &byte in data {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            !crc
        }
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in files {
            let name_b = name.as_bytes();
            let crc = crc32(data);
            let local_off = u32::try_from(out.len()).unwrap();
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            let size = u32::try_from(data.len()).unwrap();
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&u16::try_from(name_b.len()).unwrap().to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_b);
            out.extend_from_slice(data);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&u16::try_from(name_b.len()).unwrap().to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&local_off.to_le_bytes());
            central.extend_from_slice(name_b);
        }
        let cd_off = u32::try_from(out.len()).unwrap();
        let cd_len = u32::try_from(central.len()).unwrap();
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        let count = u16::try_from(files.len()).unwrap();
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_len.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn pak_diagnostics_share_the_decoded_byte_budget() {
        let temp = tempfile::tempdir().unwrap();
        let pak = temp.path().join("sample.pak");
        fs::write(&pak, stored_zip(&[("scripts/test.lua", b"sample")])).unwrap();
        let mut budget = PakBudget { entries: 3, name_bytes: 200, decoded_bytes: 8 };
        assert!(pak_paths(&pak, &mut budget).is_some());
        assert_eq!(budget.decoded_bytes, 2);
        assert!(pak_paths(&pak, &mut budget).is_none());
        assert_eq!(budget.decoded_bytes, 0);
        let mut budget = PakBudget { entries: 0, name_bytes: 200, decoded_bytes: 8 };
        assert!(pak_paths(&pak, &mut budget).is_none());
        assert_eq!(budget.decoded_bytes, 8);
    }

    #[test]
    fn manifest_problems_are_per_mod_and_user_cfg_is_not_one() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        let root = temp.path();
        let check = |staging: &Path| {
            check_mod(&ModCheck {
                game: &def,
                store: GameStore::Steam,
                my_games: None,
                external_mods: None,
                game_root: root,
                mod_id: 1,
                mod_name: "Example",
                staging_dir: staging,
                target: DeployTarget::GameRoot,
                archive_md5: None,
                expected_md5: None,
                available_plugins: &[],
                other_enabled_staging: &[],
            })
        };
        let missing = temp.path().join("missing");
        touch(&missing, "Mods/example/Data/a.pak", b"pak");
        assert!(check(&missing).iter().any(|issue| issue.code == "missing-mod-manifest"));

        let broken = temp.path().join("broken");
        touch(&broken, "Mods/example/mod.manifest", b"nope");
        touch(&broken, "Mods/example/Data/a.pak", b"pak");
        assert!(check(&broken).iter().any(|issue| issue.code == "broken-mod-manifest"));

        let cfg = temp.path().join("cfg");
        touch(&cfg, "user.cfg", b"sys_maxfps = 60\n");
        assert!(check(&cfg).iter().all(|issue| issue.code != "missing-mod-manifest"));
    }

    #[test]
    fn later_pak_wins_and_a_bad_pak_does_not_fail_the_check() {
        let temp = tempfile::tempdir().unwrap();
        let earlier = temp.path().join("earlier");
        let later = temp.path().join("later");
        let junk = temp.path().join("junk");
        touch(&earlier, "Data/a.pak", &stored_zip(&[("Scripts/Item.xml", b"a"), ("only-a.txt", b"a")]));
        touch(&later, "Data/b.pak", &stored_zip(&[("scripts/item.xml", b"b")]));
        touch(&junk, "Data/c.pak", b"this is not a zip");
        let (early_paths, early_bad) = read_pak_paths(&earlier);
        let (late_paths, late_bad) = read_pak_paths(&later);
        let (junk_paths, junk_bad) = read_pak_paths(&junk);
        assert!(!early_bad && !late_bad && junk_bad && junk_paths.is_empty());
        let ordered = [("Tourist", &early_paths), ("Loose Pak", &late_paths)];
        let pairs = pak_pairs(&ordered);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].winner, "Loose Pak");
        assert_eq!(pairs[0].loser, "Tourist");
        assert_eq!(pairs[0].files, 1);
        let issues = pak_override_issues(&pairs);
        assert_eq!(issues[0].title, "Loose Pak overrides 1 file from Tourist");
        assert!(issues[0].detail.contains("loads last"));
    }

    #[test]
    fn identical_pak_files_and_packed_manifests_are_not_overrides() {
        let temp = tempfile::tempdir().unwrap();
        let alpha = temp.path().join("alpha");
        let beta = temp.path().join("beta");
        let same = b"<rows/>";
        touch(&alpha, "Data/a.pak", &stored_zip(&[
            ("mod.manifest", b"<modid>alpha</modid>"),
            ("mod.cfg", b"wh_sys = 1"),
            ("scripts/same.xml", same),
            ("scripts/diff.xml", b"alpha"),
        ]));
        touch(&beta, "Data/b.pak", &stored_zip(&[
            ("mod.manifest", b"<modid>beta</modid>"),
            ("mod.cfg", b"wh_sys = 2"),
            ("scripts/same.xml", same),
            ("scripts/diff.xml", b"beta"),
        ]));
        let (alpha_paths, alpha_bad) = read_pak_paths(&alpha);
        let (beta_paths, beta_bad) = read_pak_paths(&beta);
        assert!(!alpha_bad && !beta_bad);
        let pairs = pak_pairs(&[("Alpha", &alpha_paths), ("Beta", &beta_paths)]);
        assert_eq!(pairs.len(), 1, "{pairs:?}");
        assert_eq!(pairs[0].winner, "Beta");
        assert_eq!(pairs[0].files, 1, "{pairs:?}");
    }

    #[test]
    fn different_localization_languages_do_not_conflict() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        touch(&first, "Localization/English_xml.pak", &stored_zip(&[("text_ui.xml", b"Sword")]));
        touch(&second, "Localization/German_xml.pak", &stored_zip(&[("text_ui.xml", b"Schwert")]));
        let (english, _) = read_pak_paths(&first);
        let (german, _) = read_pak_paths(&second);
        assert!(!english.is_empty() && !german.is_empty());
        assert!(pak_pairs(&[("english", &english), ("german", &german)]).is_empty());
        let third = temp.path().join("third");
        touch(&third, "localization/english_XML.pak", &stored_zip(&[("Text_UI.xml", b"Blade")]));
        let (same_language, _) = read_pak_paths(&third);
        let pairs = pak_pairs(&[("first", &english), ("third", &same_language)]);
        assert_eq!(pairs.len(), 1, "{pairs:?}");
        assert_eq!((pairs[0].winner.as_str(), pairs[0].files), ("third", 1));
        // A Data pak with the same inner path is a different file.
        let data = temp.path().join("data");
        touch(&data, "Data/text.pak", &stored_zip(&[("text_ui.xml", b"Data")]));
        let (data, _) = read_pak_paths(&data);
        assert!(pak_pairs(&[("english", &english), ("data", &data)]).is_empty());
    }

    #[test]
    fn user_cfg_and_duplicate_ids_and_game_pass_are_setup_checks() {
        let dup = duplicate_mod_id_issues(&[("tourist_mod".into(), vec!["Tourist".into(), "Copy".into()])]);
        assert_eq!(dup[0].code, "duplicate-mod-id");
        let cfg = user_cfg_issues(&["Alpha", "Beta"]);
        assert!(cfg.iter().any(|issue| issue.code == "user-cfg-conflict" && issue.detail.contains("Beta")));
        assert!(cfg.iter().any(|issue| issue.code == "user-cfg-launch-options"));
        assert!(user_cfg_issues(&[]).is_empty());

        let temp = tempfile::tempdir().unwrap();
        touch(temp.path(), "gamelaunchhelper.exe", b"MZ");
        let def = game();
        let issues = check_setup(&SetupCheck {
            game: &def,
            game_root: temp.path(),
            mod_dir: &PathBuf::from("Mods"),
            plugins: &[],
        });
        assert!(issues.iter().any(|issue| issue.code == "xbox-mods-folder"));
        touch(temp.path(), "Bin/Win64MasterMasterSteamPGO/KingdomCome.exe", b"MZ");
        let issues = check_setup(&SetupCheck {
            game: &def,
            game_root: temp.path(),
            mod_dir: &PathBuf::from("Mods"),
            plugins: &[],
        });
        assert!(issues.iter().all(|issue| issue.code != "xbox-mods-folder"));
    }
}
