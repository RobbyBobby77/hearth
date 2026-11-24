//! One-click collection installs.
//!
//! Preview: fetch the revision from Nexus, download + extract the (small)
//! collection archive, parse its `collection.json`, and show exactly what will
//! happen. Install: a driver task walks the plan phase by phase — start
//! downloads (premium: automatic; free: the user clicks "Slow download" in the
//! embedded browser, which we catch as an nxm link), install each archive with
//! the author's FOMOD choices, deploy, then apply the author's mod order and
//! load order.

use crate::ctx::{Ctx, lock};
use crate::downloads::CollectionTag;
use crate::dto::{
    CollectionItemProgress, CollectionItemState, CollectionModView, CollectionPreview,
    CollectionProgress, CollectionSourceKindView, CollectionStage,
};
use crate::error::{CmdError, CmdResult};
use crate::install::{InstallMeta, Unattended};
use hearth_collections::{InstallPlan, InstalledModInfo, Manifest, ModKey, PlannedMod, Source};
use hearth_core::{GameDef, GameFamily, GameId, ModId, ModSource, NexusRef};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{Manager, State};
use tokio::sync::Notify;

/// A collection that has been previewed: its manifest and extracted archive.
struct Prepared {
    slug: String,
    revision: u64,
    domain: String,
    game: GameDef,
    name: String,
    author: String,
    summary: String,
    image: Option<String>,
    adult: bool,
    manifest: Manifest,
    /// Extracted collection archive (bundled mods live here).
    extracted: PathBuf,
}

struct Item {
    key: String,
    planned: PlannedMod,
    phase: u32,
    state: CollectionItemState,
    received: u64,
    total: Option<u64>,
    error: Option<String>,
    url: Option<String>,
    download: Option<u64>,
    installed_mod: Option<ModId>,
}

struct Session {
    id: String,
    prepared: Arc<Prepared>,
    plan: InstallPlan,
    items: Vec<Item>,
    phases: Vec<u32>,
    phase_pos: usize,
    stage: CollectionStage,
    cancelled: bool,
    notify: Arc<Notify>,
    /// Total site clicks needed in the current phase (for "N of M").
    guide_total: usize,
}

#[derive(Default)]
pub struct Collections {
    prepared: Mutex<HashMap<(String, u64), Arc<Prepared>>>,
    sessions: Mutex<HashMap<String, Session>>,
}

fn is_terminal(s: CollectionItemState) -> bool {
    matches!(s, CollectionItemState::Installed | CollectionItemState::Skipped | CollectionItemState::Failed)
}

fn files_page(domain: &str, mod_id: u64, file_id: u64) -> String {
    // `nmm=1` opens the file's "Mod Manager Download" page with the Slow
    // download button, which produces an nxm:// link we catch.
    format!("https://www.nexusmods.com/{domain}/mods/{mod_id}?tab=files&file_id={file_id}&nmm=1")
}

fn source_kind(s: &Source) -> CollectionSourceKindView {
    match s {
        Source::Nexus { .. } => CollectionSourceKindView::Nexus,
        Source::Bundle { .. } => CollectionSourceKindView::Bundle,
        Source::Browse { .. } => CollectionSourceKindView::Browse,
        Source::Direct { .. } => CollectionSourceKindView::Direct,
        Source::Manual { .. } => CollectionSourceKindView::Manual,
    }
}

fn progress(s: &Session) -> CollectionProgress {
    CollectionProgress {
        session: s.id.clone(),
        name: s.prepared.name.clone(),
        phase: s.phase_pos as u32,
        phases: s.phases.len().max(1) as u32,
        stage: s.stage,
        items: s
            .items
            .iter()
            .map(|i| CollectionItemProgress {
                key: i.key.clone(),
                name: i.planned.name.clone(),
                state: i.state,
                received: i.received,
                total: i.total,
                error: i.error.clone(),
                url: i.url.clone(),
            })
            .collect(),
    }
}

/// Runs `f` on a session and pushes the new state to the UI.
fn with_session<R>(ctx: &Ctx, id: &str, f: impl FnOnce(&mut Session) -> R) -> Option<R> {
    let cols = ctx.app.state::<Collections>();
    let mut sessions = lock(&cols.sessions);
    let s = sessions.get_mut(id)?;
    let r = f(s);
    let p = progress(s);
    s.notify.notify_waiters();
    drop(sessions);
    ctx.emit("collection", p);
    Some(r)
}

fn installed_infos(ctx: &Ctx, game: &GameId) -> Vec<InstalledModInfo> {
    ctx.store()
        .mods_for_game(game)
        .unwrap_or_default()
        .into_iter()
        .map(|m| {
            let (mod_id, file_id) = match &m.source {
                Some(ModSource::Nexus(n)) => (Some(n.mod_id), n.file_id),
                _ => (None, None),
            };
            InstalledModInfo {
                mod_id: m.id,
                md5: None,
                nexus_mod_id: mod_id,
                nexus_file_id: file_id,
                logical_name: None,
                version: m.version,
            }
        })
        .collect()
}

// ---- preview -------------------------------------------------------------

/// Finds `collection.json` at the root of the extracted archive (any case).
fn find_manifest(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case("collection.json"))
        .map(|e| e.path())
}

async fn prepare(ctx: &Ctx, slug: &str, revision: Option<u64>) -> CmdResult<Arc<Prepared>> {
    let client = ctx.app.state::<crate::nexus::NexusState>().client()?;
    let rev = client
        .collection_revision(slug, revision, true)
        .await
        .map_err(crate::nexus::friendly)?;
    let revision = rev.revision_number.or(revision).unwrap_or(0);
    if let Some(p) = lock(&ctx.app.state::<Collections>().prepared).get(&(slug.to_string(), revision)) {
        return Ok(p.clone());
    }
    let domain = rev
        .collection
        .game
        .as_ref()
        .and_then(|g| g.domain_name.clone())
        .unwrap_or_default()
        .to_lowercase();
    let game = ctx
        .games
        .iter()
        .find(|g| g.nexus_domain.eq_ignore_ascii_case(&domain))
        .cloned()
        .ok_or_else(|| CmdError::user(format!("Hearth doesn't support this collection's game ({domain}) yet.")))?;

    // Download the collection archive itself (manifest + bundled files).
    let link = rev
        .download_link
        .clone()
        .ok_or_else(|| CmdError::user("Nexus Mods didn't provide a download for this collection."))?;
    let links = client.collection_download_links(&link).await.map_err(crate::nexus::friendly)?;
    let url = links.first().map(|l| l.uri.clone()).ok_or_else(|| CmdError::user("No download servers for this collection."))?;
    let dir = ctx.paths.temp().join("collections").join(format!("{slug}-{revision}"));
    let extracted = dir.join("x");
    if !extracted.is_dir() {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let bytes = reqwest::Client::builder()
            .user_agent(concat!("Hearth/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| CmdError::user(e.to_string()))?
            .get(&url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| CmdError::user(format!("Couldn't download the collection: {e}")))?
            .bytes()
            .await
            .map_err(|e| CmdError::user(format!("Couldn't download the collection: {e}")))?;
        let archive = dir.join("collection.archive");
        std::fs::write(&archive, &bytes)?;
        let (a, x, sink) = (archive.clone(), extracted.clone(), ctx.progress_sink());
        crate::ctx::blocking(move || {
            hearth_install::extract(&a, &x, sink, &AtomicBool::new(false))?;
            Ok(())
        })
        .await?;
    }
    let manifest_path = find_manifest(&extracted)
        .ok_or_else(|| CmdError::user("This collection's archive has no collection.json."))?;
    let manifest = hearth_collections::parse_manifest(&std::fs::read(&manifest_path)?)?;

    let prepared = Arc::new(Prepared {
        slug: slug.to_string(),
        revision,
        domain,
        game,
        name: Some(rev.collection.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| manifest.info.name.clone()),
        author: rev
            .collection
            .user
            .as_ref()
            .map(|u| u.name.clone())
            .unwrap_or_else(|| manifest.info.author.clone()),
        summary: rev.collection.summary.clone().unwrap_or_else(|| manifest.info.description.clone()),
        image: rev.collection.tile_image.as_ref().and_then(|t| t.url.clone()),
        adult: rev.adult_content,
        manifest,
        extracted,
    });
    lock(&ctx.app.state::<Collections>().prepared).insert((slug.to_string(), revision), prepared.clone());
    Ok(prepared)
}

#[tauri::command]
pub async fn collection_preview(ctx: State<'_, Ctx>, input: String) -> CmdResult<CollectionPreview> {
    let ctx = ctx.inner().clone();
    let r = hearth_nexus::parse_collection_url(&input)
        .ok_or_else(|| CmdError::user("That doesn't look like a Nexus Mods collection link."))?;
    let p = prepare(&ctx, &r.slug, r.revision).await?;

    // Preview everything, optional mods included, and what's already installed.
    let all_optional: HashSet<ModKey> = p.manifest.mod_keys().into_iter().collect();
    let full = hearth_collections::plan(&p.manifest, &all_optional)?;
    let required = hearth_collections::plan(&p.manifest, &HashSet::new())?;
    let installed: HashSet<String> = hearth_collections::match_existing(&full, &installed_infos(&ctx, &p.game.id))
        .into_iter()
        .map(|(k, _)| k.0)
        .collect();
    let authors: HashMap<String, Option<String>> = p
        .manifest
        .mod_keys()
        .into_iter()
        .zip(p.manifest.mods.iter())
        .map(|(k, m)| (k.0, m.author.clone()))
        .collect();
    let mods = full
        .phases
        .iter()
        .flat_map(|ph| ph.mods.iter().map(move |m| (ph.index, m)))
        .map(|(phase, m)| CollectionModView {
            key: m.key.0.clone(),
            name: m.name.clone(),
            version: Some(m.version.clone()).filter(|v| !v.is_empty()),
            author: authors.get(&m.key.0).cloned().flatten(),
            optional: m.optional,
            source: source_kind(&m.source),
            size_bytes: m.download_size,
            phase,
            instructions: m.instructions.clone(),
            already_installed: installed.contains(&m.key.0),
        })
        .collect();
    Ok(CollectionPreview {
        slug: p.slug.clone(),
        revision: p.revision,
        name: p.name.clone(),
        author: p.author.clone(),
        summary: p.summary.clone(),
        image: p.image.clone(),
        game_id: p.game.id.to_string(),
        game_name: p.game.name.clone(),
        adult: p.adult,
        total_bytes: hearth_collections::requirements_summary(&required).total_download_bytes,
        mods,
        can_auto_download: crate::nexus::is_premium(&ctx),
    })
}

// ---- install ---------------------------------------------------------------

#[tauri::command]
pub async fn collection_install(
    ctx: State<'_, Ctx>,
    slug: String,
    revision: u64,
    optional: Vec<String>,
) -> CmdResult<CollectionProgress> {
    let ctx = ctx.inner().clone();
    let prepared = lock(&ctx.app.state::<Collections>().prepared)
        .get(&(slug.clone(), revision))
        .cloned()
        .ok_or_else(|| CmdError::user("Preview the collection again before installing."))?;

    // The collection installs into its own game; switch to it if needed.
    if ctx.store().install(&prepared.game.id)?.is_none() {
        return Err(CmdError::user(format!("Set up {} in Settings first.", prepared.game.name)));
    }
    if ctx.active_game_id()?.as_ref() != Some(&prepared.game.id) {
        ctx.store().set_setting("active_game", &prepared.game.id)?;
        ctx.emit("state-changed", crate::games::build_state(&ctx).ok());
    }

    let include: HashSet<ModKey> = optional.into_iter().map(ModKey).collect();
    let plan = hearth_collections::plan(&prepared.manifest, &include)?;
    let existing: HashMap<String, ModId> =
        hearth_collections::match_existing(&plan, &installed_infos(&ctx, &prepared.game.id))
            .into_iter()
            .map(|(k, id)| (k.0, id))
            .collect();
    let items: Vec<Item> = plan
        .phases
        .iter()
        .flat_map(|ph| ph.mods.iter().map(move |m| (ph.index, m)))
        .map(|(phase, m)| {
            let installed = existing.get(&m.key.0).copied();
            Item {
                key: m.key.0.clone(),
                planned: m.clone(),
                phase,
                state: if installed.is_some() { CollectionItemState::Installed } else { CollectionItemState::Pending },
                received: 0,
                total: m.download_size,
                error: None,
                url: None,
                download: None,
                installed_mod: installed,
            }
        })
        .collect();
    let phases: Vec<u32> = plan.phases.iter().map(|p| p.index).collect();
    let id = ctx.next_id("collection");
    let session = Session {
        id: id.clone(),
        prepared,
        plan,
        items,
        phases,
        phase_pos: 0,
        stage: CollectionStage::Downloading,
        cancelled: false,
        notify: Arc::new(Notify::new()),
        guide_total: 0,
    };
    let p = progress(&session);
    lock(&ctx.app.state::<Collections>().sessions).insert(id.clone(), session);
    let c = ctx.clone();
    tauri::async_runtime::spawn(async move { drive(c, id).await });
    Ok(p)
}

fn install_meta(p: &Prepared, m: &PlannedMod) -> InstallMeta {
    InstallMeta {
        name: m.name.clone(),
        version: Some(m.version.clone()).filter(|v| !v.is_empty()),
        source: match &m.source {
            Source::Nexus { mod_id, file_id, .. } => Some(ModSource::Nexus(NexusRef {
                domain: if m.domain_name.is_empty() { p.domain.clone() } else { m.domain_name.clone() },
                mod_id: *mod_id,
                file_id: Some(*file_id),
            })),
            _ => None,
        },
        ..Default::default()
    }
}

fn unattended(m: &PlannedMod) -> Unattended {
    match &m.fomod_choices {
        Some(c) => Unattended::Named(c.clone()),
        None => Unattended::Defaults,
    }
}

/// Starts everything in the current phase that can start on its own.
async fn start_phase(ctx: &Ctx, id: &str) {
    let premium = crate::nexus::is_premium(ctx);
    let Some((prepared, pending)) = with_session(ctx, id, |s| {
        let phase = s.phases.get(s.phase_pos).copied().unwrap_or(0);
        let pending: Vec<(String, PlannedMod)> = s
            .items
            .iter()
            .filter(|i| i.phase == phase && i.state == CollectionItemState::Pending)
            .map(|i| (i.key.clone(), i.planned.clone()))
            .collect();
        (s.prepared.clone(), pending)
    }) else {
        return;
    };
    let mut clicks = 0;
    for (key, m) in pending {
        let tag = CollectionTag { session: id.to_string(), key: key.clone() };
        let domain = if m.domain_name.is_empty() { prepared.domain.clone() } else { m.domain_name.to_lowercase() };
        // Already downloaded (an earlier run, or by hand): install that archive
        // instead of downloading again or asking a free account for a click.
        if let Source::Nexus { mod_id, file_id, md5, .. } = &m.source
            && let Some(dl) = crate::downloads::find_completed(
                ctx,
                &prepared.game.id,
                *mod_id,
                *file_id,
                md5.as_deref().or(m.md5.as_deref()),
            )
        {
            tracing::info!(mod_name = %m.name, download = dl, "collection reuses an existing download");
            crate::downloads::tag_for_collection(ctx, dl, &tag);
            set_item(ctx, &tag, |i| i.download = Some(dl));
            let (c, t) = (ctx.clone(), tag.clone());
            tauri::async_runtime::spawn(async move { download_finished(&c, &t, dl).await });
            continue;
        }
        match &m.source {
            Source::Nexus { mod_id, file_id, .. } if premium => {
                set_item(ctx, &tag, |i| i.state = CollectionItemState::Downloading);
                match crate::downloads::start_nexus_file(ctx, &domain, *mod_id, *file_id, None, Some(tag.clone()), false).await {
                    Ok(dl) => set_item(ctx, &tag, |i| i.download = Some(dl)),
                    Err(e) => fail(ctx, &tag, e.to_string()),
                }
            }
            Source::Nexus { mod_id, file_id, .. } => {
                clicks += 1;
                let url = files_page(&domain, *mod_id, *file_id);
                set_item(ctx, &tag, |i| {
                    i.state = CollectionItemState::WaitingUser;
                    i.url = Some(url);
                });
            }
            Source::Bundle { path } => {
                // Bundled archives ship inside the collection archive.
                let candidates = [prepared.extracted.join(path), prepared.extracted.join("bundled").join(path)];
                match candidates.into_iter().find(|p| p.is_file()) {
                    Some(archive) => {
                        set_item(ctx, &tag, |i| i.state = CollectionItemState::Installing);
                        let res = crate::install::install(ctx.clone(), archive, install_meta(&prepared, &m), unattended(&m)).await;
                        finish_install(ctx, &tag, res);
                    }
                    None => fail(ctx, &tag, "The bundled file is missing from the collection.".into()),
                }
            }
            Source::Browse { url, instructions } | Source::Manual { url: Some(url), instructions } => {
                let note = instructions.clone().unwrap_or_else(|| "Download it from this page, then install it from Mods.".into());
                let url = url.clone();
                set_item(ctx, &tag, |i| {
                    i.state = CollectionItemState::WaitingUser;
                    i.url = Some(url);
                    i.error = Some(note);
                });
            }
            Source::Direct { url } => {
                let url = url.clone();
                set_item(ctx, &tag, |i| {
                    i.state = CollectionItemState::WaitingUser;
                    i.url = Some(url);
                    i.error = Some("Download this file, then install it from Mods.".into());
                });
            }
            Source::Manual { url: None, instructions } => {
                let note = instructions.clone().unwrap_or_else(|| "Install this mod manually.".into());
                set_item(ctx, &tag, |i| {
                    i.state = CollectionItemState::WaitingUser;
                    i.error = Some(note);
                });
            }
        }
    }
    with_session(ctx, id, |s| s.guide_total = clicks);
}

fn set_item(ctx: &Ctx, tag: &CollectionTag, f: impl FnOnce(&mut Item)) {
    with_session(ctx, &tag.session, |s| {
        if let Some(i) = s.items.iter_mut().find(|i| i.key == tag.key) {
            f(i);
        }
    });
}

fn fail(ctx: &Ctx, tag: &CollectionTag, error: String) {
    tracing::warn!(item = %tag.key, %error, "collection item failed");
    set_item(ctx, tag, |i| {
        i.state = CollectionItemState::Failed;
        i.error = Some(error);
    });
}

fn finish_install(ctx: &Ctx, tag: &CollectionTag, res: CmdResult<crate::dto::InstallOutcome>) {
    match res {
        Ok(crate::dto::InstallOutcome::Installed { r#mod }) => set_item(ctx, tag, |i| {
            i.state = CollectionItemState::Installed;
            i.installed_mod = Some(r#mod.id);
            i.error = None;
        }),
        Ok(_) => fail(ctx, tag, "Needs a manual install: open Downloads and click Install.".into()),
        Err(e) => fail(ctx, tag, e.to_string()),
    }
}

/// Waits until every item of the current phase is done (or the user cancels).
async fn wait_phase(ctx: &Ctx, id: &str) -> bool {
    loop {
        let Some((done, cancelled, notify)) = ({
            let cols = ctx.app.state::<Collections>();
            let sessions = lock(&cols.sessions);
            sessions.get(id).map(|s| {
                let phase = s.phases.get(s.phase_pos).copied().unwrap_or(0);
                let done = s.items.iter().filter(|i| i.phase == phase).all(|i| is_terminal(i.state));
                (done, s.cancelled, s.notify.clone())
            })
        }) else {
            return false;
        };
        if cancelled {
            return false;
        }
        if done {
            return true;
        }
        // Woken by any item change; the timeout is only a safety net.
        let _ = tokio::time::timeout(Duration::from_secs(2), notify.notified()).await;
    }
}

async fn drive(ctx: Ctx, id: String) {
    let phases = with_session(&ctx, &id, |s| s.phases.len()).unwrap_or(0);
    for pos in 0..phases.max(1) {
        with_session(&ctx, &id, |s| {
            s.phase_pos = pos;
            s.stage = CollectionStage::Downloading;
        });
        start_phase(&ctx, &id).await;
        if !wait_phase(&ctx, &id).await {
            with_session(&ctx, &id, |s| s.stage = CollectionStage::Cancelled);
            ctx.emit("browser-guide", Option::<()>::None);
            return;
        }
        // Each phase is deployed before the next starts (later phases can
        // depend on files from earlier ones, e.g. FOMOD conditions).
        with_session(&ctx, &id, |s| s.stage = CollectionStage::Deploying);
        if let Err(e) = crate::deploy::run(ctx.clone()).await {
            ctx.toast("error", "Deployment failed during the collection install", Some(e.to_string()));
        }
    }
    ctx.emit("browser-guide", Option::<()>::None);
    with_session(&ctx, &id, |s| s.stage = CollectionStage::Ordering);
    if let Err(e) = apply_order(&ctx, &id).await {
        ctx.toast("error", "Couldn't apply the collection's order", Some(e.to_string()));
    }
    let (failed, name) = with_session(&ctx, &id, |s| {
        let failed = s.items.iter().filter(|i| i.state == CollectionItemState::Failed).count();
        s.stage = if failed == s.items.len() && failed > 0 { CollectionStage::Failed } else { CollectionStage::Done };
        (failed, s.prepared.name.clone())
    })
    .unwrap_or((0, String::new()));
    ctx.emit("mods-changed", ());
    if failed == 0 {
        ctx.toast("ok", format!("{name} is installed"), Some("Everything is deployed and ready to play.".into()));
    } else {
        ctx.toast("error", format!("{name} installed with {failed} problem(s)"), Some("See the Collections page for details.".into()));
    }
}

/// Puts the collection's mods in the author's order (after the user's other
/// mods), enables them, deploys, then sets the load order.
async fn apply_order(ctx: &Ctx, id: &str) -> CmdResult<()> {
    let Some((order, plugins, family)) = with_session(ctx, id, |s| {
        let by_key: HashMap<&str, ModId> =
            s.items.iter().filter_map(|i| Some((i.key.as_str(), i.installed_mod?))).collect();
        let order: Vec<ModId> = s.plan.mod_order.iter().filter_map(|k| by_key.get(k.0.as_str()).copied()).collect();
        // Items missing from mod_order still belong after the user's mods.
        let mut order = order;
        for i in &s.items {
            if let Some(m) = i.installed_mod
                && !order.contains(&m) {
                    order.push(m);
                }
        }
        (order, s.plan.plugins.clone(), s.prepared.game.family)
    }) else {
        return Ok(());
    };
    let active = ctx.active()?;
    {
        let mut store = ctx.store();
        let rows = store.profile_mods(active.profile)?;
        let mine: HashSet<ModId> = order.iter().copied().collect();
        let mut full: Vec<ModId> = rows.iter().map(|r| r.mod_id).filter(|m| !mine.contains(m)).collect();
        full.extend(order.iter().copied().filter(|m| rows.iter().any(|r| r.mod_id == *m)));
        for mut row in rows.into_iter().filter(|r| mine.contains(&r.mod_id) && !r.enabled) {
            row.enabled = true;
            store.set_profile_mod(&row)?;
        }
        store.reorder_profile(active.profile, &full)?;
    }
    crate::deploy::run(ctx.clone()).await?;

    if family == GameFamily::Bethesda {
        // LOOT orders plugins; then the author's enabled/disabled choices apply.
        if let Err(e) = crate::plugins::sort(ctx.clone()).await {
            tracing::warn!(error = %e, "LOOT sort after collection failed");
        }
        if let Some(plugins) = plugins {
            crate::plugins::with_game_mutation(ctx.clone(), active, move |pm| {
                let present = pm.load()?;
                for p in plugins {
                    let Some(enabled) = p.enabled else { continue };
                    if let Some(found) = present.iter().find(|x| x.name.eq_ignore_ascii_case(&p.name))
                        && !found.locked && found.active != enabled {
                            pm.set_active(&found.name, enabled)?;
                        }
                }
                Ok(())
            })
            .await?;
        }
        ctx.emit("plugins-changed", ());
    }
    Ok(())
}

// ---- hooks from downloads and nxm links ------------------------------------

/// A download that belongs to a collection item finished: install it.
pub async fn download_finished(ctx: &Ctx, tag: &CollectionTag, download: u64) {
    let planned = with_session(ctx, &tag.session, |s| {
        s.items.iter_mut().find(|i| i.key == tag.key).map(|i| {
            i.state = CollectionItemState::Installing;
            i.planned.clone()
        })
    })
    .flatten();
    let Some(planned) = planned else { return };
    let res = crate::downloads::install_record(ctx, download, unattended(&planned)).await;
    finish_install(ctx, tag, res);
}

pub async fn download_failed(ctx: &Ctx, tag: &CollectionTag) {
    fail(ctx, tag, "The download failed. Retry it from Downloads, or skip this mod.".into());
}

pub fn download_progress(ctx: &Ctx, tag: &CollectionTag, received: u64, total: Option<u64>) {
    set_item(ctx, tag, |i| {
        i.received = received;
        i.total = total.or(i.total);
    });
}

/// If an nxm link is for a file a collection is waiting on, claim it so the
/// download is installed as part of the collection.
pub fn claim_nxm(ctx: &Ctx, mod_id: u64, file_id: u64) -> Option<CollectionTag> {
    let cols = ctx.app.state::<Collections>();
    let mut sessions = lock(&cols.sessions);
    for s in sessions.values_mut() {
        if s.cancelled {
            continue;
        }
        if let Some(i) = s.items.iter_mut().find(|i| {
            i.state == CollectionItemState::WaitingUser
                && matches!(i.planned.source, Source::Nexus { mod_id: m, file_id: f, .. } if m == mod_id && f == file_id)
        }) {
            i.state = CollectionItemState::Downloading;
            return Some(CollectionTag { session: s.id.clone(), key: i.key.clone() });
        }
    }
    None
}

/// Records the download id for a claimed item, then guides to the next click.
pub fn attach_download(ctx: &Ctx, tag: &CollectionTag, download: u64) {
    set_item(ctx, tag, |i| i.download = Some(download));
    let _ = open_next(ctx, &tag.session);
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Guide {
    session: String,
    index: usize,
    count: usize,
    mod_name: String,
}

#[derive(Debug, Clone, Serialize)]
struct OpenBrowser {
    url: String,
}

/// Opens the next file page that needs a click in the embedded browser.
fn open_next(ctx: &Ctx, session: &str) -> CmdResult<()> {
    let next = with_session(ctx, session, |s| {
        let phase = s.phases.get(s.phase_pos).copied().unwrap_or(0);
        let waiting: Vec<&Item> = s
            .items
            .iter()
            .filter(|i| i.phase == phase && i.state == CollectionItemState::WaitingUser && matches!(i.planned.source, Source::Nexus { .. }))
            .collect();
        let total = s.guide_total.max(waiting.len());
        waiting.first().map(|i| (i.url.clone().unwrap_or_default(), i.planned.name.clone(), total - waiting.len() + 1, total))
    })
    .flatten();
    match next {
        Some((url, name, index, count)) => {
            // The Browse view opens (or navigates) the page.
            ctx.emit("open-browser", OpenBrowser { url });
            ctx.emit("browser-guide", Some(Guide { session: session.to_string(), index, count, mod_name: name }));
        }
        None => ctx.emit("browser-guide", Option::<Guide>::None),
    }
    Ok(())
}

// ---- commands ---------------------------------------------------------------

#[tauri::command]
pub fn collection_sessions(cols: State<'_, Collections>) -> Vec<CollectionProgress> {
    lock(&cols.sessions).values().map(progress).collect()
}

#[tauri::command]
pub fn collection_open_next(ctx: State<'_, Ctx>, session: String) -> CmdResult<()> {
    open_next(ctx.inner(), &session)
}

#[tauri::command]
pub fn collection_skip(ctx: State<'_, Ctx>, session: String, key: String) -> CmdResult<()> {
    let tag = CollectionTag { session, key };
    set_item(ctx.inner(), &tag, |i| {
        if !is_terminal(i.state) {
            i.state = CollectionItemState::Skipped;
            i.error = None;
        }
    });
    Ok(())
}

#[tauri::command]
pub fn collection_cancel(ctx: State<'_, Ctx>, session: String) -> CmdResult<()> {
    let downloads: Vec<u64> = with_session(ctx.inner(), &session, |s| {
        s.cancelled = true;
        s.stage = CollectionStage::Cancelled;
        s.items
            .iter()
            .filter(|i| matches!(i.state, CollectionItemState::Downloading))
            .filter_map(|i| i.download)
            .collect()
    })
    .unwrap_or_default();
    let dl = ctx.app.state::<crate::downloads::Downloads>();
    for id in downloads {
        dl.cancel_by_id(id);
    }
    ctx.emit("browser-guide", Option::<()>::None);
    Ok(())
}
