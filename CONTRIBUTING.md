# Contributing to Hearth

Thanks for helping. Hearth is a mod manager for Nexus Mods games, written in
Rust, Tauri 2 and Svelte 5. It changes files in people's game folders, so
changes have to be careful, tested and easy to review.

If you use an AI coding agent, point it at [AGENTS.md](AGENTS.md). It holds
the same rules in a form agents follow well.

## Before you start

- **Bugs:** open an issue with the bug template. Include your Hearth version
  (Settings → About) and, if you can, a problem report from Hearth. Never paste
  your Nexus Mods API key.
- **Security problems:** don't open an issue. Report them privately, as
  described in [SECURITY.md](SECURITY.md).
- **New features or games:** open an issue first, so we can agree on the
  approach before you spend time on it.
- **Small fixes** (typos, clear bugs with a test) can go straight to a pull
  request.

## Set up

Windows is the main platform:

- Stable Rust with the MSVC toolchain
- Node.js 22
- Visual Studio Build Tools with C++ support

For Linux, see [docs/linux-testing.md](docs/linux-testing.md).

Keep Rust build output outside folders that sync to the cloud, such as
OneDrive. Set `CARGO_TARGET_DIR` to a local folder, or use a local
`.cargo/config.toml`.

```powershell
cd app
npm ci
npx tauri dev
```

## Checks every change must pass

Run these from the repository root before you open a pull request:

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

If you changed the interface (`app/src`), also run this in `app/`:

```powershell
npx svelte-check --threshold error
```

If you changed anything that installs, deploys, downloads or touches a game
folder, run the Windows end-to-end tests. They drive the real app against a
fake game and a fake Nexus Mods API, and never touch your real games or data:

```powershell
cd tests/e2e; npm ci; cd ../..
$env:HEARTH_7ZIP = & .\tools\fetch-7zip.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File tests\e2e\run.ps1
```

Pass a suite name to run one suite, for example `tests\e2e\run.ps1 e2e-saves`.
Continuous integration also runs the Linux tests and a privacy check
(`tools/check-privacy.ps1`) on every push.

## Pull requests

- One change per pull request. Small pull requests get reviewed faster.
- Add or update tests for what you changed. A bug fix should come with a test
  that fails without the fix.
- Say what you tested and how. Paste the commands and their results.
- Keep unrelated formatting changes out of the diff.
- Write user-facing text in plain language that tells people what to do next.
  "Close Skyrim before switching profiles" beats "Error 32: sharing violation".
- Commit with your GitHub noreply email address, not a personal one.

## Adding a game

Game definitions live in `crates/hearth-games`. Every store id, install path
and mod folder needs a source: the Vortex extension it came from, the game's
store page, or a modding wiki. Follow the comments in `imported.rs` and
`community_imported.rs`. Open a game request issue first if you're not sure
which level of support a game needs.

## AI-assisted contributions

You're welcome to use AI tools. We do too. The rules:

- **Say so.** The pull request template asks whether and how you used AI.
- **Understand it.** You must be able to explain every line you submit.
- **Run it.** Run the checks above yourself. "The agent said it passes" isn't
  enough.
- **You own it.** You're responsible for the change, whoever typed it.
- **Keep it small.** Large, unreviewed, generated rewrites will be closed.
- **Check generated reports.** Don't file issues or security reports an AI
  wrote unless you've confirmed the problem yourself.

## Licensing

Hearth is free software under the GNU GPL, version 3 or later. By
contributing, you agree your contribution is licensed the same way.

- Vortex is also GPL-3.0. Porting its logic is fine, but credit it in the
  pull request and keep the credits up to date.
- Never copy code under a license that isn't compatible with the GPL.
- A new third-party library or tool must be added to the credits.

## Be kind

Assume good faith, keep feedback about the code, and help newcomers. Harassment
or personal attacks aren't welcome here.
