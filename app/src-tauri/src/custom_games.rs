//! Games Hearth doesn't know, set up on this PC with Ask Hearth. They're kept
//! in the database and then work like the games Hearth ships.

use crate::ctx::{AppCtx, Ctx, blocking, lock};
use crate::dto::AppStateView;
use crate::error::{CmdError, CmdResult};
use hearth_core::store::{GameInstall, Store};
use hearth_core::{GameDef, GameId, GameStore, GameSupport, StoreIds};
use hearth_games::{DetectedInstall, is_custom, same_game};
use hearth_nexus::{NexusClient, NexusError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use tauri::{Manager, State};

const KEY: &str = "custom_games";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CustomGame {
    pub def: GameDef,
    /// Where the player's copy is. Hearth can't find a game by itself when
    /// the player had to point at its folder.
    pub folder: PathBuf,
    pub store: GameStore,
}

/// Saved setups stay JSON until they're used, so one that only a newer
/// Hearth understands isn't lost when an older one saves the list.
fn saved(store: &Store) -> CmdResult<Vec<Value>> {
    Ok(store.get_setting(KEY)?.unwrap_or_default())
}

fn has_id(value: &Value, id: &GameId) -> bool {
    value.pointer("/def/id").and_then(Value::as_str) == Some(id.as_str())
}

/// The games set up on this PC. One that can't be read is skipped.
pub(crate) fn load(store: &Store) -> Vec<CustomGame> {
    let values = saved(store).unwrap_or_else(|error| {
        tracing::warn!(%error, "couldn't read the games set up on this PC");
        Vec::new()
    });
    values
        .into_iter()
        .filter_map(|value| match serde_json::from_value::<CustomGame>(value) {
            // Nothing saved here may stand in for one of Hearth's own games.
            Ok(game) => is_custom(&game.def.id).then_some(game),
            Err(error) => {
                tracing::warn!(%error, "skipped a game setup this version of Hearth can't read");
                None
            }
        })
        .collect()
}

/// Hearth's own games, then the ones set up on this PC.
pub(crate) fn all_games(store: &Store) -> Vec<GameDef> {
    let mut games = hearth_games::supported_games();
    games.extend(load(store).into_iter().map(|game| game.def));
    games
}

fn save(store: &Store, game: &CustomGame) -> CmdResult<()> {
    let mut values = saved(store)?;
    let new = serde_json::to_value(game).map_err(hearth_core::Error::from)?;
    match values.iter_mut().find(|value| has_id(value, &game.def.id)) {
        Some(old) => *old = new,
        None => values.push(new),
    }
    Ok(store.set_setting(KEY, &values)?)
}

fn forget(store: &Store, id: &GameId) -> CmdResult<()> {
    let mut values = saved(store)?;
    values.retain(|value| !has_id(value, id));
    Ok(store.set_setting(KEY, &values)?)
}

/// Saves a setup the player approved, in place of an earlier one with the
/// same id. The game's folder isn't touched.
pub(crate) fn add(ctx: &AppCtx, game: CustomGame) -> CmdResult<()> {
    {
        let store = ctx.store();
        save(&store, &game)?;
        ctx.reload_games(&store);
        if store.get_setting::<GameId>("active_game")?.as_ref() == Some(&game.def.id) {
            crate::assistant::expire_approvals(&store)?;
        }
    }
    let mut detected = lock(&ctx.detected);
    detected.retain(|install| install.game != game.def.id || !same_folder(&install.path, &game.folder));
    detected.push(DetectedInstall { game: game.def.id, path: game.folder, store: game.store });
    Ok(())
}

/// Every installed game Hearth can find, and the folders players pointed at.
pub(crate) fn detect(ctx: &AppCtx) -> Vec<DetectedInstall> {
    let mut found = hearth_games::detect_installs(&ctx.games());
    let chosen = load(&ctx.store());
    add_chosen_folders(&mut found, chosen);
    found
}

fn add_chosen_folders(found: &mut Vec<DetectedInstall>, chosen: Vec<CustomGame>) {
    for game in chosen {
        let known = found.iter().any(|install| install.game == game.def.id && same_folder(&install.path, &game.folder));
        if !known && hearth_games::verify_install(&game.def, &game.folder) {
            found.push(DetectedInstall { game: game.def.id, path: game.folder, store: game.store });
        }
    }
}

pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// One folder is the other, or is inside it.
fn overlaps(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a.starts_with(&b) || b.starts_with(&a))
}

/// Custom layouts need exclusive trees. Community games can have identical
/// executables and mod paths, so they also need exclusive installation roots.
pub(crate) fn folder_conflict(def: &GameDef, folder: &Path, installs: &[GameInstall], games: &[GameDef]) -> Option<String> {
    let other = installs.iter().find(|install| {
        if install.game == def.id {
            return false;
        }
        if is_custom(&install.game) || is_custom(&def.id) {
            return overlaps(&install.path, folder);
        }
        let community = def.support == GameSupport::Community
            || games.iter().any(|g| g.id == install.game && g.support == GameSupport::Community);
        community && same_folder(&install.path, folder)
    })?;
    let name = games.iter().find(|game| game.id == other.game).map_or(other.game.as_str(), |game| &game.name);
    Some(if is_custom(&other.game) {
        format!(
            "{name} is already in this folder with an experimental setup. Remove its mods on its Mods page and then the game on the Games page. After that you can add {} here.",
            def.name
        )
    } else {
        format!("Firefellow already looks after {name} in this folder, so {} can't be added there too.", def.name)
    })
}

// ---- Nexus Mods pages ----------------------------------------------------

/// The address of the game's page on Nexus Mods, so its download links find
/// the game. Nearly every address is the game's name written together, so
/// that one is looked up when none was suggested. Without an answer from
/// Nexus Mods, a suggested address is kept as it is.
pub(crate) async fn find_page(client: Option<NexusClient>, name: &str, suggested: &str) -> CmdResult<String> {
    let address = if suggested.is_empty() { name_as_address(name) } else { Some(suggested.to_owned()) };
    let (Some(client), Some(address)) = (client, address) else {
        return Ok(suggested.to_owned());
    };
    match client.game(&address).await {
        Ok(page) if !suggested.is_empty() || same_name(name, &page.name) => Ok(address),
        Err(NexusError::NotFound(_)) if !suggested.is_empty() => Err(CmdError::user(format!(
            "Nexus Mods has no page for a game at nexusmods.com/games/{address}. Leave nexus_domain out."
        ))),
        Ok(_) | Err(_) => Ok(suggested.to_owned()),
    }
}

fn name_as_address(name: &str) -> Option<String> {
    let letters: String = name.chars().filter(|character| character.is_alphanumeric()).collect();
    (!letters.is_empty() && letters.is_ascii()).then(|| letters.to_ascii_lowercase())
}

fn same_name(a: &str, b: &str) -> bool {
    name_as_address(a).is_some_and(|a| name_as_address(b) == Some(a))
}

/// A download link says which Nexus Mods page its game has. When that's the
/// page of a game set up here before Hearth knew its page, remembers it.
pub(crate) async fn claim_page(ctx: &Ctx, domain: &str) -> CmdResult<Option<GameDef>> {
    let waiting: Vec<CustomGame> = load(&ctx.store()).into_iter().filter(|game| game.def.nexus_domain.is_empty()).collect();
    if waiting.is_empty() {
        return Ok(None);
    }
    let client = ctx.app.state::<crate::nexus::NexusState>().client()?;
    let page = match client.game(domain).await {
        Ok(page) => page,
        Err(NexusError::NotFound(_)) => return Ok(None),
        Err(error) => return Err(crate::nexus::map_nexus(ctx, error)),
    };
    let Some(mut game) = waiting.into_iter().find(|game| same_game(&game.def, &page.name, &StoreIds::default())) else {
        return Ok(None);
    };
    game.def.nexus_domain = domain.to_ascii_lowercase();
    {
        let store = ctx.store();
        save(&store, &game)?;
        ctx.reload_games(&store);
    }
    tracing::info!(domain, game = %game.def.id, "found the Nexus Mods page of a game set up on this PC");
    ctx.emit("state-changed", crate::games::build_state(ctx).ok());
    Ok(Some(game.def))
}

// ---- removing ------------------------------------------------------------

/// Forgets a game set up on this PC. Nothing in the game's folder changes.
#[tauri::command]
pub async fn remove_custom_game(ctx: State<'_, Ctx>, game: String) -> CmdResult<AppStateView> {
    // No deploy may be writing into the game while Hearth forgets it.
    let _guard = ctx.deploy_lock.lock().await;
    let ctx = ctx.inner().clone();
    blocking(move || remove(&ctx, &GameId::new(game))).await
}

fn remove(ctx: &Ctx, id: &GameId) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    if !is_custom(id) {
        return Err(CmdError::user("Firefellow supports this game itself, so it stays in the list."));
    }
    let def = ctx.game_def(id)?;
    ctx.app.state::<crate::collections::Collections>().allow_profile_change(id)?;
    if !ctx.store().mods_for_game(id)?.is_empty() {
        return Err(CmdError::user(format!(
            "{} still has mods in Firefellow. Remove them on its Mods page first, then remove the game.",
            def.name
        )));
    }
    if !crate::deploy::release(&ctx.paths, id)? {
        return Err(CmdError::user(format!(
            "Some mod files are still in {}'s folder. Open the game in Firefellow, choose \"Remove all mods from game folder\" in Settings, then remove the game.",
            def.name
        )));
    }
    let was_active = {
        let store = ctx.store();
        let was_active = store.get_setting::<GameId>("active_game")?.as_ref() == Some(id);
        if was_active {
            crate::assistant::expire_approvals(&store)?;
        }
        store.remove_install(id)?;
        forget(&store, id)?;
        ctx.reload_games(&store);
        if was_active {
            crate::install::repair_active_game(&store);
        }
        was_active
    };
    lock(&ctx.detected).retain(|install| &install.game != id);
    crate::assistant::forget_chat(&ctx.paths, id);
    if was_active {
        lock(&ctx.conflicts).clear();
    }
    crate::games::build_state(ctx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_games::{ModLayout, SetupRequest, probe_game};
    use std::cell::RefCell;
    use tempfile::TempDir;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    thread_local! {
        // The games' folders. They go away with the test that made them.
        static FOLDERS: RefCell<Vec<TempDir>> = const { RefCell::new(Vec::new()) };
    }

    fn game(name: &str) -> CustomGame {
        let folder = tempfile::tempdir().unwrap();
        for file in ["Quest.exe", "Data/base.bin"] {
            let path = folder.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, []).unwrap();
        }
        let request = SetupRequest {
            name: name.into(),
            program: "Quest.exe".into(),
            layout: ModLayout::ModsFolder,
            mods_folder: Some("Mods".into()),
            folders: Vec::new(),
            nexus_domain: None,
        };
        let def = hearth_games::custom_game(&request, folder.path(), &probe_game(folder.path()), StoreIds::default(), &[], None).unwrap();
        let game = CustomGame { def, folder: folder.path().to_owned(), store: GameStore::Manual };
        FOLDERS.with_borrow_mut(|folders| folders.push(folder));
        game
    }

    #[test]
    fn a_saved_setup_joins_the_games_hearth_knows() {
        let store = Store::open_in_memory().unwrap();
        let built_in = hearth_games::supported_games().len();
        let mut quest = game("Example Quest");
        save(&store, &quest).unwrap();
        save(&store, &game("Lantern Keeper")).unwrap();
        assert_eq!(all_games(&store).len(), built_in + 2);

        // The same game again replaces its setup.
        quest.def.mod_dir = "Data/Mods".into();
        save(&store, &quest).unwrap();
        let games = load(&store);
        assert_eq!(games.iter().map(|game| game.def.name.as_str()).collect::<Vec<_>>(), ["Example Quest", "Lantern Keeper"]);
        assert_eq!(games[0], quest);

        forget(&store, &quest.def.id).unwrap();
        assert_eq!(load(&store).len(), 1);
    }

    #[test]
    fn a_setup_from_a_newer_hearth_is_skipped_but_kept() {
        let store = Store::open_in_memory().unwrap();
        let quest = game("Example Quest");
        let mut newer = serde_json::to_value(&quest).unwrap();
        newer["def"]["id"] = "custom-future".into();
        newer["def"]["install_rules"]["rules"][0]["matcher"] = serde_json::json!({ "SomethingNew": 1 });
        // Not one of the ids made here: it must not replace a built-in game.
        let mut stand_in = serde_json::to_value(&quest).unwrap();
        stand_in["def"]["id"] = "skyrimse".into();
        store.set_setting(KEY, &vec![newer.clone(), stand_in]).unwrap();
        assert!(load(&store).is_empty());
        save(&store, &quest).unwrap();
        assert_eq!(load(&store), [quest]);
        assert_eq!(saved(&store).unwrap()[0], newer);
    }

    #[test]
    fn folders_the_player_chose_are_found_once() {
        let quest = game("Example Quest");
        let mut gone = game("Lantern Keeper");
        gone.folder = quest.folder.join("missing");
        let mut found = Vec::new();
        add_chosen_folders(&mut found, vec![quest.clone(), gone.clone()]);
        add_chosen_folders(&mut found, vec![quest.clone(), gone]);
        assert_eq!(found, [DetectedInstall { game: quest.def.id, path: quest.folder, store: GameStore::Manual }]);
    }

    fn managed(game: &GameId, path: &Path) -> GameInstall {
        GameInstall { game: game.clone(), path: path.into(), store: GameStore::Manual, staging_dir: None, active_profile: None }
    }

    #[test]
    fn two_games_never_look_after_the_same_folder() {
        let quest = game("Example Quest");
        let mut built_in = hearth_games::supported_games().remove(0);
        built_in.name = "Lantern Keeper".into();
        let games = [quest.def.clone(), built_in.clone()];

        // Hearth learned to support a game that was set up here earlier.
        let set_up = [managed(&quest.def.id, &quest.folder)];
        let problem = folder_conflict(&built_in, &quest.folder, &set_up, &games).unwrap();
        assert!(problem.contains("Example Quest is already in this folder") && problem.contains("add Lantern Keeper here"), "{problem}");
        // Also when one of them uses a folder inside the other's.
        assert!(folder_conflict(&built_in, &quest.folder.join("Data"), &set_up, &games).is_some());

        let known = [managed(&built_in.id, &quest.folder)];
        let problem = folder_conflict(&quest.def, &quest.folder, &known, &games).unwrap();
        assert!(problem.contains("already looks after Lantern Keeper"), "{problem}");

        // The same game again, another folder, and two built-in games are fine.
        assert_eq!(folder_conflict(&quest.def, &quest.folder, &set_up, &games), None);
        let elsewhere = tempfile::tempdir().unwrap();
        assert_eq!(folder_conflict(&built_in, elsewhere.path(), &set_up, &games), None);
        let other = hearth_games::supported_games().remove(1);
        assert_eq!(folder_conflict(&other, &quest.folder, &known, &games), None);
    }

    #[test]
    fn community_games_cannot_share_a_manual_install() {
        let games = ["daemonxmachinatitanicscion", "runefactoryguardiansofazuma"]
            .map(|id| hearth_games::find_game(&GameId::new(id)).unwrap());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Game");
        let other = dir.path().join("Other");
        std::fs::create_dir_all(root.join("Content")).unwrap();
        std::fs::create_dir(&other).unwrap();
        for (owner, candidate) in [(&games[0], &games[1]), (&games[1], &games[0])] {
            let installs = [managed(&owner.id, &root)];
            assert!(folder_conflict(candidate, &root.join("Content/.."), &installs, &games).is_some());
            #[cfg(windows)]
            assert!(folder_conflict(candidate, &dir.path().join("GAME"), &installs, &games).is_some());
            assert!(folder_conflict(owner, &root, &installs, &games).is_none());
            assert!(folder_conflict(candidate, &other, &installs, &games).is_none());
        }
    }

    fn client(server: &MockServer) -> Option<NexusClient> {
        NexusClient::with_base_url("fixture-key".into(), "Hearth", "1.0", &format!("{}/v1", server.uri())).ok()
    }

    async fn page(server: &MockServer, address: &str, name: &str) {
        Mock::given(path(format!("/v1/games/{address}.json")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": 1, "name": name })))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn the_nexus_page_comes_from_the_games_name_or_a_suggestion() {
        let server = MockServer::start().await;
        page(&server, "examplequest", "Example Quest").await;
        page(&server, "lanternkeeper", "Lantern Keeper: Online").await;
        page(&server, "quest2", "Example Quest II").await;
        let find = async |name: &str, suggested: &str| find_page(client(&server), name, suggested).await;

        assert_eq!(find("Example: Quest™", "").await.unwrap(), "examplequest");
        // Another game's page isn't a match, and an unknown one isn't an error.
        assert_eq!(find("Lantern Keeper", "").await.unwrap(), "");
        assert_eq!(find("Hex", "").await.unwrap(), "");
        assert_eq!(find("エグザンプル", "").await.unwrap(), "");
        // A page someone named counts even when its title is a little different.
        assert_eq!(find("Example Quest 2", "quest2").await.unwrap(), "quest2");
        let error = find("Hex", "hexx").await.unwrap_err().to_string();
        assert!(error.contains("games/hexx") && error.contains("Leave nexus_domain out"), "{error}");
        // Not signed in to Nexus Mods.
        assert_eq!(find_page(None, "Example Quest", "").await.unwrap(), "");
        assert_eq!(find_page(None, "Example Quest", "quest2").await.unwrap(), "quest2");
    }
}
