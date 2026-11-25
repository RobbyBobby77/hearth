//! Category list cache and a gentle backfill of Nexus mods installed before
//! categories existed. Each pass leaves quota for the user's own requests.

use crate::ctx::Ctx;
use crate::dto::CategoryView;
use crate::error::{CmdError, CmdResult};
use hearth_core::{
    Category, GameId, ModId, ModSource, RemoteCategory, backfill_budget, category_for_mod,
    category_sync_key, list_is_fresh,
};
use hearth_games::GameDef;
use hearth_nexus::{NexusClient, NexusError};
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
            if !fill_once(ctx, &client, &def).await? {
                break;
            }
            changed = true;
        }
    }
    if changed {
        ctx.emit("mods-changed", ());
    }
    Ok(())
}

async fn fill_once(ctx: &Ctx, client: &NexusClient, def: &GameDef) -> CmdResult<bool> {
    let pending = ctx.store().mods_pending_category(&def.id)?;
    let synced_at = ctx
        .store()
        .get_setting::<i64>(&category_sync_key(&def.id))?;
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
                ctx.store().sync_categories(&def.id, &remote)?;
                ctx.store()
                    .set_setting(&category_sync_key(&def.id), &now())?;
            }
            Err(NexusError::RateLimited) => return Ok(false),
            Err(error) => {
                tracing::debug!(%error, domain = %def.nexus_domain, "category list refresh failed");
                return Ok(false);
            }
        }
    }
    let mut changed = budget.refresh_list;
    for record in pending.into_iter().take(budget.lookups) {
        let limits = client.rate_limits().await;
        if backfill_budget(limits.hourly_remaining, limits.daily_remaining, 1, true).lookups == 0 {
            break;
        }
        let Some(ModSource::Nexus(nexus)) = record.source else {
            let id = ctx.store().ensure_uncategorized(&def.id)?.id;
            ctx.store().set_mod_category(record.id, id)?;
            changed = true;
            continue;
        };
        let domain = if nexus.domain.is_empty() {
            def.nexus_domain.as_str()
        } else {
            nexus.domain.as_str()
        };
        match client.mod_info(domain, nexus.mod_id).await {
            Ok(info) => {
                assign(ctx, &def.id, record.id, info.category_id)?;
                changed = true;
            }
            Err(NexusError::RateLimited) => break,
            Err(NexusError::NotFound(_) | NexusError::Forbidden(_)) => {
                assign(ctx, &def.id, record.id, None)?;
                changed = true;
            }
            Err(error) => {
                tracing::debug!(%error, mod_id = nexus.mod_id, "category lookup failed");
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    Ok(changed)
}

fn assign(ctx: &Ctx, game: &GameId, mod_id: ModId, nexus_category: Option<u64>) -> CmdResult<()> {
    let categories = ctx.store().categories(game)?;
    let Some(category) = category_for_mod(&categories, nexus_category) else {
        return Ok(());
    };
    ctx.store().set_mod_category(mod_id, category)?;
    Ok(())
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
