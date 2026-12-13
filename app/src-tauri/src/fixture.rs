//! The desktop test harness (`tests/e2e`). `HEARTH_E2E_FIXTURE` names its
//! sandbox folder. Debug builds only: a release build refuses to start with
//! it set (see `lib.rs`), so nothing here can change what players run.

use std::ffi::OsString;
use std::path::PathBuf;

/// The variable the harness sets to its sandbox folder.
pub const VAR: &str = "HEARTH_E2E_FIXTURE";

/// The harness sandbox, when this debug build runs under the harness.
pub fn dir() -> Option<PathBuf> {
    dir_from(cfg!(debug_assertions), |name| std::env::var_os(name))
}

fn dir_from(debug: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if !debug {
        return None;
    }
    var(VAR).filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// Why this process must not start, if it is a release build launched by the
/// harness. A release build ignores the harness's redirects (the test Nexus
/// server, test credentials), so it would use the real keyring and Nexus API.
pub fn release_build_refusal() -> Option<&'static str> {
    release_build_refusal_in(cfg!(debug_assertions), std::env::var_os(VAR).is_some())
}

fn release_build_refusal_in(debug: bool, fixture_set: bool) -> Option<&'static str> {
    (!debug && fixture_set).then_some(
        "The end-to-end fixture requires a debug build of Hearth. \
         Build it with `cargo build` (without --release) and run the tests again.",
    )
}

/// Tests never touch the network. A caller about to make a request to a
/// public server asks this first; under the harness it logs and says no.
pub fn refuses_network(what: &str) -> bool {
    refuses_network_in(dir(), what)
}

fn refuses_network_in(fixture: Option<PathBuf>, what: &str) -> bool {
    let refused = fixture.is_some();
    if refused {
        tracing::info!(request = what, "e2e fixture: refused a network request");
    }
    refused
}

/// Stands in for the system clipboard under the harness, so a test run never
/// reads or replaces what the person running it copied. `None` means there is
/// no harness; `Some(None)` means the test left the clipboard empty.
pub fn clipboard_text() -> Option<Option<String>> {
    clipboard_text_in(dir())
}

fn clipboard_text_in(fixture: Option<PathBuf>) -> Option<Option<String>> {
    let fixture = fixture?;
    Some(std::fs::read_to_string(fixture.join("clipboard.txt")).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(value: Option<&str>) -> impl Fn(&str) -> Option<OsString> {
        let value = value.map(OsString::from);
        move |name| (name == VAR).then(|| value.clone()).flatten()
    }

    #[test]
    fn fixture_is_debug_only_and_needs_a_value() {
        assert_eq!(dir_from(true, env(Some("sandbox"))), Some(PathBuf::from("sandbox")));
        assert_eq!(dir_from(false, env(Some("sandbox"))), None);
        assert_eq!(dir_from(true, env(Some(""))), None);
        assert_eq!(dir_from(true, env(None)), None);
    }

    #[test]
    fn release_builds_refuse_to_run_under_the_fixture() {
        assert!(release_build_refusal_in(false, true).is_some());
        assert!(release_build_refusal_in(true, true).is_none());
        assert!(release_build_refusal_in(false, false).is_none());
    }

    #[test]
    fn network_is_refused_only_under_the_fixture() {
        assert!(refuses_network_in(Some(PathBuf::from("sandbox")), "test"));
        assert!(!refuses_network_in(None, "test"));
    }

    #[test]
    fn fixture_clipboard_reads_the_sandbox_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(clipboard_text_in(None), None);
        assert_eq!(clipboard_text_in(Some(dir.path().to_owned())), Some(None));
        std::fs::write(dir.path().join("clipboard.txt"), "copied").unwrap();
        assert_eq!(
            clipboard_text_in(Some(dir.path().to_owned())),
            Some(Some("copied".into()))
        );
    }
}
