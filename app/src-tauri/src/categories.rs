//! Category list cache and a gentle backfill of Nexus mods installed before
//! categories existed. Each pass leaves quota for the user's own requests.

use crate::ctx::{Ctx, lock};
use crate::dto::CategoryView;
use crate::error::{CmdError, CmdResult};
use hearth_core::store::Store;
use hearth_core::{
    Category, GameId, ModId, ModSource, RemoteCategory, backfill_budget, category_for_mod,
    category_sync_key, list_is_fresh,
};
use hearth_games::GameDef;
use hearth_nexus::{NexusClient, NexusError};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::Manager;

static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn spawn(ctx: Ctx) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        loop {
            run(&ctx).await;
            tokio::time::sleep(Duration::from_secs(15 * 60)).await;
        }
    });
}

/// One extra pass after the user connects, so mods installed before the key
/// existed don't wait for the next 15-minute interval. The same quota floor applies.
pub fn kick(ctx: Ctx) {
    tauri::async_runtime::spawn(async move {
        run(&ctx).await;
    });
}

async fn run(ctx: &Ctx) {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let result = pass(ctx).await;
    RUNNING.store(false, Ordering::Release);
    if let Err(error) = result {
        tracing::debug!(%error, "category backfill skipped");
    }
}

async fn pass(ctx: &Ctx) -> CmdResult<()> {
    let client = ctx.app.state::<crate::nexus::NexusState>().client()?;
    let installs = ctx.store().installs()?;
    let mut changed = false;
    for install in installs {
        let Some(def) = hearth_games::find_game(&install.game) else {
            continue;
        };
        // A few short iterations cover a small library when quota is healthy.
        // Each one still stops at the quota floor.
        for _ in 0..3 {
            if !fill_once(&ctx.store, &client, &def).await? {
                break;
            }
            changed = true;
            let limits = client.rate_limits().await;
            if limits.hourly_remaining.is_none() && limits.daily_remaining.is_none() {
                break;
            }
        }
    }
    if changed {
        ctx.emit("mods-changed", ());
    }
    Ok(())
}

async fn fill_once(store: &Mutex<Store>, client: &NexusClient, def: &GameDef) -> CmdResult<bool> {
    let cursor_key = format!("categories.backfill_cursor.{}", def.id.as_str());
    let (pending, cursor) = {
        let store = lock(store);
        (
            store.mods_pending_category(&def.id)?,
            store.get_setting::<ModId>(&cursor_key)?,
        )
    };
    let synced_at = lock(store).get_setting::<i64>(&category_sync_key(&def.id))?;
    let fresh = list_is_fresh(synced_at, now());
    let limits = client.rate_limits().await;
    let budget = backfill_budget(
        limits.hourly_remaining,
        limits.daily_remaining,
        pending.len(),
        fresh,
    );
    if !budget.refresh_list && budget.lookups == 0 {
        return Ok(false);
    }
    if budget.refresh_list {
        match client.game(&def.nexus_domain).await {
            Ok(info) => {
                let remote = info
                    .categories
                    .into_iter()
                    .map(|category| RemoteCategory {
                        nexus_id: category.category_id,
                        name: category.name,
                    })
                    .collect::<Vec<_>>();
                lock(store).sync_categories(&def.id, &remote)?;
                lock(store).set_setting(&category_sync_key(&def.id), &now())?;
            }
            Err(NexusError::RateLimited) => return Ok(false),
            Err(error) => {
                tracing::debug!(%error, domain = %def.nexus_domain, "category list refresh failed");
                return Ok(false);
            }
        }
    }
    let mut changed = budget.refresh_list;
    // Visit each candidate at most once, wrapping after the last attempted ID.
    // Saving the cursor also lets a later pass move past an error with a budget of one.
    let start = pending.partition_point(|record| cursor.is_some_and(|id| record.id <= id));
    let candidates = pending[start..].iter().chain(&pending[..start]);
    for record in candidates.take(budget.lookups) {
        let limits = client.rate_limits().await;
        if backfill_budget(limits.hourly_remaining, limits.daily_remaining, 1, true).lookups == 0 {
            break;
        }
        lock(store).set_setting(&cursor_key, &record.id)?;
        let Some(ModSource::Nexus(nexus)) = &record.source else {
            let store = lock(store);
            let id = store.ensure_uncategorized(&def.id)?.id;
            changed |= store.set_pending_mod_category(record.id, id)?;
            continue;
        };
        let domain = if nexus.domain.is_empty() {
            def.nexus_domain.as_str()
        } else {
            nexus.domain.as_str()
        };
        match client.mod_info(domain, nexus.mod_id).await {
            Ok(info) => {
                changed |= assign(&lock(store), &def.id, record.id, info.category_id)?;
            }
            Err(
                NexusError::RateLimited
                | NexusError::Network(_)
                | NexusError::Unauthorized
                | NexusError::SessionExpired,
            ) => break,
            Err(NexusError::NotFound(_) | NexusError::Forbidden(_)) => {
                changed |= assign(&lock(store), &def.id, record.id, None)?;
            }
            Err(error) => {
                tracing::debug!(%error, mod_id = nexus.mod_id, "category lookup failed");
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    Ok(changed)
}

fn assign(
    store: &Store,
    game: &GameId,
    mod_id: ModId,
    nexus_category: Option<u64>,
) -> CmdResult<bool> {
    let categories = store.categories(game)?;
    let Some(category) = category_for_mod(&categories, nexus_category) else {
        return Ok(false);
    };
    Ok(store.set_pending_mod_category(mod_id, category)?)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

fn view(category: Category) -> CategoryView {
    CategoryView {
        id: category.id,
        name: category.name,
        kind: category.kind,
        nexus_id: category.nexus_id,
        renamed: category.renamed,
    }
}

fn active_game(ctx: &Ctx) -> CmdResult<hearth_core::game::GameId> {
    Ok(ctx.active()?.def.id)
}

#[tauri::command]
pub fn list_categories(ctx: tauri::State<'_, Ctx>) -> CmdResult<Vec<CategoryView>> {
    let game = active_game(ctx.inner())?;
    ctx.store().ensure_uncategorized(&game)?;
    Ok(ctx
        .store()
        .categories(&game)?
        .into_iter()
        .map(view)
        .collect())
}

#[tauri::command]
pub fn create_category(ctx: tauri::State<'_, Ctx>, name: String) -> CmdResult<CategoryView> {
    let game = active_game(ctx.inner())?;
    ctx.store().ensure_uncategorized(&game)?;
    Ok(view(ctx.store().create_user_category(&game, &name)?))
}

#[tauri::command]
pub fn rename_category(
    ctx: tauri::State<'_, Ctx>,
    id: i64,
    name: String,
) -> CmdResult<CategoryView> {
    let game = active_game(ctx.inner())?;
    let category = ctx
        .store()
        .category_by_id(id)?
        .ok_or_else(|| CmdError::user("That category is gone."))?;
    if category.game != game {
        return Err(CmdError::user("That category belongs to another game."));
    }
    Ok(view(ctx.store().rename_category(id, &name)?))
}

/// Deletes a category the player added; its mods become uncategorized.
/// Returns how many mods moved.
#[tauri::command]
pub fn delete_category(ctx: tauri::State<'_, Ctx>, id: i64) -> CmdResult<usize> {
    let game = active_game(ctx.inner())?;
    let store = ctx.store();
    let category = store
        .category_by_id(id)?
        .ok_or_else(|| CmdError::user("That category is gone."))?;
    if category.game != game {
        return Err(CmdError::user("That category belongs to another game."));
    }
    Ok(store.delete_user_category(id)?)
}

#[tauri::command]
pub fn set_mods_category(
    ctx: tauri::State<'_, Ctx>,
    mod_ids: Vec<ModId>,
    category_id: i64,
) -> CmdResult<()> {
    let game = active_game(ctx.inner())?;
    let category = ctx
        .store()
        .category_by_id(category_id)?
        .ok_or_else(|| CmdError::user("That category is gone."))?;
    if category.game != game {
        return Err(CmdError::user("That category belongs to another game."));
    }
    if mod_ids.is_empty() {
        return Err(CmdError::user("Select at least one mod."));
    }
    let mods = ctx.store().mods_for_game(&game)?;
    if mod_ids
        .iter()
        .any(|id| !mods.iter().any(|record| record.id == *id))
    {
        return Err(CmdError::user(
            "One of those mods isn't installed for this game.",
        ));
    }
    ctx.store().set_mods_category(&mod_ids, category_id)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::store::NewMod;
    use hearth_core::{DeployTarget, NexusRef};
    use serde_json::json;
    use std::sync::Arc;
    use tokio::sync::Notify;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn pending(store: &Mutex<Store>, def: &GameDef, mod_id: u64) -> ModId {
        lock(store)
            .insert_mod(&NewMod {
                game: def.id.clone(),
                name: format!("Fixture mod {mod_id}"),
                version: None,
                author: None,
                source: Some(ModSource::Nexus(NexusRef {
                    domain: def.nexus_domain.clone(),
                    mod_id,
                    file_id: Some(1),
                })),
                staging_dir: format!("mods/{mod_id}").into(),
                target: DeployTarget::ModDir,
                installed_at: 1,
                category_id: None,
            })
            .unwrap()
            .id
    }

    fn setup(server: &MockServer) -> (Mutex<Store>, GameDef, NexusClient) {
        let store = Store::open_in_memory().unwrap();
        let def = hearth_games::find_game(&GameId::new("skyrimse")).unwrap();
        store.ensure_uncategorized(&def.id).unwrap();
        store
            .set_setting(&category_sync_key(&def.id), &now())
            .unwrap();
        let client = NexusClient::with_base_url(
            "fixture-key".into(),
            "Hearth",
            "1.0",
            &format!("{}/v1", server.uri()),
        )
        .unwrap();
        (Mutex::new(store), def, client)
    }

    fn mod_response() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({ "mod_id": 2, "name": "Fixture mod" }))
    }

    #[tokio::test]
    async fn backfill_preserves_a_manual_assignment_during_lookup() {
        let server = MockServer::start().await;
        let (store, def, client) = setup(&server);
        let id = pending(&store, &def, 2);
        let manual = lock(&store)
            .create_user_category(&def.id, "Manual")
            .unwrap()
            .id;
        let started = Arc::new(Notify::new());
        Mock::given(path("/v1/games/skyrimspecialedition/mods/2.json"))
            .respond_with({
                let started = started.clone();
                move |_: &wiremock::Request| {
                    started.notify_one();
                    mod_response().set_delay(Duration::from_millis(250))
                }
            })
            .expect(1)
            .mount(&server)
            .await;
        let (result, ()) = tokio::join!(fill_once(&store, &client, &def), async {
            tokio::time::timeout(Duration::from_secs(5), started.notified())
                .await
                .unwrap();
            lock(&store).set_mods_category(&[id], manual).unwrap();
        });
        result.unwrap();
        assert_eq!(
            lock(&store).mod_by_id(id).unwrap().unwrap().category_id,
            Some(manual)
        );
    }

    #[tokio::test]
    async fn repeated_lookup_failure_does_not_starve_later_mods_without_quota_headers() {
        let server = MockServer::start().await;
        let (store, def, client) = setup(&server);
        let failing = pending(&store, &def, 1);
        let healthy = pending(&store, &def, 2);
        Mock::given(path("/v1/games/skyrimspecialedition/mods/1.json"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(path("/v1/games/skyrimspecialedition/mods/2.json"))
            .respond_with(mod_response())
            .mount(&server)
            .await;
        for batch in 1..=3 {
            fill_once(&store, &client, &def).await.unwrap();
            assert_eq!(server.received_requests().await.unwrap().len(), batch);
        }
        assert!(
            lock(&store)
                .mod_by_id(healthy)
                .unwrap()
                .unwrap()
                .category_id
                .is_some()
        );
        assert!(
            lock(&store)
                .mod_by_id(failing)
                .unwrap()
                .unwrap()
                .category_id
                .is_none()
        );
        server.reset().await;
        Mock::given(path("/v1/games/skyrimspecialedition/mods/1.json"))
            .respond_with(mod_response())
            .expect(1)
            .mount(&server)
            .await;
        fill_once(&store, &client, &def).await.unwrap();
        assert!(
            lock(&store)
                .mods_pending_category(&def.id)
                .unwrap()
                .is_empty()
        );
    }
}
