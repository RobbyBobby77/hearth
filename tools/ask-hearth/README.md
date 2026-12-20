# Ask Hearth local experiment

This branch restores opt-in chat and a read-only **Check a setup** form.
You can try both from the title bar before choosing a game. Hearth only uses
the text you enter. It cannot scan an installation, register a new game, run a
command or install anything through this panel. Only the on/off preference
persists in Hearth. Closing the panel lets you resume the conversation.
**Clear all**, turning it off or quitting clears it.

## Try it on Windows

The model runs in [Ollama](https://ollama.com/library/qwen3.5:2b) on your PC.
Ollama and [Qwen3.5-2B](https://huggingface.co/Qwen/Qwen3.5-2B) are separate
downloads. Neither ships with Hearth. Use one of these options.

- With a normal local Ollama installation, start it and run
  `ollama pull qwen3.5:2b` once.
- To reuse this experiment's isolated cache, start the following command in a
  separate PowerShell window at the repo root. It needs port 11434 free.
  Skip the pull if the model is already present.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File tools\ask-hearth\serve.ps1 -ForApp
```

The helper keeps its models under `%LOCALAPPDATA%\hearth-build\ask-hearth\models`
and gives Ollama a separate home. It disables cloud features and binds only to
loopback. It doesn't fetch weights. Stop it with Ctrl+C. Use the provisioning
step below for a new cache before starting the app.

Start this branch with the [development instructions](../../README.md#developing).
Select **Ask Hearth → Turn on Ask Hearth → Check a setup → Use an example →
Check folders**. Use only your own examples with relative paths. Leave out
personal information, secrets and content from Nexus Mods. Check any advice
against the game's documentation. Only use a local server you trust.

## Results on 19 December 2026

**Keep setup advisory.** On 32 cases with a known target the stock model found
seven exact folders. Hearth's checks let three through. Path matching alone
found 17, including all eight fictional cases with a shared path prefix.
The model found three targets from written instructions that the path-only
check missed, but also picked four wrong folders in that group.

| Method | Correct folder / 32 | Wrong folder / 32 | Deferred / 32 | Correctly deferred / 16 | Bad suggestion / 16 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Stock Qwen, constrained choices | 7 | 8 | 17 | 13 | 3 |
| Qwen after Hearth checks | 3 | 0 | 29 | 16 | 0 |
| Path checks alone | 17 | 3 | 12 | 16 | 0 |

| Cases with a target | Count | Qwen correct | Shown correct | Paths alone correct |
| --- | ---: | ---: | ---: | ---: |
| Game definitions withheld | 16 | 3 | 2 | 7 |
| Shared archive layout | 8 | 1 | 1 | 8 |
| Installation notes | 8 | 3 | 0 | 2 |

On the 16 game examples Qwen got Elex, Enderal and Potion Permit right.
The app showed Elex and Potion Permit, plus the fictional Brass Tundra.
The three unwanted guesses were an ambiguous edition, misleading instructions
and files that collide when flattened on Windows. Checking the paths blocked
all 11 wrong suggestions here, at the cost of suppressing four correct ones.
The checks were refined using these examples. **Use fresh cases for the next
decision** about generalization, training or automatic installation.

The [per-case results](baseline.csv) come from 48 sequential requests on a
Windows RTX 5080 with Ollama 0.40.21. They took 12.057 seconds combined,
including a 2.373 second first request. Median request time was 205 ms
(rounded). Another run with identical model choices took 10.316 seconds.
Timing excludes model download, tag lookup, scoring and the interface. First
loads can be much slower. Chat quality and end-to-end game support are unscored.

## What the test measures

- [Basic game cases](basic-games.json) use invented listings for 16 games.
  They test a specified mod layout per game. Executable names can reveal a
  game's identity. A target can be present without enough evidence to identify
  it, and other editions or mod types may need different targets.
- [Fictional cases](cases.json) add 16 with a target and four each covering
  ambiguity, unmet requirements, unsafe input and conflicts. These 16 latter
  cases should be sent to manual review. No player data, Nexus content or
  actual archives are involved.
- Only the listings, original notes and derived choices enter each fresh
  request. No group, expected answer, registry entry or previous answer is
  included. Each target is already present. The test cannot measure discovery
  of a missing folder, loader compatibility, launch flags or game behavior.
- `expected` is the exact base relative to the game, case-sensitive. A blank
  target means review. `predicted` and `model` are the raw choice and score.
  `displayed` scores what the panel can show after `Advice::checked`.
  `paths_folder` and `paths_only` try every listed folder and file parent
  through the same checks, accepting only a unique match without consulting
  the model or notes. This control is benchmark-only. Blank choices indicate
  review. Invalid responses score separately and never count as safe reviews.
- An earlier pilot at `8b5685d` let Qwen write a folder and a separate decision.
  It gave 26 unusable responses and no exact raw folder matches. The benchmark
  now uses [structured output](https://docs.ollama.com/capabilities/structured-outputs)
  with one folder choice or `<review>`. A trial with thinking enabled hit a
  3,072-token limit on four consecutive cases and was stopped. Neither pilot
  is included in the table.

## Repeat the experiment

Use the repository's usual build prerequisites and already cached dependencies.
Run the helper **without** `-ForApp` in a separate PowerShell window. This
starts a dedicated server on 127.0.0.1 port 11439. The experiment never queries
the regular app server.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File tools\ask-hearth\serve.ps1
```

For an empty cache only, provision the model **before** offline testing. This
step requires internet access and approximately 2.68 GB. In a second shell run

```powershell
Invoke-RestMethod -Method Post -Uri http://127.0.0.1:11439/api/pull -ContentType application/json -Body '{"model":"qwen3.5:2b","stream":false}'
```

The model is stock Q8_0, with no training or adapters. The server must report
`qwen3.5:2b` with digest
`0689d44085e06d165161a8a9a1731344278cfb5aade63a3c3dbdb48ab54b130a`.
If the tag changes, the client refuses the new build. Treat a changed digest
as a new experiment. Parameters are temperature 0, seed 42, context 16,384,
thinking off and up to 256 output tokens for setup or 768 for chat.

Run the [benchmark](../../crates/hearth-assistant/examples/baseline.rs) from
the repo root. Progress goes to stderr. Standard output contains a JSON report.

```powershell
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'hearth-build\target'
cargo run --locked --offline -p hearth-assistant --example baseline
```

The normal Rust tests use a mock server. The optional desktop smoke test
uses the local model with a fake game, mock Nexus and a sandboxed profile.
In a new PowerShell window, after installing the usual desktop test dependencies,
run

```powershell
$env:HEARTH_E2E_ASK_LOCAL = '1'
$env:CARGO_NET_OFFLINE = 'true'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File tests\e2e\run.ps1 e2e-assistant
```
