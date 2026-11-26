//! `nxm://` links, from the embedded browser, the system protocol handler,
//! or a second app instance's command line.

use crate::ctx::{Ctx, lock};
use crate::error::{CmdError, CmdResult};
use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Manager, State};

/// Links that arrived before the UI was listening (cold start via a link).
#[derive(Default)]
pub struct PendingLinks(pub Mutex<Vec<String>>);

#[derive(Debug, Clone, Serialize)]
struct CollectionLink {
    input: String,
}

/// `nxm://<domain>/collections/<slug>/revisions/<n>` → (domain, slug, revision).
pub fn parse_collection(link: &str) -> Option<(String, String, Option<u64>)> {
    let rest = link.strip_prefix("nxm://").or_else(|| link.strip_prefix("NXM://"))?;
    let path = rest.split(['?', '#']).next()?;
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [domain, c, slug, r, rev, ..] if c.eq_ignore_ascii_case("collections") && r.eq_ignore_ascii_case("revisions") => {
            Some((domain.to_lowercase(), slug.to_string(), rev.parse().ok()))
        }
        [domain, c, slug] if c.eq_ignore_ascii_case("collections") => Some((domain.to_lowercase(), slug.to_string(), None)),
        _ => None,
    }
}

/// Routes a link: collections open the preview, mod files start downloading.
pub async fn handle(app: &AppHandle, link: &str) {
    tracing::info!(link = %redact(link), "nxm link");
    if parse_collection(link).is_some() {
        let _ = tauri::Emitter::emit(app, "collection-link", CollectionLink { input: link.to_string() });
        return;
    }
    let Some(ctx) = app.try_state::<Ctx>().map(|s| s.inner().clone()) else {
        lock(&app.state::<PendingLinks>().0).push(link.to_string());
        return;
    };
    match link.parse::<hearth_nexus::NxmLink>() {
        Ok(nxm) => {
            if crate::mod_updates::claim_nxm(&ctx, &nxm) {
                return;
            }
            // A collection waiting on exactly this file takes the download.
            if let Some(tag) = crate::collections::claim_nxm(&ctx, &nxm) {
                let res = crate::downloads::start_nexus_file(
                    &ctx, &nxm.domain, nxm.mod_id, nxm.file_id, nxm.key.as_ref(),
                    crate::downloads::DownloadPurpose::Collection(tag.clone()),
                )
                .await;
                match res {
                    Ok(id) => crate::collections::attach_download(&ctx, &tag, id),
                    Err(e) => {
                        crate::collections::download_failed(&ctx, &tag, e.to_string());
                        ctx.toast("error", "Couldn't start download", Some(e.to_string()));
                    }
                }
                return;
            }
            if let Err(e) = crate::downloads::start_nxm(ctx.clone(), nxm).await {
                ctx.toast("error", "Couldn't start download", Some(e.to_string()));
            }
        }
        Err(e) => ctx.toast("error", "Unsupported link", Some(e.to_string())),
    }
}

/// Keeps download keys out of the log.
fn redact(link: &str) -> &str {
    link.split('?').next().unwrap_or(link)
}

/// Whether the desktop sends `nxm://` links to this executable.
pub fn is_registered() -> bool {
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else { return false };
        let Ok(expected) = hearth_nexus::nxm_open_command(&exe) else { return false };
        windows_registry::CURRENT_USER
            .open(r"Software\Classes\nxm\shell\open\command")
            .and_then(|k| k.get_string(""))
            .is_ok_and(|v| v.eq_ignore_ascii_case(&expected))
    }
    #[cfg(target_os = "linux")]
    {
        launcher_path().is_ok_and(|exe| hearth_nexus::nxm_handler_is_registered(&exe))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    false
}

fn launcher_path() -> std::io::Result<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(appimage) = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from)
        && appimage.is_absolute() && appimage.is_file()
    {
        return Ok(appimage);
    }
    std::env::current_exe()
}

#[tauri::command]
pub fn register_nxm(ctx: State<'_, Ctx>) -> CmdResult<crate::dto::AppStateView> {
    let exe = launcher_path()?;
    hearth_nexus::register_nxm_handler(&exe).map_err(|e| CmdError::user(e.to_string()))?;
    crate::games::build_state(&ctx)
}

/// Called by the UI once its event listeners are attached.
#[tauri::command]
pub async fn take_pending_links(app: AppHandle) -> CmdResult<()> {
    let links: Vec<String> = std::mem::take(&mut *lock(&app.state::<PendingLinks>().0));
    for l in links {
        handle(&app, &l).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collection_links() {
        assert_eq!(
            parse_collection("nxm://skyrimspecialedition/collections/qdurkx/revisions/42"),
            Some(("skyrimspecialedition".into(), "qdurkx".into(), Some(42)))
        );
        assert!(parse_collection("nxm://skyrimspecialedition/mods/1/files/2?key=a").is_none());
    }
}
