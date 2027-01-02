//! What Hearth can tell about a game from its files: the engine, its programs,
//! mod loaders, folders that already hold mods, and anti-cheat.
//!
//! This reads names and a few header bytes. It never follows links and never
//! writes anything.

use crate::custom::ModLayout;
use crate::util::{inside, normalized, personal};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::Path;

/// Deep enough for `<Project>/Binaries/Win64/<Game>.exe`.
const MAX_DEPTH: usize = 4;
const MAX_ENTRIES: usize = 60_000;
const MAX_LISTED: usize = 200;

/// Everything worth knowing before choosing where a game's mods go.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GameFindings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// Unreal Engine: folders that hold `Content/Paks`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreal_projects: Vec<String>,
    /// Best guess first.
    pub programs: Vec<Program>,
    pub mod_loaders: Vec<String>,
    /// Folders that look like they're for mods.
    pub mod_folders: Vec<ModFolder>,
    pub anti_cheat: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested: Option<Suggestion>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Program {
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bits: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModFolder {
    pub folder: String,
    pub items: usize,
}

/// What the files alone point to. A mod's own notes outrank it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    pub layout: ModLayout,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mods_folder: Option<String>,
}

impl GameFindings {
    pub fn is_unity(&self) -> bool {
        self.engine.as_deref().is_some_and(|engine| engine.starts_with("Unity"))
    }

    pub fn has_loader(&self, name: &str) -> bool {
        self.mod_loaders.iter().any(|loader| loader.starts_with(name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FolderEntry {
    pub name: String,
    /// `folder` or `file`.
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FolderListing {
    pub entries: Vec<FolderEntry>,
    /// How many entries were left out.
    pub more: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FolderProblem {
    #[error("That isn't a folder inside the game. Use a path like Game/Content, without a drive letter or \"..\".")]
    Outside,
    #[error("The game has no folder with that path. List the folder above it to see what's there.")]
    NotFound,
    #[error("That looks like a folder for saves or personal files. Firefellow doesn't share what's in those.")]
    Personal,
    #[error("Firefellow couldn't open that folder.")]
    Unreadable,
}

/// The names in one folder of a game, folders first.
pub fn list_folder(install: &Path, folder: &str) -> Result<FolderListing, FolderProblem> {
    let relative = match folder.trim() {
        "" | "." | "/" | "\\" => String::new(),
        text => inside(text).ok_or(FolderProblem::Outside)?,
    };
    if personal(&relative) {
        return Err(FolderProblem::Personal);
    }
    let path = crate::game_path(install, &relative);
    if !path.is_dir() {
        return Err(FolderProblem::NotFound);
    }
    if !stays_inside(install, &path) {
        return Err(FolderProblem::Outside);
    }
    let mut entries: Vec<FolderEntry> = std::fs::read_dir(&path)
        .map_err(|_| FolderProblem::Unreadable)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            let size = entry.metadata().ok().filter(|_| kind.is_file()).map(|meta| meta.len());
            Some(FolderEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                kind: if kind.is_dir() { "folder" } else { "file" },
                size,
            })
        })
        .collect();
    entries.sort_by(|a, b| b.kind.cmp(a.kind).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    let more = entries.len().saturating_sub(MAX_LISTED);
    entries.truncate(MAX_LISTED);
    Ok(FolderListing { entries, more })
}

/// Whether `path`, with links resolved, is still in the game's folder.
pub(crate) fn stays_inside(install: &Path, path: &Path) -> bool {
    matches!((install.canonicalize(), path.canonicalize()), (Ok(root), Ok(path)) if path.starts_with(&root))
}

/// Looks a game folder over.
pub fn probe_game(install: &Path) -> GameFindings {
    let tree = Tree::read(install);
    let folder_name = install.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let projects = unreal_projects(&tree);
    let unity = unity_data_folders(&tree);
    let mod_loaders = mod_loaders(&tree);
    let mod_folders = mod_folders(&tree, install);
    let engine = if unity.is_empty() && !tree.has_file("UnityPlayer.dll") {
        if projects.is_empty() { other_engine(&tree).map(str::to_owned) } else { Some("Unreal Engine".to_owned()) }
    } else if tree.has_file("GameAssembly.dll") {
        Some("Unity (IL2CPP)".to_owned())
    } else {
        Some("Unity (Mono)".to_owned())
    };
    let mut findings = GameFindings {
        programs: programs(&tree, install, &folder_name, &unity),
        anti_cheat: anti_cheat(&tree),
        engine,
        unreal_projects: projects,
        mod_loaders,
        mod_folders,
        suggested: None,
        notes: Vec::new(),
    };
    findings.suggested = suggest(&findings);
    findings.notes = notes(&findings, &tree);
    findings
}

struct Entry {
    path: String,
    dir: bool,
    size: u64,
}

/// The game's names, down to [`MAX_DEPTH`].
struct Tree {
    entries: Vec<Entry>,
    by_name: HashMap<String, usize>,
    cut: bool,
}

impl Tree {
    fn read(root: &Path) -> Self {
        let mut tree = Self { entries: Vec::new(), by_name: HashMap::new(), cut: false };
        // Breadth first, so a folder with very many files can't hide the rest.
        let mut waiting = VecDeque::from([(root.to_path_buf(), String::new(), 1)]);
        while let Some((dir, prefix, depth)) = waiting.pop_front() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.filter_map(Result::ok) {
                let (Ok(kind), Some(name)) = (entry.file_type(), entry.file_name().to_str().map(str::to_owned)) else { continue };
                if kind.is_symlink() {
                    continue;
                }
                if tree.entries.len() == MAX_ENTRIES {
                    tree.cut = true;
                    return tree;
                }
                let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
                if kind.is_dir() && depth < MAX_DEPTH {
                    waiting.push_back((entry.path(), path.clone(), depth + 1));
                }
                let size = if kind.is_file() { entry.metadata().map_or(0, |meta| meta.len()) } else { 0 };
                tree.by_name.insert(path.to_lowercase(), tree.entries.len());
                tree.entries.push(Entry { path, dir: kind.is_dir(), size });
            }
        }
        tree
    }

    fn find(&self, path: &str) -> Option<&Entry> {
        self.by_name.get(&path.to_lowercase()).map(|index| &self.entries[*index])
    }

    fn has_file(&self, path: &str) -> bool {
        self.find(path).is_some_and(|entry| !entry.dir)
    }

    fn has_dir(&self, path: &str) -> bool {
        self.find(path).is_some_and(|entry| entry.dir)
    }

    fn files(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|entry| !entry.dir)
    }

    fn dirs(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().filter(|entry| entry.dir).map(|entry| entry.path.as_str())
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn has_extension(path: &str, extension: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, found)| found.eq_ignore_ascii_case(extension))
}

/// `<Name>_Data` folders with Unity's own files in them.
fn unity_data_folders(tree: &Tree) -> Vec<String> {
    tree.dirs()
        .filter(|dir| dir.len() > 5 && dir.is_char_boundary(dir.len() - 5) && dir[dir.len() - 5..].eq_ignore_ascii_case("_data"))
        .filter(|dir| {
            ["globalgamemanagers", "data.unity3d", "mainData", "Managed/UnityEngine.dll", "level0"]
                .iter()
                .any(|file| tree.has_file(&format!("{dir}/{file}")))
        })
        .map(str::to_owned)
        .collect()
}

fn unreal_projects(tree: &Tree) -> Vec<String> {
    tree.dirs()
        .filter_map(|dir| {
            let at = dir.len().checked_sub("/Content/Paks".len())?;
            (dir.is_char_boundary(at) && dir[at..].eq_ignore_ascii_case("/Content/Paks")).then(|| dir[..at].to_owned())
        })
        .filter(|project| !project.eq_ignore_ascii_case("Engine"))
        .collect()
}

/// Engines Hearth only names. There's no one way to install mods for them.
fn other_engine(tree: &Tree) -> Option<&'static str> {
    let root_file = |extension: &str| tree.files().any(|entry| !entry.path.contains('/') && has_extension(&entry.path, extension));
    if tree.has_file("re_chunk_000.pak") {
        Some("RE Engine")
    } else if tree.has_file("game/bin/win64/engine2.dll") {
        Some("Source 2")
    } else if tree.files().any(|entry| file_name(&entry.path).eq_ignore_ascii_case("gameinfo.txt")) && tree.has_dir("bin") {
        Some("Source")
    } else if tree.has_file("data.win") {
        Some("GameMaker")
    } else if tree.has_dir("renpy") && tree.has_dir("game") {
        Some("Ren'Py")
    } else if tree.has_file("js/rmmz_core.js") || tree.has_file("www/js/rpg_core.js") || tree.has_file("js/rpg_core.js") {
        Some("RPG Maker MV or MZ")
    } else if root_file("rgss3a") || root_file("rgss2a") || root_file("rgssad") {
        Some("RPG Maker")
    } else if root_file("pck") {
        Some("Godot")
    } else if tree.files().any(|entry| parent(&entry.path).eq_ignore_ascii_case("Data") && has_extension(&entry.path, "esm")) {
        Some("Creation Engine or Gamebryo")
    } else if ["MonoGame.Framework.dll", "FNA.dll"].iter().any(|file| tree.has_file(file)) {
        Some("MonoGame or FNA")
    } else {
        None
    }
}

fn mod_loaders(tree: &Tree) -> Vec<String> {
    let anywhere = |name: &str| tree.files().any(|entry| file_name(&entry.path).eq_ignore_ascii_case(name));
    let mut found = Vec::new();
    if tree.has_file("BepInEx/core/BepInEx.dll") {
        found.push("BepInEx 5");
    } else if tree.has_file("BepInEx/core/BepInEx.Core.dll") {
        found.push("BepInEx 6");
    }
    if ["net6/MelonLoader.dll", "net35/MelonLoader.dll", "MelonLoader.dll"]
        .iter()
        .any(|file| tree.has_file(&format!("MelonLoader/{file}")))
    {
        found.push("MelonLoader");
    }
    if anywhere("UE4SS.dll") {
        found.push("UE4SS");
    }
    if tree.has_dir("reframework") {
        found.push("REFramework");
    }
    if tree.files().any(|entry| has_extension(&entry.path, "asi")) {
        found.push("an ASI loader");
    }
    found.into_iter().map(str::to_owned).collect()
}

fn mod_folders(tree: &Tree, install: &Path) -> Vec<ModFolder> {
    const NAMES: [&str; 8] = ["mods", "mod", "~mods", "logicmods", "addons", "custom", "usermods", "user_mods"];
    let mut found: Vec<ModFolder> = tree
        .dirs()
        .filter(|dir| {
            let name = file_name(dir).to_lowercase();
            // Deeper folders called "mod" are more often part of the game.
            let depth = dir.split('/').count();
            NAMES.contains(&name.as_str()) && (depth <= 2 || matches!(name.as_str(), "~mods" | "logicmods" | "mods"))
                || dir.eq_ignore_ascii_case("BepInEx/plugins")
        })
        .map(|dir| ModFolder { folder: dir.to_owned(), items: std::fs::read_dir(install.join(dir)).map_or(0, Iterator::count) })
        .collect();
    found.sort_by_key(|found| (found.folder.split('/').count(), found.folder.to_lowercase()));
    found.truncate(10);
    found
}

fn anti_cheat(tree: &Tree) -> Vec<String> {
    const MARKERS: [(&str, &str); 14] = [
        ("easyanticheat", "Easy Anti-Cheat"),
        ("easyanticheat_eos", "Easy Anti-Cheat"),
        ("easyanticheat_eos_setup.exe", "Easy Anti-Cheat"),
        ("easyanticheat_setup.exe", "Easy Anti-Cheat"),
        ("start_protected_game.exe", "Easy Anti-Cheat"),
        ("battleye", "BattlEye"),
        ("beservice.exe", "BattlEye"),
        ("beservice_x64.exe", "BattlEye"),
        ("gameguard", "nProtect GameGuard"),
        ("gameguard.des", "nProtect GameGuard"),
        ("xigncode", "XIGNCODE3"),
        ("anticheatexpert", "AntiCheatExpert"),
        ("equ8_conf.json", "EQU8"),
        ("pbsvc.exe", "PunkBuster"),
    ];
    let mut found: Vec<String> = Vec::new();
    for entry in &tree.entries {
        let name = file_name(&entry.path).to_lowercase();
        if let Some((_, label)) = MARKERS.iter().find(|(marker, _)| *marker == name)
            && !found.iter().any(|known| known == label)
        {
            found.push((*label).to_owned());
        }
    }
    found.sort();
    found
}

/// Programs that come with a game but aren't the game.
pub(crate) fn is_helper_program(name: &str) -> bool {
    let name = name.to_lowercase();
    ["unins", "easyanticheat", "beservice", "start_protected_game", "7z", "install"].iter().any(|start| name.starts_with(start))
        || ["setup.exe", "installer.exe", "updater.exe", "touchup.exe", "cleanup.exe"].iter().any(|end| name.ends_with(end))
        || [
            "crashhandler", "crashreport", "crashpad", "crashsender", "crashdump", "errorreport", "bugreport", "redist",
            "prereq", "dotnet", "directx", "dxwebsetup", "subprocess", "cefprocess", "webhelper", "gamelaunchhelper",
        ]
        .iter()
        .any(|part| name.contains(part))
}

fn programs(tree: &Tree, install: &Path, folder_name: &str, unity: &[String]) -> Vec<Program> {
    const SKIP: [&str; 10] = [
        "_commonredist", "commonredist", "redist", "redistributables", "directx", "__installer", "installers", "easyanticheat",
        "battleye", "extras",
    ];
    const SIDE_JOBS: [&str; 7] = ["launcher", "server", "editor", "config", "settings", "benchmark", "tool"];
    let game = normalized(folder_name);
    let mut ranked: Vec<(i64, &Entry)> = tree
        .files()
        .filter(|entry| has_extension(&entry.path, "exe") && !is_helper_program(file_name(&entry.path)))
        .filter(|entry| !entry.path.split('/').any(|part| SKIP.contains(&part.to_lowercase().as_str())))
        .map(|entry| {
            let stem = &entry.path[..entry.path.len() - ".exe".len()];
            let name = normalized(file_name(stem));
            let mut score = (entry.size / 5_000_000).min(20) as i64;
            if unity.iter().any(|data| data.eq_ignore_ascii_case(&format!("{stem}_Data"))) {
                score += 100;
            }
            if !entry.path.contains('/') {
                score += 60;
            } else if stem.to_lowercase().ends_with("-shipping") {
                score += 40;
            }
            if !name.is_empty() && !game.is_empty() && (name.contains(&game) || game.contains(&name)) {
                score += 30;
            }
            if SIDE_JOBS.iter().any(|word| name.contains(word)) {
                score -= 50;
            }
            (score, entry)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));
    ranked
        .into_iter()
        .take(8)
        .map(|(_, entry)| Program { file: entry.path.clone(), bits: program_bits(&install.join(&entry.path)) })
        .collect()
}

/// 64 or 32, from the program's own header.
fn program_bits(path: &Path) -> Option<u8> {
    let mut header = Vec::with_capacity(4096);
    std::fs::File::open(path).ok()?.take(4096).read_to_end(&mut header).ok()?;
    let start = u32::from_le_bytes(header.get(0x3c..0x40)?.try_into().ok()?) as usize;
    if header.get(..2)? != b"MZ" || header.get(start..start.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    match u16::from_le_bytes(header.get(start + 4..start + 6)?.try_into().ok()?) {
        0x8664 | 0xAA64 => Some(64),
        0x014C => Some(32),
        _ => None,
    }
}

fn suggest(findings: &GameFindings) -> Option<Suggestion> {
    let only = |layout| Some(Suggestion { layout, mods_folder: None });
    if findings.has_loader("BepInEx") {
        return only(ModLayout::BepInEx);
    }
    if findings.has_loader("MelonLoader") {
        return only(ModLayout::MelonLoader);
    }
    if findings.is_unity() {
        return only(ModLayout::BepInEx);
    }
    if let [project] = findings.unreal_projects.as_slice() {
        let paks = format!("{project}/Content/Paks/");
        let existing = findings.mod_folders.iter().map(|found| &found.folder).find(|folder| {
            folder.to_lowercase().starts_with(&paks.to_lowercase()) && !file_name(folder).eq_ignore_ascii_case("LogicMods")
        });
        return Some(Suggestion {
            layout: ModLayout::UnrealPak,
            mods_folder: Some(existing.cloned().unwrap_or_else(|| format!("{paks}~mods"))),
        });
    }
    let top: Vec<_> = findings.mod_folders.iter().filter(|found| !found.folder.contains('/')).collect();
    match top.as_slice() {
        [only] => Some(Suggestion { layout: ModLayout::ModsFolder, mods_folder: Some(only.folder.clone()) }),
        _ => None,
    }
}

fn notes(findings: &GameFindings, tree: &Tree) -> Vec<String> {
    let mut notes = Vec::new();
    if findings.is_unity() {
        if !findings.has_loader("BepInEx") && !findings.has_loader("MelonLoader") {
            notes.push(
                "No mod loader is installed yet. Most mods for Unity games need BepInEx and some need MelonLoader. The mod says which."
                    .to_owned(),
            );
        }
        let kind = if findings.engine.as_deref() == Some("Unity (IL2CPP)") { "IL2CPP" } else { "Mono" };
        notes.push(format!("Unity comes in two kinds. This game's is {kind}, so its mod loader and mods have to be for {kind}."));
    }
    if !findings.unreal_projects.is_empty() {
        let in_paks = |extension: &str| {
            tree.files().any(|entry| has_extension(&entry.path, extension) && parent(&entry.path).to_lowercase().ends_with("/content/paks"))
        };
        if in_paks("utoc") {
            notes.push("The game keeps its files in .utoc and .ucas containers, so its .pak mods usually come with those too.".to_owned());
        }
        if in_paks("sig") {
            notes.push("The game signs its .pak files. Some games then refuse unsigned mods unless another mod turns that check off.".to_owned());
        }
    }
    if tree.has_file("MicrosoftGame.config") || tree.has_file("appxmanifest.xml") {
        notes.push("This is the Xbox app's version of the game. Some mods and mod loaders don't work with it.".to_owned());
    }
    if findings.programs.is_empty() {
        notes.push("No Windows program was found in this folder. It may be the wrong folder, or a version of the game for another system.".to_owned());
    }
    if tree.cut {
        notes.push("The folder is very large, so Firefellow looked at only part of it.".to_owned());
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A game folder with these files. A name ending in `/` is an empty folder.
    fn game(files: &[&str]) -> (tempfile::TempDir, std::path::PathBuf) {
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
        (temp, root)
    }

    fn exe(path: &Path, machine: u16) {
        let mut bytes = vec![0; 256];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c] = 0x80;
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn a_unity_game_names_its_program_its_kind_and_its_loader() {
        let (_temp, root) = game(&[
            "Launch.exe",
            "UnityPlayer.dll",
            "UnityCrashHandler64.exe",
            "Quest_Data/globalgamemanagers",
            "Quest_Data/Managed/Assembly-CSharp.dll",
            "_CommonRedist/vcredist/vc_redist.x64.exe",
        ]);
        exe(&root.join("Quest.exe"), 0x8664);
        let found = probe_game(&root);
        assert_eq!(found.engine.as_deref(), Some("Unity (Mono)"));
        assert_eq!(found.programs[0], Program { file: "Quest.exe".into(), bits: Some(64) });
        assert_eq!(found.programs.len(), 2, "{:?}", found.programs);
        assert!(found.mod_loaders.is_empty());
        assert_eq!(found.suggested.as_ref().unwrap().layout, ModLayout::BepInEx);
        assert!(found.notes.iter().any(|note| note.contains("No mod loader")));

        fs::create_dir_all(root.join("BepInEx/core")).unwrap();
        fs::create_dir_all(root.join("BepInEx/plugins/One")).unwrap();
        fs::write(root.join("BepInEx/core/BepInEx.dll"), []).unwrap();
        fs::write(root.join("GameAssembly.dll"), []).unwrap();
        let found = probe_game(&root);
        assert_eq!(found.engine.as_deref(), Some("Unity (IL2CPP)"));
        assert_eq!(found.mod_loaders, ["BepInEx 5"]);
        assert_eq!(found.mod_folders, [ModFolder { folder: "BepInEx/plugins".into(), items: 1 }]);
        assert!(!found.notes.iter().any(|note| note.contains("No mod loader")));
    }

    #[test]
    fn melonloader_wins_over_the_unity_default() {
        let (_temp, root) = game(&["Quest.exe", "Quest_Data/globalgamemanagers", "MelonLoader/net6/MelonLoader.dll", "version.dll", "Mods/"]);
        let found = probe_game(&root);
        assert_eq!(found.mod_loaders, ["MelonLoader"]);
        assert_eq!(found.suggested, Some(Suggestion { layout: ModLayout::MelonLoader, mods_folder: None }));
    }

    #[test]
    fn an_unreal_game_gets_its_projects_pak_folder() {
        let (_temp, root) = game(&[
            "Quest.exe",
            "Engine/Content/Paks/engine.pak",
            "Engine/Extras/Redist/en-us/UEPrereqSetup_x64.exe",
            "QuestGame/Binaries/Win64/Quest-Win64-Shipping.exe",
            "QuestGame/Content/Paks/pakchunk0.pak",
            "QuestGame/Content/Paks/global.utoc",
        ]);
        let found = probe_game(&root);
        assert_eq!(found.engine.as_deref(), Some("Unreal Engine"));
        assert_eq!(found.unreal_projects, ["QuestGame"]);
        assert_eq!(found.programs.iter().map(|program| program.file.as_str()).collect::<Vec<_>>(), ["Quest.exe", "QuestGame/Binaries/Win64/Quest-Win64-Shipping.exe"]);
        assert_eq!(found.suggested.as_ref().unwrap().mods_folder.as_deref(), Some("QuestGame/Content/Paks/~mods"));
        assert!(found.notes.iter().any(|note| note.contains(".utoc")));

        // A folder that's already there is better evidence than the usual name.
        fs::create_dir_all(root.join("QuestGame/Content/Paks/LogicMods")).unwrap();
        fs::create_dir_all(root.join("QuestGame/Content/Paks/Mods")).unwrap();
        let found = probe_game(&root);
        assert_eq!(found.suggested.unwrap().mods_folder.as_deref(), Some("QuestGame/Content/Paks/Mods"));
    }

    #[test]
    fn a_plain_mods_folder_is_suggested_only_when_there_is_one() {
        let (_temp, root) = game(&["Quest.exe", "Mods/readme.txt", "data/maps/one.bin"]);
        let found = probe_game(&root);
        assert_eq!(found.engine, None);
        assert_eq!(found.suggested, Some(Suggestion { layout: ModLayout::ModsFolder, mods_folder: Some("Mods".into()) }));
        fs::create_dir(root.join("addons")).unwrap();
        assert_eq!(probe_game(&root).suggested, None);
    }

    #[test]
    fn anti_cheat_is_reported_once_and_its_programs_are_not_the_game() {
        let (_temp, root) = game(&["Quest.exe", "start_protected_game.exe", "EasyAntiCheat/EasyAntiCheat_EOS_Setup.exe", "BattlEye/BEService.exe"]);
        let found = probe_game(&root);
        assert_eq!(found.anti_cheat, ["BattlEye", "Easy Anti-Cheat"]);
        assert_eq!(found.programs.len(), 1);
    }

    #[test]
    fn a_game_with_crash_in_its_name_still_has_a_program() {
        assert!(!is_helper_program("CrashKart.exe"));
        assert!(!is_helper_program("Setup Simulator.exe"));
        for helper in ["UnityCrashHandler64.exe", "unins000.exe", "dxsetup.exe", "CrashReportClient.exe", "gamelaunchhelper.exe"] {
            assert!(is_helper_program(helper), "{helper}");
        }
    }

    #[test]
    fn a_folder_without_a_program_says_so() {
        let (_temp, root) = game(&["notes.txt"]);
        let found = probe_game(&root);
        assert!(found.programs.is_empty());
        assert!(found.notes.iter().any(|note| note.contains("No Windows program")));
        assert_eq!(probe_game(&root.join("missing")).programs, []);
    }

    #[test]
    fn a_listing_stays_in_the_game_and_out_of_saves() {
        let (_temp, root) = game(&["Quest.exe", "data/one.bin", "data/two/", "Saves/Casey.sav", "saved_items/a.txt"]);
        let top = list_folder(&root, "").unwrap();
        assert_eq!(top.entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(), ["data", "saved_items", "Saves", "Quest.exe"]);
        assert_eq!(list_folder(&root, "data").unwrap().entries.len(), 2);
        assert_eq!(list_folder(&root, r"data\two").unwrap().entries.len(), 0);
        for outside in ["..", "data/../..", "C:/Windows", "/etc", r"\\server\share"] {
            assert_eq!(list_folder(&root, outside), Err(FolderProblem::Outside), "{outside}");
        }
        assert_eq!(list_folder(&root, "Saves"), Err(FolderProblem::Personal));
        assert_eq!(list_folder(&root, "nope"), Err(FolderProblem::NotFound));
        assert_eq!(list_folder(&root, "Quest.exe"), Err(FolderProblem::NotFound));
    }

    #[test]
    fn long_listings_are_cut_and_say_how_much_is_missing() {
        let (_temp, root) = game(&["data/"]);
        for index in 0..205 {
            fs::write(root.join(format!("data/{index:03}.bin")), []).unwrap();
        }
        let listing = list_folder(&root, "data").unwrap();
        assert_eq!((listing.entries.len(), listing.more), (200, 5));
    }
}
