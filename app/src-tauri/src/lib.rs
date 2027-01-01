//! Hearth desktop app: wires the subsystem crates to the UI.

mod assistant;
mod baldurs_gate_3;
mod authoring;
mod categories;
mod browser;
#[cfg(test)]
mod capability_tests;
mod collections;
mod ctx;
mod custom_games;
mod cyberpunk;
mod deploy;
mod desktop;
mod downloads;
mod elden_ring;
mod dto;
mod error;
mod fixture;
mod games;
mod health;
mod readiness;
mod hogwarts;
mod install;
mod kingdom_come;
mod mod_updates;
mod mods;
mod nexus;
mod nxm;
mod plugin_profiles;
mod plugins;
mod redact;
mod recycle_bin;
mod report;
mod saves;
mod temp_work;

use ctx::{AppCtx, Ctx, lock};
use hearth_core::AppPaths;
use hearth_core::store::Store;
use std::sync::Arc;
use tauri::Manager;

fn init_logging(paths: &AppPaths) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::{EnvFilter, fmt, prelude::*};
    std::fs::create_dir_all(paths.logs()).ok()?;
    let file = tracing_appender::rolling::daily(paths.logs(), "hearth.log");
    let (writer, guard) = tracing_appender::non_blocking(file);
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,hearth=debug"));
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_writer(writer).with_ansi(false))
        .with(fmt::layer().with_writer(std::io::stderr))
        .try_init()
        .ok()?;
    Some(guard)
}

fn nxm_args(argv: &[String]) -> Vec<String> {
    argv.iter()
        .filter(|a| a.to_ascii_lowercase().starts_with("nxm://"))
        .cloned()
        .collect()
}

pub fn run() {
    // Before anything reads the keyring or the data folder.
    if let Some(message) = fixture::release_build_refusal() {
        eprintln!("{message}");
        std::process::exit(2);
    }
    // HEARTH_DATA_DIR points Hearth at a separate data folder (tests, portable use).
    let paths = match std::env::var_os("HEARTH_DATA_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => AppPaths::at(dir),
        None => AppPaths::default_root().expect("no application data folder"),
    };
    for dir in [
        paths.root.clone(),
        paths.logs(),
        paths.deploy_manifests(),
        paths.temp(),
    ] {
        let _ = std::fs::create_dir_all(dir);
    }
    let _log_guard = init_logging(&paths);
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting Hearth");

    tauri::Builder::default()
        // Must be first: a second launch (e.g. from an nxm:// link) hands its
        // arguments to the running app and exits.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
            for link in nxm_args(&argv) {
                let app = app.clone();
                tauri::async_runtime::spawn(async move { nxm::handle(&app, &link, nxm::LinkSource::System).await });
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        // Self-updates: signed installers from the Hearth repo's GitHub releases.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(assistant::AssistantGate::default())
        .manage(nxm::PendingLinks::default())
        .manage(browser::BrowserState::default())
        .manage(nexus::NexusState::default())
        .manage(health::Health::default())
        .manage(mod_updates::ModUpdates::default())
        .setup(move |app| {
            let tool = if cfg!(windows) { "7z.exe" } else { "7zz" };
            if let Ok(resources) = app.path().resource_dir() {
                hearth_install::set_rar_fallback_program(resources.join("rar-tools").join(tool));
            }
            temp_work::cleanup(&paths);
            let store = Store::open(&paths.database())?;
            install::repair_staging_names(&store);
            install::repair_active_game(&store);
            let collections = collections::Collections::load(paths.root.join("collections.json"), &store);
            let downloads =
                downloads::Downloads::new(paths.root.join("downloads.json"), &store, &collections);
            let ctx: Ctx = Arc::new(AppCtx::new(app.handle().clone(), paths.clone(), store));
            app.manage(ctx.clone());
            app.manage(downloads);
            app.manage(collections);
            tauri::async_runtime::spawn(collections::Collections::save_changes(
                app.handle().clone(),
            ));
            app.state::<nexus::NexusState>().load_saved_client();
            nexus::spawn_oauth_refresh(ctx.clone());
            desktop::watch(app.handle().clone());

            // A cold start from an nxm:// link: deliver once the UI is listening.
            let links = nxm_args(&std::env::args().collect::<Vec<_>>());
            lock(&app.state::<nxm::PendingLinks>().0).extend(links);

            // Background startup work; the window is already usable.
            let c = ctx.clone();
            tauri::async_runtime::spawn(async move {
                let worker = c.clone();
                if let Ok(found) = tauri::async_runtime::spawn_blocking(move || {
                    custom_games::detect(&worker)
                })
                .await
                {
                    *lock(&c.detected) = found;
                    c.emit("state-changed", games::build_state(&c).ok());
                }
                let nexus = c.app.state::<nexus::NexusState>();
                nexus.refresh_saved_user(&c).await;
                tauri::async_runtime::spawn(mod_updates::background(c.clone()));
                categories::spawn(c.clone());
                if deploy::refresh_conflicts(c.clone()).await.is_ok() {
                    c.emit("mods-changed", ());
                }
                health::check_setup(&c).await;
            });
            tauri::async_runtime::spawn(downloads::Downloads::pump(ctx));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            assistant::connection::assistant_status,
            assistant::connection::assistant_connect,
            assistant::connection::assistant_disconnect,
            assistant::connection::assistant_models,
            assistant::connection::assistant_set_model,
            assistant::assistant_load,
            assistant::assistant_new_chat,
            assistant::assistant_send,
            assistant::assistant_decide,
            assistant::assistant_stop,
            games::app_state,
            desktop::desktop_appearance,
            games::detect_games,
            games::games_overview,
            games::open_game_folder,
            games::manage_game,
            games::set_active_game,
            custom_games::remove_custom_game,
            games::create_profile,
            games::switch_profile,
            games::rename_profile,
            games::duplicate_profile,
            games::delete_profile,
            games::bannerlord_order,
            games::launch_game,
            games::open_url,
            saves::list_saves,
            saves::enable_save_plugins,
            saves::delete_save,
            saves::backup_save,
            saves::list_game_inis,
            saves::read_game_ini,
            saves::write_game_ini,
            saves::set_profile_separate_inis,
            saves::set_profile_local_saves,
            mods::list_mods,
            categories::list_categories,
            categories::create_category,
            categories::rename_category,
            categories::delete_category,
            categories::set_mods_category,
            authoring::collection_draft,
            authoring::list_authored_collections,
            authoring::save_authored_collection,
            mods::set_mod_enabled,
            mods::set_mods_enabled,
            mods::disable_all_mods,
            mods::restore_disabled_mods,
            mods::disabled_snapshot,
            mods::reorder_mods,
            mods::rename_mod,
            mods::remove_mod,
            mods::remove_mods,
            mods::open_mod_folder,
            mods::mod_conflicts,
            mod_updates::list_mod_updates,
            mod_updates::mod_update_activity,
            mod_updates::check_mod_updates,
            mod_updates::set_automatic_checks,
            mod_updates::stop_mod_updates,
            mod_updates::start_mod_updates,
            mod_updates::cancel_mod_update_guide,
            install::install_archive,
            install::fomod_update,
            install::fomod_finish,
            install::install_with_root,
            install::cancel_install,
            install::install_resolve_duplicate,
            deploy::deploy,
            deploy::purge,
            plugins::list_plugins,
            plugins::set_plugin_active,
            plugins::set_plugin_order,
            plugins::sort_plugins,
            downloads::list_downloads,
            downloads::pause_download,
            downloads::resume_download,
            downloads::cancel_download,
            downloads::remove_download,
            downloads::clear_installed_downloads,
            downloads::install_download,
            nexus::nexus_set_api_key,
            nexus::nexus_connect_from_clipboard,
            nexus::nexus_logout,
            nexus::nexus_oauth_login,
            nexus::nexus_oauth_cancel,
            nxm::register_nxm,
            nxm::take_pending_links,
            browser::browser_show,
            browser::browser_set_bounds,
            browser::browser_hide,
            browser::browser_navigate,
            browser::browser_go,
            collections::collection_sessions,
            collections::collection_preview,
            collections::collection_open_file,
            collections::collection_install,
            collections::collection_resume,
            collections::collection_open_next,
            collections::collection_skip,
            collections::collection_root_choice,
            collections::collection_install_with_root,
            collections::collection_cancel,
            collections::installed::list_installed_collections,
            collections::installed::collection_remove,
            health::health_issues,
            health::health_status,
            readiness::unreal_options,
            readiness::record_compatibility,
            health::rescan_health,
            saves::save_warning,
            health::health_fix,
            report::report_preview,
            report::report_save,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Hearth")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<Ctx>()
                    .extraction_cancelled
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                if let Err(e) = app.state::<collections::Collections>().save() {
                    tracing::warn!(error = %e, "couldn't save collection checkpoints on exit");
                }
            }
        });
}
