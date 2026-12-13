//! The desktop test harness (`tests/e2e`). `HEARTH_E2E_FIXTURE` names its
//! sandbox folder. Debug builds only: a release build refuses to start with
//! it set (see `lib.rs`), so nothing here can change what players run.

/// The variable the harness sets to its sandbox folder.
pub const VAR: &str = "HEARTH_E2E_FIXTURE";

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_builds_refuse_to_run_under_the_fixture() {
        assert!(release_build_refusal_in(false, true).is_some());
        assert!(release_build_refusal_in(true, true).is_none());
        assert!(release_build_refusal_in(false, false).is_none());
    }
}
