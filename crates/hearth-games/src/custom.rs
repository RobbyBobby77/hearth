//! Setups for games Hearth doesn't know, made on this PC with the player's OK.
//!
//! Ask Hearth suggests one. This module checks it against the real game folder
//! and turns it into an ordinary [`GameDef`], so installing, deploying, backing
//! up and removing mods work the same way as for any other game.

use crate::probe::{GameFindings, is_helper_program, stays_inside};
use crate::util::{inside, normalized, personal};
use hearth_core::install_rules::{Framework, InstallLocation, InstallRule, InstallRules, RuleMatch, RuleTarget, StripFolders};
use hearth_core::{DeployTarget, GameDef, GameFamily, GameId, GameSupport, StoreIds};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Every id made here starts like this, and no built-in game's does.
const ID_PREFIX: &str = "custom-";
const MAX_NAME: usize = 80;

/// How a game loads its mods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModLayout {
    /// One folder the game loads every mod from.
    ModsFolder,
    /// Mods packed like the game's own folder.
    GameFolders,
    #[serde(rename = "bepinex")]
    BepInEx,
    #[serde(rename = "melonloader")]
    MelonLoader,
    /// A folder for `.pak` files in an Unreal Engine game.
    UnrealPak,
}

impl ModLayout {
    /// The mod loader every mod in this layout needs.
    pub fn framework(self) -> Option<Framework> {
        match self {
            Self::BepInEx => Some(Framework::BepInEx),
            Self::MelonLoader => Some(Framework::MelonLoader),
            Self::ModsFolder | Self::GameFolders | Self::UnrealPak => None,
        }
    }
}

/// A suggested setup, before anything about it has been checked.
#[derive(Debug, Clone, Deserialize)]
pub struct SetupRequest {
    pub name: String,
    pub program: String,
    pub layout: ModLayout,
    #[serde(default)]
    pub mods_folder: Option<String>,
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default)]
    pub nexus_domain: Option<String>,
}

/// What's wrong with a suggested setup. The text goes back to whoever
/// suggested it, so it says how to put it right.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SetupProblem {
    #[error("Give the game's full name, up to {MAX_NAME} characters, without line breaks.")]
    Name,
    #[error("Firefellow already supports {0}. It doesn't need a setup: the player can add it on the Games page.")]
    AlreadySupported(String),
    #[error("program has to be a path to an .exe inside the game folder, such as Example.exe or Bin/Example.exe.")]
    ProgramPath,
    #[error("There's no {0} in the game folder. Use one of findings.programs from look_in_game_folder.")]
    ProgramMissing(String),
    #[error("{0} comes with the game but isn't the game itself. Use the first one in findings.programs.")]
    ProgramIsHelper(String),
    #[error("Fill in mods_folder: the folder this game's mods go in, inside the game folder.")]
    NeedsModsFolder,
    #[error("mods_folder has to be a folder inside the game, such as Mods or Data/Mods, without a drive letter or \"..\". If mods go straight into the game's own folders, use the game_folders layout.")]
    ModsFolderPath,
    #[error("{0} looks like a folder for saves or personal files. Firefellow doesn't put mods there.")]
    Personal(String),
    #[error("{0} is a link to another place on the PC. Firefellow only sets up folders that are really inside the game.")]
    Link(String),
    #[error("Fill in folders: the names of the game's top folders that mods add files to.")]
    NeedsFolders,
    #[error("\"{0}\" isn't the name of a single folder. List only top folders of the game, without slashes.")]
    FolderName(String),
    #[error("The game has none of these folders at its top level: {0}. Look at the game folder again and use names that are there.")]
    FoldersMissing(String),
    #[error("This doesn't look like a Unity game and {0} isn't in its folder, so {0} mods won't load. Pick another layout.")]
    NotUnity(&'static str),
    #[error("This game already has {0} in its folder, and the two loaders don't mix. Use the layout for {0}.")]
    OtherLoader(&'static str),
    #[error("No Content/Paks folder was found, so this doesn't look like an Unreal Engine game that loads .pak mods. Pick another layout.")]
    NotUnreal,
    #[error("For unreal_pak, mods_folder has to be inside {0}, such as {0}/~mods.")]
    OutsidePaks(String),
    #[error("nexus_domain is the last part of the game's Nexus Mods address, with only small letters and numbers. Leave it out if you haven't seen it.")]
    NexusDomain,
}

/// Whether this game was set up on this PC and isn't one of Hearth's own.
/// Ids also name folders, so only one that could have been made here counts.
pub fn is_custom(id: &GameId) -> bool {
    id.as_str().strip_prefix(ID_PREFIX).is_some_and(|slug| {
        !slug.is_empty() && slug.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    })
}

/// Checks a suggested setup against the game folder and turns it into a game.
///
/// `known` holds every game Hearth has. `replaces` is the earlier setup this
/// one updates: it keeps its id, and with that its mods.
pub fn custom_game(
    request: &SetupRequest,
    install: &Path,
    findings: &GameFindings,
    store_ids: StoreIds,
    known: &[GameDef],
    replaces: Option<&GameId>,
) -> Result<GameDef, SetupProblem> {
    let others = || known.iter().filter(|game| Some(&game.id) != replaces);
    let name = checked_name(&request.name)?;
    if let Some(game) = others().find(|game| same_game(game, &name, &store_ids)) {
        return Err(SetupProblem::AlreadySupported(game.name.clone()));
    }
    let executable = checked_program(&request.program, install)?;
    let nexus_domain = checked_domain(request.nexus_domain.as_deref())?;
    if let Some(game) = others().find(|game| !nexus_domain.is_empty() && game.nexus_domain == nexus_domain) {
        return Err(SetupProblem::AlreadySupported(game.name.clone()));
    }
    let (mod_dir, install_rules) = match request.layout {
        ModLayout::BepInEx => {
            loader_fits(findings, "BepInEx", "MelonLoader")?;
            ("BepInEx/plugins".to_owned(), bepinex_rules())
        }
        ModLayout::MelonLoader => {
            loader_fits(findings, "MelonLoader", "BepInEx")?;
            ("Mods".to_owned(), melonloader_rules())
        }
        ModLayout::UnrealPak => {
            let folder = checked_mods_folder(request.mods_folder.as_deref(), install)?;
            let project = unreal_project(&folder, findings)?;
            let rules = unreal_rules(&folder, &project);
            (folder, rules)
        }
        ModLayout::ModsFolder => {
            let folder = checked_mods_folder(request.mods_folder.as_deref(), install)?;
            let rules = mods_folder_rules(&folder);
            (folder, rules)
        }
        ModLayout::GameFolders => {
            let folders = checked_folders(&request.folders, install)?;
            (String::new(), InstallRules { rules: folders.iter().map(|folder| in_root(10, folder, "")).collect(), mod_types: Vec::new() })
        }
    };
    Ok(GameDef {
        id: replaces.cloned().unwrap_or_else(|| new_id(&name, known)),
        name,
        nexus_domain,
        family: GameFamily::Generic,
        support: GameSupport::Basic,
        store_ids,
        executable,
        required_files: Vec::new(),
        mod_dir,
        install_rules,
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    })
}

/// Whether `game` is the one with this name or one of these store ids.
pub fn same_game(game: &GameDef, name: &str, store_ids: &StoreIds) -> bool {
    let shares = |ours: &[String], theirs: &[String]| ours.iter().any(|id| theirs.iter().any(|other| id.eq_ignore_ascii_case(other)));
    let ours = &game.store_ids;
    let name = normalized(name);
    (!name.is_empty() && normalized(&game.name) == name)
        || ours.steam.iter().any(|id| store_ids.steam.contains(id))
        || shares(&ours.gog, &store_ids.gog)
        || shares(&ours.epic, &store_ids.epic)
        || shares(&ours.xbox, &store_ids.xbox)
}

fn checked_name(name: &str) -> Result<String, SetupProblem> {
    let name = name.trim();
    let fits = (1..=MAX_NAME).contains(&name.chars().count());
    if !fits || name.chars().any(char::is_control) || !name.chars().any(char::is_alphanumeric) {
        return Err(SetupProblem::Name);
    }
    Ok(name.to_owned())
}

fn checked_program(program: &str, install: &Path) -> Result<String, SetupProblem> {
    let path = inside(program).filter(|path| path.to_lowercase().ends_with(".exe")).ok_or(SetupProblem::ProgramPath)?;
    let path = as_on_disk(install, &path);
    let name = path.rsplit('/').next().unwrap_or(&path);
    if is_helper_program(name) {
        return Err(SetupProblem::ProgramIsHelper(name.to_owned()));
    }
    let file = install.join(&path);
    if !file.is_file() || !stays_inside(install, &file) {
        return Err(SetupProblem::ProgramMissing(path));
    }
    Ok(path)
}

fn checked_domain(domain: Option<&str>) -> Result<String, SetupProblem> {
    let domain = domain.unwrap_or_default().trim().to_lowercase();
    if domain.len() > MAX_NAME || !domain.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()) {
        return Err(SetupProblem::NexusDomain);
    }
    Ok(domain)
}

fn checked_mods_folder(folder: Option<&str>, install: &Path) -> Result<String, SetupProblem> {
    let folder = folder.map(str::trim).filter(|folder| !folder.is_empty()).ok_or(SetupProblem::NeedsModsFolder)?;
    let folder = as_on_disk(install, &inside(folder).ok_or(SetupProblem::ModsFolderPath)?);
    if personal(&folder) {
        return Err(SetupProblem::Personal(folder));
    }
    if !really_inside(install, &folder) {
        return Err(SetupProblem::Link(folder));
    }
    Ok(folder)
}

fn checked_folders(folders: &[String], install: &Path) -> Result<Vec<String>, SetupProblem> {
    let mut checked: Vec<String> = Vec::new();
    for folder in folders {
        let folder = folder.trim().trim_matches(['/', '\\']);
        let name = inside(folder).filter(|name| name == folder && !name.contains('/')).ok_or_else(|| SetupProblem::FolderName(folder.to_owned()))?;
        if personal(&name) {
            return Err(SetupProblem::Personal(name));
        }
        let name = as_on_disk(install, &name);
        if !really_inside(install, &name) {
            return Err(SetupProblem::Link(name));
        }
        if !checked.iter().any(|known| known.eq_ignore_ascii_case(&name)) {
            checked.push(name);
        }
    }
    if checked.is_empty() {
        return Err(SetupProblem::NeedsFolders);
    }
    // A mod may bring a folder the game doesn't have, but not only those.
    if !checked.iter().any(|folder| install.join(folder).is_dir()) {
        return Err(SetupProblem::FoldersMissing(checked.join(", ")));
    }
    Ok(checked)
}

/// The path with the spelling the folders already have on disk.
fn as_on_disk(install: &Path, relative: &str) -> String {
    let mut dir = install.to_path_buf();
    let mut parts = Vec::new();
    for part in relative.split('/') {
        let found = std::fs::read_dir(&dir).ok().and_then(|entries| {
            let names: Vec<String> = entries.flatten().filter_map(|entry| entry.file_name().into_string().ok()).collect();
            let exact = names.iter().any(|name| name == part);
            (!exact).then(|| names.into_iter().find(|name| name.eq_ignore_ascii_case(part))).flatten()
        });
        let part = found.unwrap_or_else(|| part.to_owned());
        dir.push(&part);
        parts.push(part);
    }
    parts.join("/")
}

/// Whether the part of the path that exists leads out of the game folder.
fn really_inside(install: &Path, relative: &str) -> bool {
    let path = install.join(relative);
    path.ancestors().find(|path| path.exists()).is_some_and(|path| stays_inside(install, path))
}

fn loader_fits(findings: &GameFindings, wanted: &'static str, other: &'static str) -> Result<(), SetupProblem> {
    if findings.has_loader(wanted) {
        return Ok(());
    }
    if findings.has_loader(other) {
        return Err(SetupProblem::OtherLoader(other));
    }
    if !findings.is_unity() {
        return Err(SetupProblem::NotUnity(wanted));
    }
    Ok(())
}

/// The project whose `Content/Paks` holds the folder.
fn unreal_project(folder: &str, findings: &GameFindings) -> Result<String, SetupProblem> {
    let first = findings.unreal_projects.first().ok_or(SetupProblem::NotUnreal)?;
    findings
        .unreal_projects
        .iter()
        .find(|project| folder.to_lowercase().starts_with(&format!("{project}/Content/Paks/").to_lowercase()))
        .cloned()
        .ok_or_else(|| SetupProblem::OutsidePaks(format!("{first}/Content/Paks")))
}

fn new_id(name: &str, known: &[GameDef]) -> GameId {
    let mut slug = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') && character != '\'' {
            slug.push('-');
        }
    }
    slug.truncate(40);
    let slug = slug.trim_end_matches('-');
    let base = format!("{ID_PREFIX}{}", if slug.is_empty() { "game" } else { slug });
    let free = |id: &str| !known.iter().any(|game| game.id.as_str().eq_ignore_ascii_case(id));
    let id = std::iter::once(base.clone()).chain((2..).map(|number| format!("{base}-{number}"))).find(|id| free(id));
    GameId(id.unwrap_or(base))
}

fn rule(priority: u32, matcher: RuleMatch, base: DeployTarget, path: &str, strip: StripFolders) -> InstallRule {
    InstallRule {
        priority,
        matcher,
        target: RuleTarget::Fixed(InstallLocation { base, path: path.to_owned() }),
        strip,
        framework: None,
    }
}

/// A folder an archive can start with, and the game folder it belongs in.
fn in_root(priority: u32, folder: &str, parent: &str) -> InstallRule {
    rule(priority, RuleMatch::UnwrappedFolder(folder.to_owned()), DeployTarget::GameRoot, parent, StripFolders::None)
}

/// Archives start anywhere along the path to the mods folder. For
/// `Data/Mods` that's `Data/Mods/One`, `Mods/One` or just `One`.
fn along(path: &str) -> Vec<InstallRule> {
    let parts: Vec<&str> = path.split('/').collect();
    parts.iter().enumerate().map(|(index, part)| in_root(10 + index as u32, part, &parts[..index].join("/"))).collect()
}

/// Everything no other rule took.
fn rest() -> InstallRule {
    rule(90, RuleMatch::Rest, DeployTarget::ModDir, "", StripFolders::None)
}

fn needing(framework: Framework, mut rules: Vec<InstallRule>) -> InstallRules {
    for rule in &mut rules {
        rule.framework = Some(framework);
    }
    InstallRules { rules, mod_types: Vec::new() }
}

/// The loader's own archive: everything beside its proxy library goes into
/// the game folder as it is.
fn loader_pack(proxy: &str) -> InstallRule {
    rule(5, RuleMatch::MarkerFile(proxy.to_owned()), DeployTarget::GameRoot, "", StripFolders::MarkerParent)
}

/// https://docs.bepinex.dev/articles/user_guide/installation/index.html
fn bepinex_rules() -> InstallRules {
    needing(
        Framework::BepInEx,
        vec![
            loader_pack("winhttp.dll"),
            in_root(10, "BepInEx", ""),
            in_root(20, "plugins", "BepInEx"),
            in_root(20, "patchers", "BepInEx"),
            in_root(20, "config", "BepInEx"),
            rest(),
        ],
    )
}

/// https://melonwiki.xyz: MelonLoader reads `Mods`, `Plugins`, `UserLibs` and
/// `UserData` in the game folder, and mods are the `.dll` files in `Mods`.
fn melonloader_rules() -> InstallRules {
    let mut rules = vec![loader_pack("version.dll")];
    rules.extend(["MelonLoader", "Mods", "Plugins", "UserLibs", "UserData"].map(|folder| in_root(10, folder, "")));
    rules.push(rule(80, RuleMatch::Extension("dll".to_owned()), DeployTarget::ModDir, "", StripFolders::FileParent));
    rules.push(rest());
    needing(Framework::MelonLoader, rules)
}

fn unreal_rules(folder: &str, project: &str) -> InstallRules {
    let mut rules = along(folder);
    let last = 10 + rules.len() as u32;
    // Blueprint mods and mod loaders have their own places in the project.
    rules.push(in_root(last, "LogicMods", &format!("{project}/Content/Paks")));
    rules.push(in_root(last, "Binaries", project));
    rules.extend(
        ["pak", "ucas", "utoc", "sig"]
            .map(|extension| rule(last + 10, RuleMatch::Extension(extension.to_owned()), DeployTarget::ModDir, "", StripFolders::FileParent)),
    );
    InstallRules { rules, mod_types: Vec::new() }
}

fn mods_folder_rules(folder: &str) -> InstallRules {
    let mut rules = along(folder);
    rules.push(rest());
    InstallRules { rules, mod_types: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::probe_game;
    use std::fs;
    use std::path::PathBuf;

    struct Game {
        _temp: tempfile::TempDir,
        root: PathBuf,
    }

    impl Game {
        fn new(files: &[&str]) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("Example Quest");
            for file in files {
                let path = root.join(file);
                if file.ends_with('/') {
                    fs::create_dir_all(path).unwrap();
                } else {
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(path, []).unwrap();
                }
            }
            Self { _temp: temp, root }
        }

        fn unity() -> Self {
            Self::new(&["Quest.exe", "Quest_Data/globalgamemanagers"])
        }

        fn setup(&self, request: &SetupRequest) -> Result<GameDef, SetupProblem> {
            custom_game(request, &self.root, &probe_game(&self.root), StoreIds::default(), &crate::builtin_games(), None)
        }
    }

    fn request(layout: ModLayout) -> SetupRequest {
        SetupRequest {
            name: "Example Quest".into(),
            program: "Quest.exe".into(),
            layout,
            mods_folder: None,
            folders: Vec::new(),
            nexus_domain: None,
        }
    }

    #[test]
    fn a_good_suggestion_becomes_an_ordinary_game() {
        let game = Game::unity();
        let request = SetupRequest { program: "quest.EXE".into(), nexus_domain: Some("ExampleQuest".into()), ..request(ModLayout::BepInEx) };
        let def = game.setup(&request).unwrap();
        assert_eq!(def.id.as_str(), "custom-example-quest");
        assert!(is_custom(&def.id));
        assert_eq!((def.executable.as_str(), def.mod_dir.as_str(), def.nexus_domain.as_str()), ("Quest.exe", "BepInEx/plugins", "examplequest"));
        assert_eq!((def.family, def.support), (GameFamily::Generic, GameSupport::Basic));
        assert!(crate::verify_install(&def, &game.root));
        // It's saved as JSON and read back on the next start.
        let saved = serde_json::to_string(&def).unwrap();
        assert_eq!(serde_json::from_str::<GameDef>(&saved).unwrap(), def);
    }

    #[test]
    fn only_ids_made_here_count_as_custom() {
        assert!(crate::builtin_games().iter().all(|game| !game.id.as_str().starts_with(ID_PREFIX)));
        assert!(is_custom(&GameId::new("custom-example-quest-2")));
        for id in ["custom-", "custom-../games", r"custom-a\b", "custom-A", "customgame", ""] {
            assert!(!is_custom(&GameId::new(id)), "{id}");
        }
    }

    #[test]
    fn games_hearth_knows_are_turned_away_by_name_store_or_nexus_page() {
        let game = Game::unity();
        let by_name = SetupRequest { name: "Stardew  Valley™".into(), ..request(ModLayout::BepInEx) };
        assert_eq!(game.setup(&by_name), Err(SetupProblem::AlreadySupported("Stardew Valley".into())));
        let by_page = SetupRequest { nexus_domain: Some("stardewvalley".into()), ..request(ModLayout::BepInEx) };
        assert_eq!(game.setup(&by_page), Err(SetupProblem::AlreadySupported("Stardew Valley".into())));
        let steam = StoreIds { steam: vec![413150], ..Default::default() };
        let by_store = custom_game(&request(ModLayout::BepInEx), &game.root, &probe_game(&game.root), steam, &crate::builtin_games(), None);
        assert_eq!(by_store, Err(SetupProblem::AlreadySupported("Stardew Valley".into())));
    }

    #[test]
    fn a_changed_setup_keeps_its_id_and_a_different_game_gets_its_own() {
        let game = Game::unity();
        let first = game.setup(&request(ModLayout::BepInEx)).unwrap();
        let mut known = crate::builtin_games();
        known.push(first.clone());
        let findings = probe_game(&game.root);
        let again = custom_game(&request(ModLayout::MelonLoader), &game.root, &findings, StoreIds::default(), &known, Some(&first.id)).unwrap();
        assert_eq!((again.id, again.mod_dir.as_str()), (first.id, "Mods"));
        // Different names can shorten to the same id.
        let other = SetupRequest { name: "Example: Quest!".into(), ..request(ModLayout::BepInEx) };
        let other = SetupRequest { name: format!("{} 時", other.name), ..other };
        let other = custom_game(&other, &game.root, &findings, StoreIds::default(), &known, None).unwrap();
        assert_eq!(other.id.as_str(), "custom-example-quest-2");
        let unwritable = SetupRequest { name: "時の旅".into(), ..request(ModLayout::BepInEx) };
        assert_eq!(game.setup(&unwritable).unwrap().id.as_str(), "custom-game");
    }

    #[test]
    fn names_programs_and_pages_are_checked() {
        let game = Game::new(&["Quest.exe", "Quest_Data/globalgamemanagers", "UnityCrashHandler64.exe", "notes.txt"]);
        for name in ["", "   ", "Two\nlines", "...", &"x".repeat(81)] {
            assert_eq!(game.setup(&SetupRequest { name: name.into(), ..request(ModLayout::BepInEx) }), Err(SetupProblem::Name), "{name:?}");
        }
        for program in ["", "notes.txt", "../Quest.exe", r"C:\Quest.exe", "/Quest.exe"] {
            let request = SetupRequest { program: program.into(), ..request(ModLayout::BepInEx) };
            assert_eq!(game.setup(&request), Err(SetupProblem::ProgramPath), "{program}");
        }
        let missing = SetupRequest { program: "Bin/Quest.exe".into(), ..request(ModLayout::BepInEx) };
        assert_eq!(game.setup(&missing), Err(SetupProblem::ProgramMissing("Bin/Quest.exe".into())));
        let helper = SetupRequest { program: "UnityCrashHandler64.exe".into(), ..request(ModLayout::BepInEx) };
        assert!(matches!(game.setup(&helper), Err(SetupProblem::ProgramIsHelper(_))));
        for domain in ["example quest", "nexusmods.com/examplequest", "example-quest"] {
            let request = SetupRequest { nexus_domain: Some(domain.into()), ..request(ModLayout::BepInEx) };
            assert_eq!(game.setup(&request), Err(SetupProblem::NexusDomain), "{domain}");
        }
    }

    #[test]
    fn mods_never_go_outside_the_game_or_into_saves() {
        let game = Game::new(&["Quest.exe", "mods/", "Data/"]);
        let with = |folder: &str| SetupRequest { mods_folder: Some(folder.into()), ..request(ModLayout::ModsFolder) };
        assert_eq!(game.setup(&request(ModLayout::ModsFolder)), Err(SetupProblem::NeedsModsFolder));
        for folder in ["../Mods", r"C:\Games\Mods", "/Mods", "Mods/../..", ".", "NUL", "a:b"] {
            assert_eq!(game.setup(&with(folder)), Err(SetupProblem::ModsFolderPath), "{folder}");
        }
        for folder in ["Saves", "Data/SaveGames/Mods", "AppData/Mods"] {
            assert!(matches!(game.setup(&with(folder)), Err(SetupProblem::Personal(_))), "{folder}");
        }
        // The folder keeps the spelling it has on disk, and may be new.
        assert_eq!(game.setup(&with("Mods/")).unwrap().mod_dir, "mods");
        assert_eq!(game.setup(&with(r"data\Extra Mods")).unwrap().mod_dir, "Data/Extra Mods");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_game_is_refused() {
        let game = Game::new(&["Quest.exe"]);
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), game.root.join("Mods")).unwrap();
        let through = SetupRequest { mods_folder: Some("Mods/New".into()), ..request(ModLayout::ModsFolder) };
        assert_eq!(game.setup(&through), Err(SetupProblem::Link("Mods/New".into())));
    }

    #[test]
    fn game_folders_have_to_be_there() {
        let game = Game::new(&["Quest.exe", "Data/base.bin", "Saves/"]);
        let with = |folders: &[&str]| SetupRequest { folders: folders.iter().map(|folder| (*folder).into()).collect(), ..request(ModLayout::GameFolders) };
        assert_eq!(game.setup(&with(&[])), Err(SetupProblem::NeedsFolders));
        assert_eq!(game.setup(&with(&["Data/Maps"])), Err(SetupProblem::FolderName("Data/Maps".into())));
        assert_eq!(game.setup(&with(&["..", "Data"])), Err(SetupProblem::FolderName("..".into())));
        assert_eq!(game.setup(&with(&["natives"])), Err(SetupProblem::FoldersMissing("natives".into())));
        assert!(matches!(game.setup(&with(&["Data", "saves"])), Err(SetupProblem::Personal(_))));
        let def = game.setup(&with(&["data/", "DATA", "scripts"])).unwrap();
        assert_eq!(def.mod_dir, "");
        let names: Vec<_> = def.install_rules.rules.iter().filter_map(|rule| rule.matcher.name()).collect();
        assert_eq!(names, ["Data", "scripts"]);
    }

    #[test]
    fn a_loader_has_to_fit_the_game() {
        let plain = Game::new(&["Quest.exe"]);
        assert_eq!(plain.setup(&request(ModLayout::BepInEx)), Err(SetupProblem::NotUnity("BepInEx")));
        let melon = Game::new(&["Quest.exe", "Quest_Data/globalgamemanagers", "MelonLoader/MelonLoader.dll"]);
        assert_eq!(melon.setup(&request(ModLayout::BepInEx)), Err(SetupProblem::OtherLoader("MelonLoader")));
        assert!(melon.setup(&request(ModLayout::MelonLoader)).is_ok());
        // BepInEx also runs in some games that aren't made with Unity.
        let other = Game::new(&["Quest.exe", "BepInEx/core/BepInEx.dll"]);
        assert!(other.setup(&request(ModLayout::BepInEx)).is_ok());
    }

    #[test]
    fn pak_mods_need_an_unreal_projects_folder() {
        let with = |folder: &str| SetupRequest { mods_folder: Some(folder.into()), ..request(ModLayout::UnrealPak) };
        assert_eq!(Game::new(&["Quest.exe"]).setup(&with("Mods")), Err(SetupProblem::NotUnreal));
        let game = Game::new(&["Quest.exe", "QuestGame/Content/Paks/base.pak"]);
        for folder in ["Mods", "QuestGame/Content/Paks"] {
            assert_eq!(game.setup(&with(folder)), Err(SetupProblem::OutsidePaks("QuestGame/Content/Paks".into())), "{folder}");
        }
        assert_eq!(game.setup(&with("questgame/content/paks/~mods")).unwrap().mod_dir, "QuestGame/Content/Paks/~mods");
    }

    #[test]
    fn every_problem_reads_as_advice() {
        for problem in [
            SetupProblem::Name,
            SetupProblem::NeedsModsFolder,
            SetupProblem::NotUnity("BepInEx"),
            SetupProblem::OutsidePaks("Quest/Content/Paks".into()),
            SetupProblem::NexusDomain,
        ] {
            let text = problem.to_string();
            assert!(text.ends_with('.') && text.len() > 30, "{text}");
        }
    }
}
