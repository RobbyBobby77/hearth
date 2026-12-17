//! The embedded Nexus Mods browser: a native child webview inside the main
//! window, positioned over the Browse view's placeholder. It has no access to
//! Hearth's commands (capabilities only cover the `main` webview); it only
//! talks to us through navigation, which is where `nxm://` links are caught.

use crate::error::{CmdError, CmdResult};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, Url, Webview, WebviewUrl};
use tauri_plugin_opener::OpenerExt;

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

fn nexus_page(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| host == "nexusmods.com" || host.ends_with(".nexusmods.com"))
}

/// Nexus's "Sign in with ..." buttons pass through these providers and come
/// back to Nexus. They stay inside the embedded browser so the login finishes
/// there, but they never count as a source of mod download links.
const SIGN_IN_HOSTS: [&str; 4] = ["accounts.google.com", "appleid.apple.com", "discord.com", "steamcommunity.com"];

fn sign_in_page(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| SIGN_IN_HOSTS.contains(&host))
}

/// Pages the embedded browser may show when the site itself navigates there.
fn browsable_page(url: &Url) -> bool {
    embedded_page(url) || sign_in_page(url)
}

fn embedded_page(url: &Url) -> bool {
    // The desktop harness can substitute its loopback Nexus server in debug builds.
    #[cfg(debug_assertions)]
    if url.scheme() == "http" && url.host_str() == Some("127.0.0.1")
        && url.username().is_empty() && url.password().is_none()
        && std::env::var_os("HEARTH_E2E_FIXTURE").is_some()
        && std::env::var("HEARTH_NEXUS_API_BASE").ok()
            .and_then(|base| Url::parse(&base).ok())
            .is_some_and(|base| base.origin() == url.origin())
    {
        return true;
    }
    nexus_page(url)
}

/// Web pages leave Hearth only over https. A plain http link opens as its
/// https address, so neither a page nor a collection can send your browser
/// anywhere in cleartext. Anything that isn't a web page stays closed.
pub(crate) fn secure_link(url: &Url) -> Option<Url> {
    match url.scheme() {
        "https" => Some(url.clone()),
        "http" => {
            let mut secure = url.clone();
            secure.set_scheme("https").ok()?;
            Some(secure)
        }
        _ => None,
    }
}

fn open_external(app: &AppHandle, url: &Url) -> CmdResult<()> {
    let url = secure_link(url).ok_or_else(|| CmdError::user("Only web pages can be opened in your browser."))?;
    app.opener().open_url(url.as_str(), None::<&str>)
        .map_err(|_| CmdError::user("Couldn't open the link in your browser."))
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
    let popup_app = app.clone();
    let load_app = app.clone();
    let builder = WebviewBuilder::new(LABEL, WebviewUrl::External(url))
        .initialization_script(INIT_SCRIPT)
        .on_navigation(move |url| {
            if url.scheme() == "nxm" {
                let source = nav_app.get_webview(LABEL).and_then(|wv| wv.url().ok());
                if source.as_ref().is_some_and(embedded_page) {
                    let link = url.to_string();
                    let app = nav_app.clone();
                    tauri::async_runtime::spawn(async move { crate::nxm::handle(&app, &link, crate::nxm::LinkSource::Browser).await });
                } else {
                    tracing::warn!("ignored a mod download requested outside a Nexus Mods page");
                }
                return false;
            }
            if browsable_page(url) {
                return true;
            }
            if matches!(url.scheme(), "https" | "http") && let Err(error) = open_external(&nav_app, url) {
                tracing::warn!(%error);
            }
            false
        })
        .on_new_window(move |url, _| {
            if matches!(url.scheme(), "https" | "http") {
                let result = if browsable_page(&url) {
                    popup_app.get_webview(LABEL).map_or(Ok(()), |wv| wv.navigate(url).map_err(CmdError::from))
                } else {
                    open_external(&popup_app, &url)
                };
                if let Err(error) = result {
                    tracing::warn!(%error);
                }
            }
            NewWindowResponse::Deny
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
    let url = url.as_deref().map(parse).transpose()?;
    let url = match url {
        Some(url) if !embedded_page(&url) => {
            open_external(&app, &url)?;
            None
        }
        url => url,
    };
    if let Some(wv) = webview(&state) {
        place(&wv, rect)?;
        wv.show()?;
        if let Some(url) = url {
            wv.navigate(url)?;
        }
        return Ok(());
    }
    let start = url.map_or_else(|| parse(HOME), Ok)?;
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
pub fn browser_navigate(app: AppHandle, state: State<'_, BrowserState>, url: String) -> CmdResult<()> {
    let url = parse(&url)?;
    if !embedded_page(&url) {
        return open_external(&app, &url);
    }
    let wv = webview(&state).ok_or_else(|| CmdError::user("The browser isn't open."))?;
    wv.navigate(url)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_nexus_hosts_are_trusted() {
        for address in ["https://nexusmods.com", "https://users.nexusmods.com", "https://CDN.NEXUSMODS.COM"] {
            assert!(nexus_page(&Url::parse(address).unwrap()), "{address}");
        }
        for address in [
            "https://evilnexusmods.com", "https://nexusmods.com.evil.net",
            concat!("https://nexusmods.com", "@evil.net"),
            concat!("https://evil.net", "@nexusmods.com"),
            "https://nexusmods.com:444/", "http://nexusmods.com", "about:blank",
            "blob:https://nexusmods.com/id", "data:text/html,test",
        ] {
            assert!(!nexus_page(&Url::parse(address).unwrap()), "{address}");
        }
    }

    #[test]
    fn links_leave_hearth_only_over_https() {
        let secure = |address: &str| secure_link(&Url::parse(address).unwrap()).map(|url| url.to_string());
        assert_eq!(secure("https://example.com/a?b=1#c").as_deref(), Some("https://example.com/a?b=1#c"));
        assert_eq!(secure("http://example.com/a?b=1#c").as_deref(), Some("https://example.com/a?b=1#c"));
        assert_eq!(secure("HTTP://Example.com:443/").as_deref(), Some("https://example.com/"));
        for address in [
            "file:///C:/Windows/notepad.exe", "javascript:alert(1)", "data:text/html,test",
            "ftp://example.com/", "mailto:casey@example.com", "steam://run/1",
        ] {
            assert_eq!(secure(address), None, "{address}");
        }
    }

    #[test]
    fn sign_in_providers_are_browsable_but_never_link_sources() {
        for address in [
            "https://accounts.google.com/o/oauth2/auth", "https://appleid.apple.com/auth/authorize",
            "https://discord.com/oauth2/authorize", "https://steamcommunity.com/openid/login",
        ] {
            let url = Url::parse(address).unwrap();
            assert!(browsable_page(&url), "{address}");
            assert!(!embedded_page(&url), "{address}");
        }
        for address in [
            "http://accounts.google.com/", "https://evil.google.com/", "https://discord.com.evil.net/",
            concat!("https://discord.com", "@evil.net/"), "https://steamcommunity.com:8443/",
            "https://example.com/",
        ] {
            assert!(!browsable_page(&Url::parse(address).unwrap()), "{address}");
        }
    }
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
