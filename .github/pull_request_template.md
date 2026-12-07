## What this changes

<!-- One or two sentences. Link the issue: Fixes #123 -->

## How I tested it

<!-- Paste the commands you ran and their results, with counts. -->

- [ ] `cargo test --workspace`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `npx svelte-check --threshold error` in `app/` (if the interface changed)
- [ ] `tests\e2e\run.ps1` (if installs, deploys, downloads or game folders are involved)
- [ ] Tests added or updated for this change

## AI assistance

- [ ] None
- [ ] Assisted (suggestions, small edits)
- [ ] Mostly generated

Tools used:

- [ ] I understand every line of this change and ran the checks myself.
- [ ] I followed the hard rules in [AGENTS.md](../AGENTS.md): no real user data in tests, game folders only through the deploy engine, no personal information or secrets.
