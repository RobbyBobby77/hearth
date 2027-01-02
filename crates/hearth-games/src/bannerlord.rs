//! Form a single-player launch: what Bannerlord's own launcher has turned on,
//! plus the mods turned on in Hearth. The launcher's settings are only read.
use crate::{GameError, game_path};
use hearth_core::bannerlord::{self, BASE, Module, ModuleError};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What Play starts, and what the player should know about it.
#[derive(Debug, serde::Serialize)]
pub struct Lineup {
    /// Module ids in load order, as Bannerlord's command line takes them.
    pub modules: Vec<String>,
    /// The same modules by the names a player knows.
    pub names: Vec<String>,
    /// What comes from outside Hearth, and what stays off and why.
    pub notes: Vec<String>,
}

/// A module in the game folder or the Steam Workshop that Hearth didn't add.
struct Found {
    module: Module,
    workshop: bool,
}

/// The launcher's list by lowercase id: the place in its load order and
/// whether the module is turned on.
type Ticks = HashMap<String, (usize, bool)>;

/// Works out the launch. `enabled` holds the staging folders of the profile's
/// mods, lowest priority first, and `disabled` those of the other mods in
/// Hearth. `launcher` is Bannerlord's own LauncherData.xml.
pub fn lineup(
    root: &Path,
    enabled: &[&Path],
    disabled: &[&Path],
    launcher: Option<&Path>,
) -> Result<Lineup, ModuleError> {
    let modules = game_path(root, "Modules");
    check_base(&modules)?;
    let ours = deployed(&modules, enabled)?;
    // The launcher always lists the base modules, so an empty list isn't one.
    let listed = launcher
        .and_then(bannerlord::read_launcher)
        .unwrap_or_default();
    let mut ticks = Ticks::new();
    for (place, (id, on)) in listed.iter().enumerate() {
        ticks.entry(key(id)).or_insert((place, *on));
    }

    let mut seen: HashSet<_> = ours.iter().map(|module| key(&module.id)).collect();
    let (mut on, off) = installed(&modules, workshop_folder(root), &ticks, &mut seen);
    let waiting = take_incomplete(&mut on, &ours);
    if let Some(problem) = ours
        .iter()
        .find_map(|module| blocked(module, &off, &waiting))
    {
        return Err(problem);
    }
    // A mod that's off in Hearth is gone from the game folder on purpose.
    let hidden = disabled
        .iter()
        .flat_map(|staging| scan(&game_path(staging, "Modules")));
    seen.extend(hidden.map(|module| key(&module.id)));
    let lost = listed
        .iter()
        .filter(|(id, on)| *on && !seen.contains(&key(id)))
        .map(|(id, _)| id.clone())
        .collect();
    let notes = notes(!listed.is_empty(), &on, &off, &waiting, lost);

    let loading: Vec<_> = on.into_iter().map(|found| found.module).chain(ours).collect();
    let labels: HashMap<_, _> = loading
        .iter()
        .map(|module| (module.id.clone(), label(module)))
        .collect();
    let modules = bannerlord::order(loading)?;
    let names = modules
        .iter()
        .map(|id| labels.get(id).unwrap_or(id).clone())
        .collect();
    Ok(Lineup {
        modules,
        names,
        notes,
    })
}

fn key(id: &str) -> String {
    id.to_ascii_lowercase()
}

/// Whether every part the game can't do without is in place and readable.
fn check_base(modules: &Path) -> Result<(), ModuleError> {
    for name in BASE {
        let module = bannerlord::read(&game_path(modules, format!("{name}/SubModule.xml")))?;
        if !module.id.eq_ignore_ascii_case(name) {
            return Err(ModuleError::Invalid);
        }
    }
    Ok(())
}

/// The modules of the mods turned on in Hearth, checked against the copies in
/// the game folder.
fn deployed(modules: &Path, enabled: &[&Path]) -> Result<Vec<Module>, ModuleError> {
    let mut all = Vec::new();
    for staging in enabled {
        let mut dirs = Vec::new();
        for entry in game_path(staging, "Modules")
            .read_dir()
            .map_err(|_| ModuleError::Invalid)?
        {
            let entry = entry.map_err(|_| ModuleError::Invalid)?;
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                return Err(ModuleError::Invalid);
            }
            dirs.push(entry.file_name());
            if dirs.len() + all.len() > 512 {
                return Err(ModuleError::TooMany);
            }
        }
        if dirs.is_empty() {
            return Err(ModuleError::Invalid);
        }
        dirs.sort();
        for name in dirs {
            let rel = Path::new(&name).join("SubModule.xml");
            let deployed = bannerlord::read(&game_path(modules, &rel))?;
            let staged = bannerlord::read(&game_path(staging, Path::new("Modules").join(&rel)))?;
            if deployed.id != staged.id
                || deployed.needs != staged.needs
                || bannerlord::reserved(&deployed.id)
            {
                return Err(ModuleError::Invalid);
            }
            all.push(deployed);
        }
    }
    Ok(all)
}

/// The modules Hearth didn't add: those that load, in load order, and those
/// that stay off. Skips ids in `seen` and adds the ones it takes.
fn installed(
    modules: &Path,
    workshop: Option<PathBuf>,
    ticks: &Ticks,
    seen: &mut HashSet<String>,
) -> (Vec<Found>, Vec<Found>) {
    // Like the game, take the copy in Modules over one from the Workshop.
    let game = scan(modules).into_iter().map(|module| (module, false));
    let steam = workshop.iter().flat_map(|dir| scan(dir));
    let mut found = Vec::new();
    for (module, workshop) in game.chain(steam.map(|module| (module, true))) {
        let ticked = ticks.get(&key(&module.id)).is_some_and(|(_, on)| *on);
        // Multiplayer parts aren't part of the choice, so don't mention them.
        if (module.single_player || ticked) && seen.insert(key(&module.id)) {
            found.push(Found { module, workshop });
        }
    }
    let (mut on, off): (Vec<_>, Vec<_>) = found
        .into_iter()
        .partition(|found| loads(&found.module, ticks));
    on.sort_by_key(|found| place(&found.module, ticks));
    (on, off)
}

/// The modules in the folders of `dir`, in name order. A folder without a
/// readable SubModule.xml is skipped. If the launcher expects it, a note says so.
fn scan(dir: &Path) -> Vec<Module> {
    let entries = dir.read_dir().into_iter().flatten().flatten();
    let mut folders: Vec<_> = entries.map(|entry| entry.path()).collect();
    folders.sort();
    folders
        .iter()
        .take(4096)
        .filter_map(|folder| bannerlord::read_installed(&game_path(folder, "SubModule.xml")))
        .collect()
}

fn loads(module: &Module, ticks: &Ticks) -> bool {
    // Bannerlord can't start without Native, whatever its launcher says.
    module.id.eq_ignore_ascii_case("Native")
        || ticks
            .get(&key(&module.id))
            .map_or_else(|| module.starts_on(), |(_, on)| *on)
}

/// Follows the launcher's order. Only parts of the game load without being
/// listed there, and they go first.
fn place(module: &Module, ticks: &Ticks) -> (usize, usize) {
    let listed = ticks.get(&key(&module.id)).map_or(0, |(place, _)| place + 1);
    let base = BASE
        .iter()
        .position(|name| module.id.eq_ignore_ascii_case(name));
    (listed, base.unwrap_or(BASE.len()))
}

/// Where Steam keeps this copy's Workshop mods. 261550 is Bannerlord on Steam.
fn workshop_folder(root: &Path) -> Option<PathBuf> {
    let common = root
        .parent()
        .filter(|dir| crate::steam::is_steamapps_common(dir))?;
    Some(common.parent()?.join("workshop/content/261550"))
}

/// Where Bannerlord's own launcher keeps which modules are turned on.
#[cfg(not(target_os = "linux"))]
pub fn launcher_data() -> Option<PathBuf> {
    let documents = crate::documents_directory()?;
    Some(documents.join("Mount and Blade II Bannerlord/Configs/LauncherData.xml"))
}

/// Hearth doesn't start Bannerlord on Linux.
#[cfg(target_os = "linux")]
pub fn launcher_data() -> Option<PathBuf> {
    None
}

/// Takes out modules that need something Play won't load, and names it. The
/// game's launcher doesn't start those either.
fn take_incomplete(on: &mut Vec<Found>, ours: &[Module]) -> Vec<(Found, String)> {
    let mut waiting = Vec::new();
    loop {
        let loading = on.iter().map(|found| &found.module).chain(ours);
        let ids: HashSet<_> = loading.map(|module| key(&module.id)).collect();
        let next = on.iter().enumerate().find_map(|(at, found)| {
            let mut needs = found.module.needs.iter();
            let need = needs.find(|need| !ids.contains(&key(need)))?;
            Some((at, need.clone()))
        });
        let Some((at, need)) = next else {
            return waiting;
        };
        waiting.push((on.remove(at), need));
    }
}

/// Why something `module` needs won't load although it's installed.
fn blocked(module: &Module, off: &[Found], waiting: &[(Found, String)]) -> Option<ModuleError> {
    module.needs.iter().find_map(|need| {
        let named = |found: &Found| found.module.id.eq_ignore_ascii_case(need);
        if let Some(found) = off.iter().find(|found| named(found)) {
            return Some(ModuleError::TurnedOff(label(module), label(&found.module)));
        }
        let at = waiting.iter().position(|(found, _)| named(found))?;
        let (found, missing) = &waiting[at];
        // Report the first broken link. It was taken out before this one.
        blocked(&found.module, off, &waiting[..at])
            .or_else(|| Some(ModuleError::Missing(label(&found.module), missing.clone())))
    })
}

fn notes(
    listed: bool,
    on: &[Found],
    off: &[Found],
    waiting: &[(Found, String)],
    lost: Vec<String>,
) -> Vec<String> {
    let extra = on
        .iter()
        .map(|found| &found.module)
        .filter(|module| !BASE.iter().any(|name| module.id.eq_ignore_ascii_case(name)));
    let mut notes = Vec::new();
    for (text, names) in [
        (
            if listed {
                "Turned on in Bannerlord's own launcher, so also loading"
            } else {
                "On by default in Bannerlord, so also loading"
            },
            extra.map(label).collect(),
        ),
        (
            if listed {
                "Not turned on in Bannerlord's own launcher, so staying off"
            } else {
                "Staying off, because Firefellow couldn't read the settings of Bannerlord's own launcher"
            },
            off.iter().map(|found| label(&found.module)).collect(),
        ),
        (
            "Left out, because a needed module isn't installed or turned on",
            waiting
                .iter()
                .map(|(found, need)| format!("{} (needs {need})", label(&found.module)))
                .collect(),
        ),
        (
            "Turned on in Bannerlord's own launcher, but Firefellow can't find or read the files",
            lost,
        ),
    ] {
        if !names.is_empty() {
            notes.push(format!("{text}: {}.", list(&names)));
        }
    }
    if !notes.is_empty() {
        notes.push(
            "To change this, open Bannerlord's own launcher, turn modules on or off and close it. Then press Play again."
                .into(),
        );
    }
    if on.iter().any(|found| found.workshop) {
        notes.push("Keep Steam running so the Steam Workshop mods can load.".into());
    }
    notes
}

/// The name a player sees in Bannerlord's own launcher.
fn label(module: &Module) -> String {
    if module.id.eq_ignore_ascii_case("NavalDLC") {
        return "War Sails".into();
    }
    // Names can start with a translation key, as in {=abc123}Better Smithing.
    let name = module
        .name
        .strip_prefix("{=")
        .and_then(|rest| rest.split_once('}'))
        .map_or(module.name.as_str(), |(_, name)| name);
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    if name.is_empty() {
        module.id.clone()
    } else {
        name
    }
}

fn list(names: &[String]) -> String {
    const SHOWN: usize = 8;
    // Naming one more takes no more room than "and 1 more".
    if names.len() > SHOWN + 1 {
        let more = names.len() - SHOWN;
        return format!("{} and {more} more", names[..SHOWN].join(", "));
    }
    match names {
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

#[cfg(any(not(target_os = "linux"), test))]
fn launch_args(order: &[String]) -> [String; 2] {
    [
        "/singleplayer".into(),
        format!("_MODULES_*{}*_MODULES_", order.join("*")),
    ]
}

#[cfg(not(target_os = "linux"))]
pub fn launch(root: &Path, order: &[String]) -> Result<u32, GameError> {
    let executable = game_path(root, "bin/Win64_Shipping_Client/Bannerlord.exe");
    let mut command = std::process::Command::new(&executable);
    command
        .current_dir(executable.parent().unwrap_or(root))
        .args(launch_args(order));
    crate::launch::spawn(&executable, &mut command)
}

#[cfg(target_os = "linux")]
pub fn launch(_: &Path, _: &[String]) -> Result<u32, GameError> {
    Err(GameError::NotSteamInstall)
}

#[cfg(test)]
mod tests {
    use super::*;
    const OFFICIAL: &str = r#"<ModuleType value="Official"/>"#;
    const OPTIONAL: &str = r#"<ModuleType value="OfficialOptional"/>"#;
    const BASE_IDS: [&str; 5] = [
        "Native",
        "SandBoxCore",
        "CustomBattle",
        "Sandbox",
        "StoryMode",
    ];
    const CHANGE: &str = "To change this, open Bannerlord's own launcher, turn modules on or off and close it. Then press Play again.";
    const STEAM: &str = "Keep Steam running so the Steam Workshop mods can load.";

    #[test]
    fn launch_keeps_the_entire_order_in_one_argument() {
        assert_eq!(
            launch_args(&["Native".into(), "Example Mod".into()]),
            ["/singleplayer", "_MODULES_*Native*Example Mod*_MODULES_"]
        );
    }

    /// A made-up Steam library with Bannerlord and its base modules.
    struct Library(tempfile::TempDir);

    impl Library {
        fn new() -> Self {
            let library = Self(tempfile::tempdir().unwrap());
            for (folder, id) in BASE.iter().zip(BASE_IDS) {
                write(&library.root().join("Modules").join(folder), id, OFFICIAL);
            }
            library
        }

        fn root(&self) -> PathBuf {
            self.0.path().join("steamapps/common/Bannerlord")
        }

        fn game(&self, id: &str, tags: &str) {
            write(&self.root().join("Modules").join(id), id, tags);
        }

        fn workshop(&self, item: u32, id: &str, tags: &str) {
            let items = self.0.path().join("steamapps/workshop/content/261550");
            write(&items.join(item.to_string()), id, tags);
        }

        /// A mod installed with Hearth. Deploying puts it in the game folder.
        fn hearth(&self, id: &str, tags: &str, deploy: bool) -> PathBuf {
            let staging = self.0.path().join("staging").join(id);
            write(&staging.join("Modules").join(id), id, tags);
            if deploy {
                self.game(id, tags);
            }
            staging
        }

        fn launcher(&self, ticks: &[(&str, bool)]) -> PathBuf {
            let rows = ticks.iter().map(|(id, on)| {
                format!("<UserModData><Id>{id}</Id><IsSelected>{on}</IsSelected></UserModData>")
            });
            let rows = rows.collect::<String>();
            let path = self.0.path().join("LauncherData.xml");
            let content = format!(
                "<UserData><SingleplayerData><ModDatas>{rows}</ModDatas></SingleplayerData></UserData>"
            );
            std::fs::write(&path, content).unwrap();
            path
        }

        fn lineup(&self, enabled: &[&Path], ticks: &[(&str, bool)]) -> Result<Lineup, ModuleError> {
            lineup(&self.root(), enabled, &[], Some(&self.launcher(ticks)))
        }
    }

    fn write(folder: &Path, id: &str, tags: &str) {
        std::fs::create_dir_all(folder).unwrap();
        let content = format!(r#"<Module><Id value="{id}"/>{tags}</Module>"#);
        std::fs::write(folder.join("SubModule.xml"), content).unwrap();
    }

    fn needs(id: &str) -> String {
        format!(r#"<DependedModules><DependedModule Id="{id}"/></DependedModules>"#)
    }

    #[test]
    fn only_enabled_modules_are_added_and_they_must_be_deployed() {
        let library = Library::new();
        library.game("Other", "");
        let harmony = library.hearth("Bannerlord.Harmony", "", false);
        assert!(library.lineup(&[&harmony], &[]).is_err());
        library.hearth("Bannerlord.Harmony", "", true);
        let lineup = library.lineup(&[&harmony], &[]).unwrap();
        assert_eq!(lineup.modules[0], "Bannerlord.Harmony");
        assert_eq!(lineup.modules[1..], BASE_IDS);
    }

    #[test]
    fn the_launchers_choices_load_together_with_hearths_mods() {
        let library = Library::new();
        library.game("NavalDLC", OPTIONAL);
        library.game(
            "BirthAndDeath",
            &format!(r#"{OPTIONAL}<Name value="Birth and Death"/>"#),
        );
        library.game("Multiplayer", r#"<ModuleCategory value="Multiplayer"/>"#);
        library.workshop(1, "Bannerlord.Harmony", r#"<Name value="Harmony"/>"#);
        library.workshop(2, "Taverns", &needs("Bannerlord.Harmony"));
        let fleet = library.hearth("Fleet", &needs("NavalDLC"), true);
        let ticks = [
            ("Native", true),
            ("SandBoxCore", true),
            ("Sandbox", true),
            ("NavalDLC", true),
            ("Taverns", true),
            ("Bannerlord.Harmony", true),
            ("CustomBattle", false),
            ("StoryMode", true),
            ("Fleet", false),
        ];
        let lineup = library.lineup(&[&fleet], &ticks).unwrap();
        assert_eq!(
            lineup.modules,
            [
                "Bannerlord.Harmony",
                "Native",
                "SandBoxCore",
                "Sandbox",
                "NavalDLC",
                "Taverns",
                "StoryMode",
                "Fleet"
            ]
        );
        assert_eq!(lineup.names[0], "Harmony");
        assert_eq!(lineup.names[4], "War Sails");
        assert_eq!(
            lineup.notes,
            [
                "Turned on in Bannerlord's own launcher, so also loading: War Sails, Taverns and Harmony.",
                "Not turned on in Bannerlord's own launcher, so staying off: Birth and Death and CustomBattle.",
                CHANGE,
                STEAM,
            ]
        );
    }

    #[test]
    fn a_game_with_only_hearths_mods_needs_no_notes() {
        let library = Library::new();
        let taverns = library.hearth("Taverns", "", true);
        let lineup = library
            .lineup(&[&taverns], &BASE_IDS.map(|id| (id, true)))
            .unwrap();
        assert_eq!(lineup.modules[..5], BASE_IDS);
        assert_eq!(lineup.modules[5..], ["Taverns"]);
        assert!(lineup.notes.is_empty(), "{:?}", lineup.notes);
    }

    #[test]
    fn without_the_launchers_list_only_the_games_own_defaults_load() {
        let library = Library::new();
        library.game(
            "NavalDLC",
            &format!(r#"{OPTIONAL}<DefaultModule value="true"/>"#),
        );
        library.workshop(1, "Taverns", "");
        let empty = library.launcher(&[]);
        let damaged = library.0.path().join("damaged.xml");
        std::fs::write(&damaged, "<UserData><SingleplayerData>").unwrap();
        for launcher in [None, Some(Path::new("missing.xml")), Some(&empty), Some(&damaged)] {
            let lineup = lineup(&library.root(), &[], &[], launcher).unwrap();
            assert_eq!(lineup.modules[..5], BASE_IDS);
            assert_eq!(lineup.modules[5..], ["NavalDLC"]);
            assert_eq!(
                lineup.notes,
                [
                    "On by default in Bannerlord, so also loading: War Sails.",
                    "Staying off, because Firefellow couldn't read the settings of Bannerlord's own launcher: Taverns.",
                    CHANGE,
                ]
            );
        }
    }

    #[test]
    fn the_launcher_can_turn_off_parts_of_the_game_but_not_native() {
        let library = Library::new();
        let ticks = BASE_IDS.map(|id| (id, matches!(id, "SandBoxCore" | "Sandbox")));
        let lineup = library.lineup(&[], &ticks).unwrap();
        assert_eq!(lineup.modules, ["Native", "SandBoxCore", "Sandbox"]);
        assert_eq!(
            lineup.notes,
            [
                "Not turned on in Bannerlord's own launcher, so staying off: CustomBattle and StoryMode.",
                CHANGE,
            ]
        );
    }

    #[test]
    fn modules_that_lack_something_stay_out_with_whatever_needs_them() {
        let library = Library::new();
        library.workshop(1, "Fleet", &needs("Harbour"));
        library.workshop(2, "Harbour", &needs("Gone"));
        let lineup = library
            .lineup(&[], &[("Fleet", true), ("Harbour", true)])
            .unwrap();
        assert_eq!(lineup.modules, BASE_IDS);
        assert_eq!(
            lineup.notes,
            [
                "Left out, because a needed module isn't installed or turned on: Harbour (needs Gone) and Fleet (needs Harbour).",
                CHANGE,
            ]
        );
    }

    #[test]
    fn a_hearth_mod_says_which_module_to_turn_on_or_install() {
        let library = Library::new();
        library.game("NavalDLC", OPTIONAL);
        library.workshop(1, "Harbour", &needs("NavalDLC"));
        library.workshop(2, "Docks", &needs("Gone"));
        let ticks = [("Harbour", true), ("Docks", true)];
        for (need, problem) in [
            (
                "navaldlc",
                ModuleError::TurnedOff("Fleet".into(), "War Sails".into()),
            ),
            (
                "Harbour",
                ModuleError::TurnedOff("Harbour".into(), "War Sails".into()),
            ),
            ("Docks", ModuleError::Missing("Docks".into(), "Gone".into())),
            (
                "Nowhere",
                ModuleError::Missing("Fleet".into(), "Nowhere".into()),
            ),
        ] {
            let fleet = library.hearth("Fleet", &needs(need), true);
            assert_eq!(library.lineup(&[&fleet], &ticks).unwrap_err(), problem);
        }
    }

    #[test]
    fn mods_turned_off_in_hearth_are_not_reported_as_lost() {
        let library = Library::new();
        let fleet = library.hearth("Fleet", "", false);
        let launcher = library.launcher(&[("Fleet", true), ("Old", true), ("Older", false)]);
        let lineup = lineup(&library.root(), &[], &[&fleet], Some(&launcher)).unwrap();
        assert_eq!(lineup.modules, BASE_IDS);
        assert_eq!(
            lineup.notes,
            [
                "Turned on in Bannerlord's own launcher, but Firefellow can't find or read the files: Old.",
                CHANGE,
            ]
        );
    }

    #[test]
    fn the_copy_in_the_game_folder_wins_over_the_workshop() {
        let library = Library::new();
        library.game("Taverns", r#"<Name value="Manual copy"/>"#);
        library.workshop(1, "TAVERNS", r#"<Name value="Workshop copy"/>"#);
        let lineup = library.lineup(&[], &[("taverns", true)]).unwrap();
        assert_eq!(lineup.names[5..], ["Manual copy"]);
        assert!(!lineup.notes.contains(&STEAM.to_owned()));
    }

    #[test]
    fn workshop_mods_are_only_looked_for_in_a_steam_library() {
        let steam = Path::new("library/steamapps/common/Mount & Blade II Bannerlord");
        assert_eq!(
            workshop_folder(steam).unwrap(),
            Path::new("library/steamapps/workshop/content/261550")
        );
        assert_eq!(workshop_folder(Path::new("games/Bannerlord")), None);
    }

    #[test]
    fn names_and_lists_stay_short_enough_to_read() {
        let named = |id: &str, name: &str| {
            label(&Module {
                id: id.into(),
                name: name.into(),
                ..Default::default()
            })
        };
        assert_eq!(named("Smith", "{=abc123}Better Smithing"), "Better Smithing");
        assert_eq!(named("Smith", " \n"), "Smith");
        assert_eq!(named("Smith", &"x".repeat(80)), "x".repeat(60));
        let names = |count: usize| list(&(1..=count).map(|n| n.to_string()).collect::<Vec<_>>());
        assert_eq!(names(1), "1");
        assert_eq!(names(2), "1 and 2");
        assert_eq!(names(9), "1, 2, 3, 4, 5, 6, 7, 8 and 9");
        assert_eq!(names(10), "1, 2, 3, 4, 5, 6, 7, 8 and 2 more");
    }
}
