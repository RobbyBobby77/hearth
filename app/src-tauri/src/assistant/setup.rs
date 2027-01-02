//! Setting up a game Hearth doesn't support. The model works out where mods
//! go. Hearth checks that against the real files, tries it on a mod, and saves
//! it once the player agrees. Nothing here writes into a game folder.
//!
//! The model never sees where anything is on this PC. It gets handles, such as
//! `game-1` and `mod-1`, and this file knows what they stand for.

use super::chat::{Card, Item, Pick};
use super::host::{Action, Host, fit};
use super::tools::{open, plain, store_name};
use crate::ctx::{AppCtx, blocking, lock};
use crate::custom_games::{self, CustomGame, folder_conflict, same_folder};
use hearth_core::{GameDef, GameStore, StoreIds, noop_sink};
use hearth_games::{
    GameFindings, InstalledTitle, ModLayout, SetupProblem, SetupRequest, containing_title, custom_game, find_titles, installed_titles,
    is_custom, list_folder, probe_game, same_game, verify_install,
};
use hearth_install::{Analysis, ExtractCancel, ExtractLimits, InstallError, ModSample, analyze, extract_with_limits_and_cancel, inspect_mod};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tauri::Manager;

/// The handle for the game that's open in Hearth.
const OPEN: &str = "open";
const TITLES: usize = 5;
const FILES: usize = 200;
const LIST_BYTES: usize = 12_000;
const TEXT_BYTES: usize = 16 * 1024;
/// Enough for any mod worth learning from. Texture packs can be far larger.
const SAMPLE: ExtractLimits = ExtractLimits { expanded_bytes: 2 << 30, entries: 50_000, root_file: None };

// ---- handles ---------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct FoundGame {
    pub name: String,
    pub folder: PathBuf,
    pub store: GameStore,
    pub store_ids: StoreIds,
}

impl From<&InstalledTitle> for FoundGame {
    fn from(title: &InstalledTitle) -> Self {
        Self { name: title.name.clone(), folder: title.path.clone(), store: title.store, store_ids: title.store_ids.clone() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct PickedMod {
    pub name: String,
    pub archive: PathBuf,
}

/// What this chat's handles stand for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Handles {
    games: Vec<FoundGame>,
    mods: Vec<PickedMod>,
}

impl Handles {
    /// The same folder keeps its handle.
    fn add_game(&mut self, game: FoundGame) -> String {
        let index = self.games.iter().position(|known| same_folder(&known.folder, &game.folder)).unwrap_or_else(|| {
            self.games.push(game);
            self.games.len() - 1
        });
        format!("game-{}", index + 1)
    }

    fn add_mod(&mut self, picked: PickedMod) -> String {
        let index = self.mods.iter().position(|known| known.archive == picked.archive).unwrap_or_else(|| {
            self.mods.push(picked);
            self.mods.len() - 1
        });
        format!("mod-{}", index + 1)
    }

    fn game(&self, handle: &str) -> Option<&FoundGame> {
        self.games.get(numbered(handle, "game-")?)
    }

    fn picked(&self, handle: &str) -> Option<&PickedMod> {
        self.mods.get(numbered(handle, "mod-")?)
    }

    fn newest_mod(&self) -> Option<String> {
        (!self.mods.is_empty()).then(|| format!("mod-{}", self.mods.len()))
    }

    /// Every folder that would say something about this PC.
    pub fn folders(&self) -> impl Iterator<Item = &Path> {
        let games = self.games.iter().map(|game| game.folder.as_path());
        games.chain(self.mods.iter().filter_map(|picked| picked.archive.parent()))
    }
}

/// `mod-2` is the second one.
fn numbered(handle: &str, kind: &str) -> Option<usize> {
    handle.strip_prefix(kind)?.parse::<usize>().ok()?.checked_sub(1)
}

fn game_for(host: &Host, handle: &str) -> Result<FoundGame, String> {
    if handle == OPEN {
        let active = open(host)?;
        return Ok(FoundGame {
            name: active.def.name.clone(),
            folder: active.install.path.clone(),
            store: active.install.store,
            store_ids: active.def.store_ids.clone(),
        });
    }
    let handles = lock(&host.handles);
    handles.game(handle).cloned().ok_or_else(|| "No game has that handle. Get one from find_games or choose_game_folder.".into())
}

// ---- finding the game ------------------------------------------------------

/// How well Hearth knows a game: `built_in`, `experimental` or `none`.
fn support(game: &FoundGame, known: &[GameDef], set_up: &[CustomGame]) -> &'static str {
    // A store can list a game under another name, but its files don't lie.
    let built_in = known
        .iter()
        .filter(|def| !is_custom(&def.id))
        .any(|def| same_game(def, &game.name, &game.store_ids) || verify_install(def, &game.folder));
    if built_in {
        "built_in"
    } else if set_up.iter().any(|earlier| is_same_setup(earlier, game, &game.name)) {
        "experimental"
    } else {
        "none"
    }
}

fn is_same_setup(earlier: &CustomGame, game: &FoundGame, name: &str) -> bool {
    same_folder(&earlier.folder, &game.folder) || same_game(&earlier.def, name, &game.store_ids)
}

/// Gives a game its handle and describes it to the model.
fn introduce(host: &Host, game: FoundGame) -> Value {
    let ctx = &host.ctx;
    let set_up = custom_games::load(&ctx.store());
    let support = support(&game, &ctx.games(), &set_up);
    host.privacy.hide(&game.folder);
    let view = json!({ "name": game.name, "store": store_name(game.store), "support": support });
    let handle = lock(&host.handles).add_game(game);
    let mut described = json!({ "game": handle });
    if let (Some(described), Value::Object(view)) = (described.as_object_mut(), view) {
        described.extend(view);
    }
    described
}

pub(super) async fn find_games(host: &Host, name: String) -> Result<Value, String> {
    let host = host.clone();
    blocking(move || {
        let titles = installed_titles();
        let found = find_titles(&titles, &name);
        let games: Vec<Value> = found.iter().take(TITLES).map(|title| introduce(&host, (*title).into())).collect();
        Ok(json!({
            "games": games,
            "other_games": found.len().saturating_sub(TITLES),
            "hearth_supports": supported_names(&host.ctx.games(), &name),
        }))
    })
    .await
    .map_err(plain)
}

/// Hearth's own games with that name, installed or not.
fn supported_names(known: &[GameDef], name: &str) -> Vec<String> {
    let titles: Vec<InstalledTitle> = known
        .iter()
        .filter(|def| !is_custom(&def.id))
        .map(|def| InstalledTitle {
            name: def.name.clone(),
            path: PathBuf::new(),
            store: GameStore::Manual,
            store_ids: StoreIds::default(),
        })
        .collect();
    find_titles(&titles, name).into_iter().take(TITLES).map(|title| title.name.clone()).collect()
}

pub(super) fn ask_for_folder(name: &str) -> (Card, Action) {
    let mut card = Card::new(format!("Where is {name} installed?"), "Choose a folder…");
    card.why = Some("Pick the folder that has the game's program in it. Firefellow only looks inside.".into());
    card.pick = Some(Pick::Folder);
    (card, Action::ChooseGameFolder { name: name.to_owned() })
}

pub(super) async fn chosen_folder(host: &Host, name: String, folder: PathBuf) -> Result<Value, String> {
    let host = host.clone();
    blocking(move || Ok(chosen_folder_now(&host, name, &folder))).await.map_err(plain)?
}

fn chosen_folder_now(host: &Host, name: String, folder: &Path) -> Result<Value, String> {
    host.privacy.hide(folder);
    let titles = installed_titles();
    let game = match containing_title(&titles, folder) {
        // Someone who picks the folder with the program in it means the game
        // around it.
        Some(title) => title.into(),
        None => {
            let (own, holding) = off_limits(&host.ctx);
            if !could_be_a_game(folder, &own, &holding, &titles) {
                return Err("That's a folder for other things or for several games. Ask the player to pick the game's own folder.".into());
            }
            FoundGame { name, folder: folder.to_owned(), store: GameStore::Manual, store_ids: StoreIds::default() }
        }
    };
    if probe_game(&game.folder).programs.is_empty() {
        return Err("Firefellow found no program in that folder. Ask the player to pick the folder with the game's .exe in it.".into());
    }
    Ok(introduce(host, game))
}

/// Folders no game is in, and folders a game can be inside but never is
/// itself.
fn off_limits(ctx: &AppCtx) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let own = [Some(ctx.paths.root.clone()), var("SystemRoot")];
    let holding = [
        dirs::home_dir(),
        dirs::document_dir(),
        dirs::desktop_dir(),
        dirs::download_dir(),
        dirs::data_dir(),
        dirs::data_local_dir(),
        var("ProgramFiles"),
        var("ProgramFiles(x86)"),
        var("ProgramData"),
    ];
    (own.into_iter().flatten().collect(), holding.into_iter().flatten().collect())
}

fn could_be_a_game(folder: &Path, own: &[PathBuf], holding: &[PathBuf], titles: &[InstalledTitle]) -> bool {
    let Ok(folder) = folder.canonicalize() else { return false };
    if !folder.is_dir() || folder.parent().is_none() {
        return false;
    }
    let real = |paths: &[PathBuf]| -> Vec<PathBuf> { paths.iter().filter_map(|path| path.canonicalize().ok()).collect() };
    let (own, holding) = (real(own), real(holding));
    let titles = titles.iter().filter_map(|title| title.path.canonicalize().ok());
    !own.iter().any(|path| folder.starts_with(path) || path.starts_with(&folder))
        && !holding.iter().cloned().chain(titles).any(|path| path.starts_with(&folder))
}

pub(super) async fn look_in_game_folder(host: &Host, handle: String, folder: String) -> Result<Value, String> {
    let game = game_for(host, &handle)?;
    blocking(move || Ok(look_in(&handle, &game, &folder))).await.map_err(plain)?
}

fn look_in(handle: &str, game: &FoundGame, folder: &str) -> Result<Value, String> {
    let listing = list_folder(&game.folder, folder).map_err(|problem| problem.to_string())?;
    let top = matches!(folder.trim(), "" | "." | "/" | "\\");
    let entries = listing.entries.iter().filter_map(|entry| serde_json::to_value(entry).ok());
    let (entries, cut) = fit(entries, LIST_BYTES);
    let mut view = json!({
        "game": handle,
        "folder": if top { "the game folder" } else { folder.trim() },
        "entries": entries,
        "more": listing.more + cut,
    });
    if top {
        view["findings"] = json!(probe_game(&game.folder));
    }
    Ok(view)
}

// ---- looking inside a mod --------------------------------------------------

pub(super) fn ask_for_mod(why: &str) -> (Card, Action) {
    let mut card = Card::new("Choose a mod to look at", "Choose a file…");
    card.why = Some(why.trim().to_owned()).filter(|why| !why.is_empty());
    card.pick = Some(Pick::Archive);
    (card, Action::ChooseModFile)
}

pub(super) fn chosen_mod(host: &Host, archive: PathBuf) -> Result<Value, String> {
    let readable = archive.extension().is_some_and(|kind| ["zip", "7z", "rar"].iter().any(|known| kind.eq_ignore_ascii_case(known)));
    if !readable || !archive.is_file() {
        return Err("Firefellow can only look inside zip, 7z and rar files. Ask the player to pick the mod's download.".into());
    }
    let name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if let Some(folder) = archive.parent() {
        host.privacy.hide(folder);
    }
    let handle = lock(&host.handles).add_mod(PickedMod { name: name.clone(), archive });
    Ok(json!({ "mod": handle, "name": name }))
}

/// The mod's name and where its files are, unpacked on first use. The copy is
/// Hearth's own and temporary: nothing is installed.
fn unpacked(host: &Host, handle: &str) -> Result<(String, PathBuf), String> {
    let picked = lock(&host.handles).picked(handle).cloned();
    let picked = picked.ok_or_else(|| "No mod has that handle. Get one from choose_mod_file.".to_owned())?;
    let folder = host.samples.join(handle);
    if folder.is_dir() {
        return Ok((picked.name, folder));
    }
    if !picked.archive.is_file() {
        return Err(format!("{} isn't where it was. Ask the player to pick it again.", picked.name));
    }
    std::fs::create_dir_all(&host.samples).map_err(plain)?;
    let cancel = ExtractCancel::new(&host.ctx.extraction_cancelled, Some(&host.cancelled));
    match extract_with_limits_and_cancel(&picked.archive, &folder, noop_sink(), cancel, SAMPLE) {
        Ok(_) => Ok((picked.name, folder)),
        Err(InstallError::ArchiveExpandedLimit { .. } | InstallError::ArchiveEntryLimit { .. }) => {
            Err(format!("{} is too big to look into. Ask the player for a smaller mod for this game.", picked.name))
        }
        Err(error) => Err(plain(error)),
    }
}

pub(super) async fn look_in_mod_file(host: &Host, handle: String) -> Result<Value, String> {
    let host = host.clone();
    blocking(move || {
        Ok(unpacked(&host, &handle).and_then(|(name, folder)| {
            let sample = inspect_mod(&folder).map_err(plain)?;
            Ok(mod_view(&handle, &name, &sample))
        }))
    })
    .await
    .map_err(plain)?
}

fn mod_view(handle: &str, name: &str, sample: &ModSample) -> Value {
    let paths = sample.files.iter().take(FILES).map(|file| Value::from(file.path.as_str()));
    let (files, _) = fit(paths, LIST_BYTES);
    let mut top_folders = sample.top_names();
    top_folders.truncate(30);
    json!({
        "mod": handle,
        "name": name,
        "more": sample.files.len() - files.len(),
        "files": files,
        "text_files": sample.text_files().take(20).map(|file| &file.path).collect::<Vec<_>>(),
        "findings": {
            "top_level": top_folders,
            "needs_loader": sample.needs.iter().map(|framework| framework.details().0).collect::<Vec<_>>(),
            "is_mod_loader": sample.loader,
            "has_programs": sample.programs().next().is_some(),
            "has_installer": sample.has_installer,
        },
    })
}

pub(super) async fn read_mod_text(host: &Host, handle: String, file: String) -> Result<Value, String> {
    let host = host.clone();
    blocking(move || {
        Ok(unpacked(&host, &handle).and_then(|(_, folder)| {
            let (text, cut) = hearth_install::read_mod_text(&folder, &file, TEXT_BYTES).map_err(plain)?;
            Ok(json!({ "file": file, "text": host.privacy.text(&text), "cut": cut }))
        }))
    })
    .await
    .map_err(plain)?
}

// ---- suggesting a setup ----------------------------------------------------

/// A setup that passed every check, as the player saw it on the card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Proposal {
    game: CustomGame,
    layout: ModLayout,
}

/// What the card says besides the setup itself.
struct Checked {
    findings: GameFindings,
    /// How the setup went on a real mod.
    tried: Option<Tried>,
    /// It takes the place of an earlier setup, whose mods need installing
    /// again before they follow this one.
    replaces: Option<usize>,
}

struct Tried {
    summary: String,
    program: Option<String>,
}

pub(super) async fn propose(host: &Host, input: Value) -> Result<(Card, Action), String> {
    let text = |key: &str| input[key].as_str().map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
    let (handle, why, sample) = (text("game").unwrap_or_default(), text("why"), text("mod"));
    let game = game_for(host, &handle)?;
    let request: SetupRequest = serde_json::from_value(input).map_err(|_| "The input doesn't describe a setup.".to_owned())?;
    let worker = host.clone();
    let (mut proposal, checked) =
        blocking(move || Ok(check(&worker, &game, request, sample))).await.map_err(plain)??;
    find_page(host, &mut proposal.game.def).await?;
    Ok((card(&proposal, &checked, why), Action::SaveSetup(Box::new(proposal))))
}

/// Tries everything that can be known without the player: whether the setup
/// fits the game's files, and whether a real mod ends up in the right place.
fn check(host: &Host, game: &FoundGame, mut request: SetupRequest, sample: Option<String>) -> Result<(Proposal, Checked), String> {
    let ctx = &host.ctx;
    let known = ctx.games();
    if let Some(built_in) = known.iter().find(|def| !is_custom(&def.id) && verify_install(def, &game.folder)) {
        return Err(SetupProblem::AlreadySupported(built_in.name.clone()).to_string());
    }
    let earlier = custom_games::load(&ctx.store()).into_iter().find(|earlier| is_same_setup(earlier, game, &request.name));
    if let Some(earlier) = &earlier {
        // Changing where mods go says nothing about the game's page.
        request.nexus_domain = request.nexus_domain.or_else(|| Some(earlier.def.nexus_domain.clone()));
    }
    let findings = probe_game(&game.folder);
    let replaces = earlier.as_ref().map(|earlier| &earlier.def.id);
    let def = custom_game(&request, &game.folder, &findings, game.store_ids.clone(), &known, replaces).map_err(|problem| problem.to_string())?;
    let installs = ctx.store().installs().map_err(plain)?;
    if let Some(problem) = folder_conflict(&def, &game.folder, &installs, &known) {
        return Err(problem);
    }
    #[cfg(target_os = "linux")]
    hearth_games::require_proton(&def, &game.folder).map_err(plain)?;

    let newest = || lock(&host.handles).newest_mod();
    let tried = match sample.clone().or_else(newest) {
        Some(handle) => {
            let (name, folder) = unpacked(host, &handle)?;
            match try_out(&def, request.layout, &name, &folder) {
                // The model didn't ask for this one, and a loader proves
                // nothing about where mods go.
                Err(NotFit::Loader(_)) if sample.is_none() => None,
                outcome => Some(outcome.map_err(|problem| problem.to_string())?),
            }
        }
        None => None,
    };
    let replaces = match &earlier {
        Some(earlier) if earlier.def.install_rules != def.install_rules => Some(ctx.store().mods_for_game(&def.id).map_err(plain)?.len()),
        Some(_) => Some(0),
        None => None,
    };
    let game = CustomGame { def, folder: game.folder.clone(), store: game.store };
    Ok((Proposal { game, layout: request.layout }, Checked { findings, tried, replaces }))
}

/// Why a setup and a mod don't go together. The text is for the model.
#[derive(Debug, PartialEq, thiserror::Error)]
enum NotFit {
    #[error("That mod is {0}, a mod loader. It doesn't show where normal mods go. Ask the player for one of the game's mods.")]
    Loader(&'static str),
    #[error("{0} is made for {1}, but this setup doesn't use {1}. Pick the layout for {1}.")]
    OtherLoader(String, &'static str),
    #[error("With this setup, nothing in {0} ends up where {1} looks for mods. Pick another layout, or try another mod.")]
    NoMod(String, &'static str),
    #[error("With this setup, Firefellow can't tell where the files in {0} go. It has: {1}. Pick a layout that fits those.")]
    NoPlace(String, String),
    #[error("{0} has its {1} next to its other files. The next mod would replace that, so this game needs a folder for each mod. Firefellow can't set that up yet. Tell the player.")]
    NeedsOwnFolder(String, String),
    #[error("Firefellow couldn't try the setup on {0}. {1}")]
    Failed(String, String),
}

/// Files many mods bring under the same name to describe themselves.
const DESCRIPTIONS: [&str; 11] = [
    "manifest.json", "mod.json", "modinfo.json", "info.json", "meta.json", "about.xml", "mod.xml", "modinfo.xml", "mod.info",
    "mod.toml", "mod.yaml",
];

/// Works out where the mod's files would go, without installing it.
fn try_out(def: &GameDef, layout: ModLayout, name: &str, folder: &Path) -> Result<Tried, NotFit> {
    let failed = |error: InstallError| NotFit::Failed(name.to_owned(), plain(error));
    let sample = inspect_mod(folder).map_err(failed)?;
    if let Some(loader) = sample.loader {
        return Err(NotFit::Loader(loader));
    }
    let wanted = layout.framework();
    if let Some(needed) = sample.needs.first()
        && !wanted.is_some_and(|wanted| sample.needs.contains(&wanted))
    {
        return Err(NotFit::OtherLoader(name.to_owned(), needed.details().0));
    }
    let plan = match analyze(folder, def).map_err(failed)? {
        Analysis::Simple { plan } => plan,
        Analysis::Fomod { .. } => {
            return Ok(Tried { summary: format!("{name}, which has its own installer"), program: None });
        }
        Analysis::NeedsManual { .. } => {
            return Err(NotFit::NoPlace(name.to_owned(), sample.top_names().into_iter().take(8).collect::<Vec<_>>().join(", ")));
        }
    };
    let expected = match layout {
        ModLayout::BepInEx | ModLayout::MelonLoader => Some(("dll", wanted.map_or("the mod loader", |wanted| wanted.details().0))),
        ModLayout::UnrealPak => Some(("pak", "the game")),
        ModLayout::ModsFolder | ModLayout::GameFolders => None,
    };
    let placed: Vec<&str> = plan.files.iter().map(|file| file.dst.as_str()).collect();
    let is = |path: &str, kind: &str| Path::new(path).extension().is_some_and(|extension| extension.eq_ignore_ascii_case(kind));
    let example = match expected {
        Some((kind, reader)) => placed.iter().find(|path| is(path, kind)).ok_or_else(|| NotFit::NoMod(name.to_owned(), reader))?,
        None => placed.first().ok_or_else(|| NotFit::NoMod(name.to_owned(), "the game"))?,
    };
    if layout == ModLayout::ModsFolder
        && let Some(file) = placed.iter().find_map(|path| {
            let file = path.strip_prefix(def.mod_dir.as_str())?.strip_prefix('/')?;
            DESCRIPTIONS.iter().any(|known| file.eq_ignore_ascii_case(known)).then(|| file.to_owned())
        })
    {
        return Err(NotFit::NeedsOwnFolder(name.to_owned(), file));
    }
    let files = match placed.len() {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    Ok(Tried { summary: format!("{name}: {files}, such as {example}"), program: sample.programs().next().map(|file| file.path.clone()) })
}

/// Links downloads to the game when its page on Nexus Mods can be found. The
/// player didn't ask for this lookup, so it follows the same switch as the
/// other automatic ones.
async fn find_page(host: &Host, def: &mut GameDef) -> Result<(), String> {
    let ctx = &host.ctx;
    let allowed = crate::mod_updates::automatic(&ctx.store());
    let client = ctx.app.state::<crate::nexus::NexusState>().client().ok().filter(|_| allowed).map(|client| client.background());
    let page = custom_games::find_page(client, &def.name, &def.nexus_domain).await.map_err(plain)?;
    let taken = ctx.games().iter().any(|other| other.id != def.id && other.nexus_domain == page);
    if !taken {
        def.nexus_domain = page;
    }
    Ok(())
}

/// Where a game's setup puts mods, in words.
pub(super) fn mods_go_in(def: &GameDef) -> String {
    if !def.mod_dir.is_empty() {
        return def.mod_dir.clone();
    }
    def.install_rules.rules.iter().filter_map(|rule| rule.matcher.name()).collect::<Vec<_>>().join(", ")
}

fn card(proposal: &Proposal, checked: &Checked, why: Option<String>) -> Card {
    let CustomGame { def, folder, .. } = &proposal.game;
    let title = match checked.replaces {
        Some(_) => format!("Change the setup for {}?", def.name),
        None => format!("Set up {}?", def.name),
    };
    let mut card = Card::new(title, "Save this setup")
        .detail("Game folder", folder.display().to_string())
        .detail("Program", &def.executable)
        .detail("Mods go in", mods_go_in(def));
    if let Some((loader, ..)) = proposal.layout.framework().map(|framework| framework.details()) {
        let state = if checked.findings.has_loader(loader) { "already installed" } else { "you still need to install it" };
        card = card.detail("Mod loader", format!("{loader}, {state}"));
    }
    if let Some(tried) = &checked.tried {
        card = card.detail("Tried with", &tried.summary);
    }
    if !def.nexus_domain.is_empty() {
        card = card.detail("Nexus Mods", format!("nexusmods.com/games/{}", def.nexus_domain));
    }
    card.why = why;

    let mut warnings = Vec::new();
    if !checked.findings.anti_cheat.is_empty() {
        warnings.push(format!("This game uses {}. Playing online with mods can get you banned.", checked.findings.anti_cheat.join(" and ")));
    }
    match &checked.tried {
        None => warnings.push("Firefellow hasn't tried this with a real mod, so check that the first one you install works.".into()),
        Some(Tried { program: Some(program), .. }) => {
            warnings.push(format!("The mod Firefellow looked at also has a program in it, {program}. Firefellow never runs those."));
        }
        Some(_) => {}
    }
    match checked.replaces {
        Some(1) => warnings.push("You have a mod from the earlier setup. Reinstall it to use this one.".into()),
        Some(mods) if mods > 1 => warnings.push(format!("You have {mods} mods from the earlier setup. Reinstall them to use this one.")),
        _ => {}
    }
    card.warning = (!warnings.is_empty()).then(|| warnings.join(" "));
    card
}

// ---- after a yes -----------------------------------------------------------

pub(super) async fn save(host: &Host, proposal: Proposal) -> Result<(Value, Item), String> {
    let host = host.clone();
    blocking(move || Ok(save_now(&host.ctx, proposal))).await.map_err(plain)?
}

fn save_now(ctx: &AppCtx, proposal: Proposal) -> Result<(Value, Item), String> {
    let Proposal { game, layout } = proposal;
    if !verify_install(&game.def, &game.folder) {
        return Err(format!("{} isn't in the game folder any more, so nothing was saved. Look at the folder again.", game.def.executable));
    }
    let installs = ctx.store().installs().map_err(plain)?;
    if let Some(problem) = folder_conflict(&game.def, &game.folder, &installs, &ctx.games()) {
        return Err(problem);
    }
    let earlier_mods = ctx.store().mods_for_game(&game.def.id).map_err(plain)?.len();
    let mut result = json!({ "saved": true, "game": game.def.name, "mods_go_in": mods_go_in(&game.def) });
    if let Some((loader, _, guide)) = layout.framework().map(|framework| framework.details())
        && !probe_game(&game.folder).has_loader(loader)
    {
        result["loader_missing"] = json!({ "name": loader, "guide": guide });
    }
    if earlier_mods > 0 {
        result["mods_from_earlier_setup"] = json!(earlier_mods);
    }
    let shown = Item::Game { id: game.def.id.to_string(), name: game.def.name.clone(), path: game.folder.display().to_string() };
    tracing::info!(game = %game.def.id, ?layout, "saved a game setup from Ask Hearth");
    custom_games::add(ctx, game).map_err(plain)?;
    ctx.emit("state-changed", crate::games::build_state(ctx).ok());
    Ok((result, shown))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn folder(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        for (file, content) in files {
            let path = temp.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        temp
    }

    const UNITY: &[(&str, &[u8])] = &[("Quest.exe", b"MZ"), ("Quest_Data/globalgamemanagers", b"")];
    const UNREAL: &[(&str, &[u8])] = &[("Quest.exe", b"MZ"), ("Quest/Content/Paks/base.pak", b"")];
    const PLAIN: &[(&str, &[u8])] = &[("Quest.exe", b"MZ"), ("Data/base.bin", b"")];

    fn request(layout: ModLayout, mods_folder: Option<&str>, folders: &[&str]) -> SetupRequest {
        SetupRequest {
            name: "Example Quest".into(),
            program: "Quest.exe".into(),
            layout,
            mods_folder: mods_folder.map(Into::into),
            folders: folders.iter().map(|folder| (*folder).into()).collect(),
            nexus_domain: None,
        }
    }

    fn set_up(game: &Path, request: &SetupRequest) -> Proposal {
        let def = custom_game(request, game, &probe_game(game), StoreIds::default(), &[], None).unwrap();
        Proposal { game: CustomGame { def, folder: game.to_owned(), store: GameStore::Steam }, layout: request.layout }
    }

    fn try_on(game: &[(&str, &[u8])], request: &SetupRequest, files: &[(&str, &[u8])]) -> Result<String, NotFit> {
        let game = folder(game);
        let proposal = set_up(game.path(), request);
        try_out(&proposal.game.def, request.layout, "Lanterns.zip", folder(files).path()).map(|tried| tried.summary)
    }

    #[test]
    fn a_setup_is_tried_on_the_mod_before_anyone_sees_it() {
        let bepinex = request(ModLayout::BepInEx, None, &[]);
        assert_eq!(
            try_on(UNITY, &bepinex, &[("Lanterns.dll", b"\0BepInEx\0"), ("README.txt", b"")]).unwrap(),
            "Lanterns.zip: 1 file, such as BepInEx/plugins/Lanterns.dll"
        );
        assert_eq!(try_on(UNITY, &bepinex, &[("Lanterns.dll", b"\0MelonLoader\0")]).unwrap_err(), NotFit::OtherLoader("Lanterns.zip".into(), "MelonLoader"));
        assert_eq!(try_on(UNITY, &bepinex, &[("BepInEx/core/BepInEx.dll", b"")]).unwrap_err(), NotFit::Loader("BepInEx"));
        assert_eq!(try_on(UNITY, &bepinex, &[("lamp.png", b"")]).unwrap_err(), NotFit::NoMod("Lanterns.zip".into(), "BepInEx"));

        // The mod itself says it needs a loader, whatever the model thinks.
        let folder = request(ModLayout::ModsFolder, Some("Mods"), &[]);
        assert_eq!(try_on(PLAIN, &folder, &[("Lanterns.dll", b"\0BepInEx\0")]).unwrap_err(), NotFit::OtherLoader("Lanterns.zip".into(), "BepInEx"));
        assert_eq!(
            try_on(PLAIN, &folder, &[("Lanterns/lamp.xml", b""), ("Lanterns/lamp.png", b"")]).unwrap(),
            "Lanterns.zip: 2 files, such as Mods/Lanterns/lamp.png"
        );

        let paks = request(ModLayout::UnrealPak, Some("Quest/Content/Paks/~mods"), &[]);
        assert!(try_on(UNREAL, &paks, &[("Lanterns_P.pak", b"")]).unwrap().contains("Quest/Content/Paks/~mods/Lanterns_P.pak"));
        assert_eq!(try_on(UNREAL, &paks, &[("Binaries/Win64/dsound.dll", b"")]).unwrap_err(), NotFit::NoMod("Lanterns.zip".into(), "the game"));

        let folders = request(ModLayout::GameFolders, None, &["Data"]);
        assert!(try_on(PLAIN, &folders, &[("Data/lamp.bin", b"")]).is_ok());
        let NotFit::NoPlace(_, files) = try_on(PLAIN, &folders, &[("Textures/lamp.dds", b"")]).unwrap_err() else { panic!() };
        assert_eq!(files, "Textures/");
    }

    #[test]
    fn mods_that_would_replace_each_other_are_noticed() {
        let mods = request(ModLayout::ModsFolder, Some("Mods"), &[]);
        assert_eq!(
            try_on(PLAIN, &mods, &[("manifest.json", b"{}"), ("Lanterns.bin", b"")]).unwrap_err(),
            NotFit::NeedsOwnFolder("Lanterns.zip".into(), "manifest.json".into())
        );
        assert!(try_on(PLAIN, &mods, &[("Lanterns/manifest.json", b"{}"), ("Lanterns/Lanterns.bin", b"")]).is_ok());
    }

    #[test]
    fn a_mod_with_its_own_installer_counts_as_tried() {
        let config = br#"<config xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><moduleName>Lanterns</moduleName><requiredInstallFiles><file source="lamp.bin" destination="lamp.bin"/></requiredInstallFiles></config>"#;
        let mods = request(ModLayout::ModsFolder, Some("Mods"), &[]);
        let summary = try_on(PLAIN, &mods, &[("fomod/ModuleConfig.xml", config), ("lamp.bin", b"")]).unwrap();
        assert_eq!(summary, "Lanterns.zip, which has its own installer");
    }

    fn rows(card: &Card) -> Vec<(&str, &str)> {
        card.details.iter().map(|row| (row.label.as_str(), row.value.as_str())).collect()
    }

    #[test]
    fn the_card_says_what_hearth_found_out_itself() {
        let game = folder(UNITY);
        let mut proposal = set_up(game.path(), &request(ModLayout::BepInEx, None, &[]));
        proposal.game.def.nexus_domain = "examplequest".into();
        proposal.game.folder = "D:/Games/Example Quest".into();
        let tried = Tried { summary: "Lanterns.zip: 1 file, such as BepInEx/plugins/Lanterns.dll".into(), program: None };
        let mut checked = Checked { findings: probe_game(game.path()), tried: Some(tried), replaces: None };
        let shown = card(&proposal, &checked, Some("It runs on Unity.".into()));
        assert_eq!((shown.title.as_str(), shown.button.as_str(), shown.warning.as_deref()), ("Set up Example Quest?", "Save this setup", None));
        assert_eq!(
            rows(&shown),
            [
                ("Game folder", "D:/Games/Example Quest"),
                ("Program", "Quest.exe"),
                ("Mods go in", "BepInEx/plugins"),
                ("Mod loader", "BepInEx, you still need to install it"),
                ("Tried with", "Lanterns.zip: 1 file, such as BepInEx/plugins/Lanterns.dll"),
                ("Nexus Mods", "nexusmods.com/games/examplequest"),
            ]
        );
        assert_eq!(shown.why.as_deref(), Some("It runs on Unity."));

        checked.findings.mod_loaders = vec!["BepInEx 5".into()];
        checked.findings.anti_cheat = vec!["Easy Anti-Cheat".into()];
        checked.tried = None;
        checked.replaces = Some(3);
        let shown = card(&proposal, &checked, None);
        assert_eq!(shown.title, "Change the setup for Example Quest?");
        assert!(rows(&shown).contains(&("Mod loader", "BepInEx, already installed")));
        let warning = shown.warning.unwrap();
        for part in ["Easy Anti-Cheat", "can get you banned", "hasn't tried this", "3 mods from the earlier setup"] {
            assert!(warning.contains(part), "{warning}");
        }
    }

    #[test]
    fn the_folders_mods_go_in_are_named() {
        let game = folder(&[("Quest.exe", b"MZ"), ("Data/a", b""), ("Paks/b", b"")]);
        let several = set_up(game.path(), &request(ModLayout::GameFolders, None, &["Data", "Paks"]));
        assert_eq!(mods_go_in(&several.game.def), "Data, Paks");
        let one = set_up(game.path(), &request(ModLayout::ModsFolder, Some("Data/Mods"), &[]));
        assert_eq!(mods_go_in(&one.game.def), "Data/Mods");
    }

    #[test]
    fn a_proposal_is_saved_exactly() {
        let game = folder(UNREAL);
        let action = Action::SaveSetup(Box::new(set_up(game.path(), &request(ModLayout::UnrealPak, Some("Quest/Content/Paks/~mods"), &[]))));
        assert_eq!(serde_json::from_str::<Action>(&serde_json::to_string(&action).unwrap()).unwrap(), action);
    }

    fn found(name: &str, folder: &Path) -> FoundGame {
        FoundGame { name: name.into(), folder: folder.into(), store: GameStore::Steam, store_ids: StoreIds::default() }
    }

    #[test]
    fn handles_stand_for_folders_the_model_never_sees() {
        let (one, two) = (folder(PLAIN), folder(PLAIN));
        let mut handles = Handles::default();
        assert_eq!(handles.add_game(found("One", one.path())), "game-1");
        assert_eq!(handles.add_game(found("Two", two.path())), "game-2");
        assert_eq!(handles.add_game(found("One again", one.path())), "game-1");
        assert_eq!(handles.game("game-2").unwrap().name, "Two");
        for wrong in ["game-0", "game-3", "game-", "game--1", "mod-1", "D:/Games", ""] {
            assert!(handles.game(wrong).is_none(), "{wrong}");
        }
        assert_eq!(handles.newest_mod(), None);
        let picked = PickedMod { name: "Lanterns.zip".into(), archive: "D:/Downloads/Lanterns.zip".into() };
        assert_eq!((handles.add_mod(picked.clone()), handles.add_mod(picked)), ("mod-1".into(), "mod-1".into()));
        assert_eq!(handles.newest_mod().as_deref(), Some("mod-1"));
        assert!(handles.folders().any(|folder| folder == Path::new("D:/Downloads")));
    }

    #[test]
    fn support_says_what_to_do_with_a_game() {
        let game = folder(PLAIN);
        let known = hearth_games::builtin_games();
        let here = found("Example Quest", game.path());
        assert_eq!(support(&here, &known, &[]), "none");
        assert_eq!(support(&found(&known[0].name, game.path()), &known, &[]), "built_in");
        // Under another name, but with a supported game's files.
        let program = folder(&[(known[0].executable.as_str(), b"MZ")]);
        for file in &known[0].required_files {
            let path = program.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"").unwrap();
        }
        assert_eq!(support(&found("Something else", program.path()), &known, &[]), "built_in");
        let set_up = [set_up(game.path(), &request(ModLayout::ModsFolder, Some("Mods"), &[])).game];
        assert_eq!(support(&here, &known, &set_up), "experimental");
        assert_eq!(support(&found("Another name", game.path()), &known, &set_up), "experimental");
        assert_eq!(supported_names(&known, &known[0].name)[0], known[0].name);
        assert!(supported_names(&known, "Example Quest").is_empty());
    }

    #[test]
    fn a_whole_drive_or_a_personal_folder_is_not_a_game() {
        let home = folder(&[("Desktop/Quest/Quest.exe", b"MZ"), ("Hearth/mods/a", b""), ("Library/One/One.exe", b"MZ"), ("Library/Two/Two.exe", b"MZ")]);
        let at = |path: &str| home.path().join(path);
        let own = [at("Hearth")];
        let holding = [home.path().to_owned(), at("Desktop")];
        let one = InstalledTitle { name: "One".into(), path: at("Library/One"), store: GameStore::Steam, store_ids: StoreIds::default() };
        let fine = |path: &Path| could_be_a_game(path, &own, &holding, std::slice::from_ref(&one));
        assert!(fine(&at("Desktop/Quest")));
        assert!(fine(&at("Library/Two")));
        for wrong in [home.path().to_owned(), at("Desktop"), at("Hearth"), at("Hearth/mods"), at("Library"), at("missing"), at("Desktop/Quest/Quest.exe")] {
            assert!(!fine(&wrong), "{}", wrong.display());
        }
        assert!(!fine(home.path().ancestors().last().unwrap()));
    }

    #[test]
    fn looking_at_a_game_shows_names_and_findings() {
        let game = folder(UNITY);
        let game = found("Example Quest", game.path());
        let top = look_in("game-1", &game, "").unwrap();
        assert_eq!((&top["game"], &top["findings"]["programs"][0]["file"]), (&json!("game-1"), &json!("Quest.exe")));
        let inner = look_in("game-1", &game, "Quest_Data").unwrap();
        assert_eq!(inner["entries"][0]["name"], "globalgamemanagers");
        assert!(inner.get("findings").is_none());
        assert!(!top.to_string().contains(&game.folder.display().to_string()));
        assert!(look_in("game-1", &game, "../..").is_err());
    }

    #[test]
    fn a_mods_contents_are_listed_without_running_anything() {
        let files = folder(&[("Lanterns/Lanterns.dll", b"\0BepInEx\0"), ("README.txt", b"Put it in plugins."), ("tools/Patch.exe", b"MZ")]);
        let view = mod_view("mod-1", "Lanterns.zip", &inspect_mod(files.path()).unwrap());
        assert_eq!((view["files"].as_array().unwrap().len(), &view["more"]), (3, &json!(0)));
        assert_eq!(view["text_files"], json!(["README.txt"]));
        assert_eq!(view["findings"]["needs_loader"], json!(["BepInEx"]));
        assert_eq!((&view["findings"]["has_programs"], &view["findings"]["is_mod_loader"]), (&json!(true), &Value::Null));
    }
}
