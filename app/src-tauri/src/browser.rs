//! The embedded Nexus Mods browser: a native child webview inside the main
//! window, positioned over the Browse view's placeholder. It has no access to
//! Hearth's commands (capabilities only cover the `main` webview); it only
//! talks to us through navigation, which is where `nxm://` links are caught.

use crate::error::{CmdError, CmdResult};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::webview::{PageLoadEvent, WebviewBuilder};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, Url, Webview, WebviewUrl};

const LABEL: &str = "nexus-browser";
const HOME: &str = "https://www.nexusmods.com/";

/// Keeps everything in one view: pages that try to open a new window or tab
/// navigate this view instead. Runs on every page; has no IPC access.
const INIT_SCRIPT: &str = r#"
(() => {
  const same = (a) => { if (a && a.target && a.target !== '_self') a.target = '_self'; };
  document.addEventListener('click', (e) => same(e.target && e.target.closest && e.target.closest('a[target]')), true);
  document.addEventListener('auxclick', (e) => same(e.target && e.target.closest && e.target.closest('a[target]')), true);
  const open = window.open;
  window.open = function (url, target, features) {
    if (url) { location.href = new URL(url, location.href).href; return null; }
    return open.call(window, url, target, features);
  };
})();
"#;

#[derive(Default)]
pub struct BrowserState {
    webview: Mutex<Option<Webview>>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize)]
struct BrowserNav {
    url: String,
    loading: bool,
}

fn parse(url: &str) -> CmdResult<Url> {
    let u = Url::parse(url).map_err(|_| CmdError::user("That isn't a valid web address."))?;
    match u.scheme() {
        "https" | "http" => Ok(u),
        _ => Err(CmdError::user("Only web pages can be opened in the browser.")),
    }
}

fn webview(state: &BrowserState) -> Option<Webview> {
    crate::ctx::lock(&state.webview).clone()
}

fn place(wv: &Webview, r: Rect) -> CmdResult<()> {
    wv.set_position(LogicalPosition::new(r.x, r.y))?;
    wv.set_size(LogicalSize::new(r.width.max(1.0), r.height.max(1.0)))?;
    Ok(())
}

fn create(app: &AppHandle, url: Url, r: Rect) -> CmdResult<Webview> {
    let window = app
        .get_window("main")
        .ok_or_else(|| CmdError::user("Main window not found."))?;
    let nav_app = app.clone();
    let load_app = app.clone();
    let builder = WebviewBuilder::new(LABEL, WebviewUrl::External(url))
        .initialization_script(INIT_SCRIPT)
        .on_navigation(move |url| {
            if url.scheme() == "nxm" {
                // Mod Manager Download / collection buttons. Handle in-app and
                // cancel the navigation so Windows never sees the link.
                let link = url.to_string();
                let app = nav_app.clone();
                tauri::async_runtime::spawn(async move { crate::nxm::handle(&app, &link).await });
                return false;
            }
            matches!(url.scheme(), "https" | "http" | "about" | "blob" | "data")
        })
        .on_page_load(move |_wv, payload| {
            let _ = load_app.emit(
                "browser-nav",
                BrowserNav {
                    url: payload.url().to_string(),
                    loading: matches!(payload.event(), PageLoadEvent::Started),
                },
            );
        });
    let wv = window.add_child(
        builder,
        LogicalPosition::new(r.x, r.y),
        LogicalSize::new(r.width.max(1.0), r.height.max(1.0)),
    )?;
    Ok(wv)
}

#[tauri::command]
pub async fn browser_show(app: AppHandle, state: State<'_, BrowserState>, rect: Rect, url: Option<String>) -> CmdResult<()> {
    if let Some(wv) = webview(&state) {
        place(&wv, rect)?;
        wv.show()?;
        if let Some(u) = url {
            wv.navigate(parse(&u)?)?;
        }
        return Ok(());
    }
    let start = parse(url.as_deref().unwrap_or(HOME))?;
    let wv = create(&app, start, rect)?;
    *crate::ctx::lock(&state.webview) = Some(wv);
    Ok(())
}

#[tauri::command]
pub fn browser_set_bounds(state: State<'_, BrowserState>, rect: Rect) -> CmdResult<()> {
    if let Some(wv) = webview(&state) {
        place(&wv, rect)?;
    }
    Ok(())
}

#[tauri::command]
pub fn browser_hide(state: State<'_, BrowserState>) -> CmdResult<()> {
    if let Some(wv) = webview(&state) {
        wv.hide()?;
    }
    Ok(())
}

#[tauri::command]
pub fn browser_navigate(state: State<'_, BrowserState>, url: String) -> CmdResult<()> {
    let wv = webview(&state).ok_or_else(|| CmdError::user("The browser isn't open."))?;
    wv.navigate(parse(&url)?)?;
    Ok(())
}

#[tauri::command]
pub fn browser_go(state: State<'_, BrowserState>, action: String) -> CmdResult<()> {
    let Some(wv) = webview(&state) else { return Ok(()) };
    let js = match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        _ => return Err(CmdError::user("Unknown browser action.")),
    };
    wv.eval(js)?;
    Ok(())
}
