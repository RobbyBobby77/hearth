//! How Hearth fits into the desktop it runs on.
//!
//! On Linux: whether a tiling window manager arranges the window (Hearth then
//! drops its own window buttons and window dragging), whether the desktop
//! normally draws title bars itself (KDE), and the desktop's light/dark
//! preference and accent colour from the XDG settings portal, which KDE,
//! GNOME and the wlroots/Hyprland desktops provide. Elsewhere every field is
//! "no preference" and Hearth keeps its own look.

use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopView {
    /// A tiling window manager places the window: no minimize, maximize or drag.
    pub tiling: bool,
    /// The desktop usually draws title bars itself, so the native one fits best.
    pub native_title_bar: bool,
    /// "dark" or "light" when the desktop states a preference.
    pub color_scheme: Option<&'static str>,
    /// The desktop's accent colour as `#rrggbb`.
    pub accent: Option<String>,
}

/// Window managers that tile by default. Matched against the
/// colon-separated `XDG_CURRENT_DESKTOP` (and session name) entries.
const TILING_DESKTOPS: &[&str] = &[
    "hyprland", "sway", "i3", "niri", "river", "qtile", "bspwm", "dwm", "dwl", "awesome",
    "xmonad", "herbstluftwm", "leftwm", "spectrwm", "exwm", "miracle-wm", "scroll", "mango",
];

/// Sockets only a running tiling compositor sets.
const TILING_SOCKETS: &[&str] = &["HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "I3SOCK", "NIRI_SOCKET"];

const DESKTOP_VARS: &[&str] = &["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION"];

fn desktop_names(var: &impl Fn(&str) -> Option<String>) -> Vec<String> {
    DESKTOP_VARS
        .iter()
        .filter_map(|k| var(k))
        .flat_map(|v| v.split(':').map(|d| d.trim().to_ascii_lowercase()).collect::<Vec<_>>())
        .filter(|d| !d.is_empty())
        .collect()
}

/// True when a tiling window manager is running. `var` reads the environment.
pub fn is_tiling(var: impl Fn(&str) -> Option<String>) -> bool {
    TILING_SOCKETS.iter().any(|k| var(k).is_some_and(|v| !v.is_empty()))
        || desktop_names(&var).iter().any(|d| TILING_DESKTOPS.contains(&d.as_str()))
}

/// True on desktops whose own title bars are what their apps normally have.
pub fn prefers_native_title_bar(var: impl Fn(&str) -> Option<String>) -> bool {
    desktop_names(&var).iter().any(|d| d == "kde")
}

/// The portal's `color-scheme`: 1 prefers dark, 2 prefers light, 0 has no preference.
// Only the Linux portal reader calls this; the tests cover it everywhere.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn scheme_name(value: u32) -> Option<&'static str> {
    match value {
        1 => Some("dark"),
        2 => Some("light"),
        _ => None,
    }
}

/// The portal's `accent-color`: sRGB channels from 0 to 1. Anything outside
/// that range means the desktop has no accent colour set.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn accent_hex(r: f64, g: f64, b: f64) -> Option<String> {
    let channel = |c: f64| (c.is_finite() && (0.0..=1.0).contains(&c)).then(|| (c * 255.0).round() as u8);
    Some(format!("#{:02x}{:02x}{:02x}", channel(r)?, channel(g)?, channel(b)?))
}

/// The desktop as it is right now. May wait briefly on D-Bus, so call it off
/// the main thread.
pub fn current() -> DesktopView {
    let env = |k: &str| std::env::var(k).ok();
    if !cfg!(target_os = "linux") {
        return DesktopView::default();
    }
    #[allow(unused_mut)]
    let mut view = DesktopView {
        tiling: is_tiling(env),
        native_title_bar: prefers_native_title_bar(env),
        ..DesktopView::default()
    };
    #[cfg(target_os = "linux")]
    if let Some((scheme, accent)) = portal::appearance() {
        view.color_scheme = scheme;
        view.accent = accent;
    }
    view
}

#[tauri::command]
pub async fn desktop_appearance() -> DesktopView {
    tauri::async_runtime::spawn_blocking(current).await.unwrap_or_default()
}

/// Tells the UI when the desktop's light/dark mode or accent colour changes.
pub fn watch(app: tauri::AppHandle) {
    #[cfg(target_os = "linux")]
    portal::watch(move || {
        use tauri::Emitter;
        let _ = app.emit("desktop-changed", current());
    });
    #[cfg(not(target_os = "linux"))]
    let _ = app;
}

#[cfg(target_os = "linux")]
mod portal {
    use std::time::Duration;
    use zbus::blocking::{connection, Connection, Proxy};
    use zbus::zvariant::{OwnedValue, Value};

    const DEST: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const IFACE: &str = "org.freedesktop.portal.Settings";
    const NAMESPACE: &str = "org.freedesktop.appearance";

    fn session() -> zbus::Result<Connection> {
        // A portal that is still starting shouldn't hold up Hearth for long.
        connection::Builder::session()?
            .method_timeout(Duration::from_secs(2))
            .build()
    }

    fn proxy(conn: &Connection) -> zbus::Result<Proxy<'static>> {
        Proxy::new(conn, DEST, PATH, IFACE)
    }

    /// Variants can arrive wrapped once more (the old `Read` method does that).
    fn unwrap<'a>(value: &'a Value<'a>) -> &'a Value<'a> {
        match value {
            Value::Value(inner) => unwrap(inner),
            other => other,
        }
    }

    fn read(proxy: &Proxy<'_>, key: &str) -> Option<OwnedValue> {
        proxy
            .call::<_, _, OwnedValue>("ReadOne", &(NAMESPACE, key))
            // Portals before version 2 only have `Read`.
            .or_else(|_| proxy.call::<_, _, OwnedValue>("Read", &(NAMESPACE, key)))
            .ok()
    }

    pub(super) fn scheme_from(value: &Value<'_>) -> Option<&'static str> {
        match unwrap(value) {
            Value::U32(n) => super::scheme_name(*n),
            _ => None,
        }
    }

    pub(super) fn accent_from(value: &Value<'_>) -> Option<String> {
        match unwrap(value) {
            Value::Structure(s) => match s.fields() {
                [Value::F64(r), Value::F64(g), Value::F64(b)] => super::accent_hex(*r, *g, *b),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn appearance() -> Option<(Option<&'static str>, Option<String>)> {
        let conn = session().ok()?;
        let proxy = proxy(&conn).ok()?;
        let scheme = read(&proxy, "color-scheme").and_then(|v| scheme_from(&v));
        let accent = read(&proxy, "accent-color").and_then(|v| accent_from(&v));
        Some((scheme, accent))
    }

    pub fn watch(on_change: impl Fn() + Send + 'static) {
        std::thread::spawn(move || {
            // No session bus or no portal: nothing to follow.
            let Ok(conn) = Connection::session() else { return };
            let Ok(proxy) = proxy(&conn) else { return };
            let Ok(signals) = proxy.receive_signal("SettingChanged") else { return };
            for message in signals {
                let changed: Option<(String, String, OwnedValue)> = message.body().deserialize().ok();
                if changed.is_some_and(|(namespace, _, _)| namespace == NAMESPACE) {
                    on_change();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k| pairs.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone())
    }

    #[test]
    fn hyprland_and_other_tiling_managers_are_recognized() {
        assert!(is_tiling(env(&[("HYPRLAND_INSTANCE_SIGNATURE", "abc_123")])));
        assert!(is_tiling(env(&[("XDG_CURRENT_DESKTOP", "Hyprland")])));
        assert!(is_tiling(env(&[("XDG_CURRENT_DESKTOP", "sway:wlroots")])));
        assert!(is_tiling(env(&[("DESKTOP_SESSION", "i3")])));
        assert!(is_tiling(env(&[("NIRI_SOCKET", "/run/user/1000/niri.sock")])));
    }

    #[test]
    fn floating_desktops_are_not_tiling() {
        assert!(!is_tiling(env(&[("XDG_CURRENT_DESKTOP", "KDE")])));
        assert!(!is_tiling(env(&[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")])));
        assert!(!is_tiling(env(&[("HYPRLAND_INSTANCE_SIGNATURE", "")])));
        assert!(!is_tiling(env(&[])));
    }

    #[test]
    fn only_kde_asks_for_the_native_title_bar() {
        assert!(prefers_native_title_bar(env(&[("XDG_CURRENT_DESKTOP", "KDE")])));
        assert!(!prefers_native_title_bar(env(&[("XDG_CURRENT_DESKTOP", "GNOME")])));
        assert!(!prefers_native_title_bar(env(&[("XDG_CURRENT_DESKTOP", "Hyprland")])));
    }

    #[test]
    fn portal_values_are_read_as_the_spec_defines_them() {
        assert_eq!(scheme_name(0), None);
        assert_eq!(scheme_name(1), Some("dark"));
        assert_eq!(scheme_name(2), Some("light"));
        assert_eq!(scheme_name(7), None);
        assert_eq!(accent_hex(1.0, 0.478, 0.239).as_deref(), Some("#ff7a3d"));
        assert_eq!(accent_hex(0.0, 0.0, 0.0).as_deref(), Some("#000000"));
        // Out of range means "no accent colour set".
        assert_eq!(accent_hex(-1.0, -1.0, -1.0), None);
        assert_eq!(accent_hex(0.5, f64::NAN, 0.5), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn portal_replies_are_unwrapped_like_dbus_sends_them() {
        use zbus::zvariant::Value;
        // `ReadOne` returns the value itself; the older `Read` wraps it once more.
        let scheme = Value::U32(1);
        assert_eq!(portal::scheme_from(&scheme), Some("dark"));
        let wrapped = Value::Value(Box::new(Value::Value(Box::new(Value::U32(2)))));
        assert_eq!(portal::scheme_from(&wrapped), Some("light"));
        assert_eq!(portal::scheme_from(&Value::from("dark")), None);

        let accent = Value::from((0.2078f64, 0.5176f64, 0.8941f64));
        assert_eq!(portal::accent_from(&accent).as_deref(), Some("#3584e4"));
        let wrapped = Value::Value(Box::new(Value::from((1.0f64, 0.478f64, 0.239f64))));
        assert_eq!(portal::accent_from(&wrapped).as_deref(), Some("#ff7a3d"));
        assert_eq!(portal::accent_from(&Value::from((-1.0f64, -1.0f64, -1.0f64))), None);
        assert_eq!(portal::accent_from(&Value::U32(3)), None);
    }
}
