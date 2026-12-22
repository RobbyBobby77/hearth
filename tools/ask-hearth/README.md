# Local model benchmark (paused)

In December 2026 we tested whether a small model on the player's PC could work
out where a game's mods go. It couldn't do that reliably, and training one of our
own is on hold. Ask Hearth now uses the AI service a player connects. That's
described under **Ask Hearth** in [ARCHITECTURE.md](../../ARCHITECTURE.md), and
nothing in this folder is part of the app.

The results and test cases stay here so a later attempt has something to compare
with. The code that ran them is at commit `261582f`, in
`crates/hearth-assistant/examples/baseline.rs`.

## Results on 19 December 2026

On 32 cases with a known target the stock model found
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
The checks were refined using these examples, so 48 more
[holdout cases](holdout.json) were written afterwards. The same stock model ran
them once, before any training, and did no better:

| Method, holdout cases | Correct folder / 32 | Wrong folder / 32 | Deferred / 32 | Correctly deferred / 16 | Bad suggestion / 16 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Stock Qwen, constrained choices | 8 | 9 | 15 | 14 | 2 |
| Qwen after Hearth checks | 4 | 0 | 28 | 15 | 1 |
| Path checks alone | 22 | 0 | 10 | 9 | 7 |

No trained model was ever scored. Keep the holdout cases out of any training
data.

The [per-case results](baseline.csv) for the first 48 come from sequential
requests on a Windows RTX 5080 with Ollama 0.40.21. They took 12.057 seconds combined,
including a 2.373 second first request. Median request time was 205 ms
(rounded). Another run with identical model choices took 10.316 seconds.
Timing excludes model download, tag lookup, scoring and the interface. First
loads can be much slower. Chat quality and end-to-end game support weren't scored.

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

Check out commit `261582f` first. It needs [Ollama](https://ollama.com/download)
and the repository's usual build tools. Start the helper in a separate PowerShell
window. It runs a dedicated server on 127.0.0.1 port 11439, with its own home and
model cache under `%LOCALAPPDATA%\hearth-build\ask-hearth`, so it never touches
your regular Ollama. Stop it with Ctrl+C.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File tools\ask-hearth\serve.ps1
```

The first time, download the model, about 2.68 GB. In a second window, run

```powershell
Invoke-RestMethod -Method Post -Uri http://127.0.0.1:11439/api/pull -ContentType application/json -Body '{"model":"qwen3.5:2b","stream":false}'
```

The model is stock Q8_0, with no training or adapters. The server must report
`qwen3.5:2b` with digest
`0689d44085e06d165161a8a9a1731344278cfb5aade63a3c3dbdb48ab54b130a`.
If the tag changes, the client refuses the new build. Treat a changed digest
as a new experiment. Parameters are temperature 0, seed 42, context 16,384,
thinking off and up to 256 output tokens.

Run the benchmark from the repo root. Progress goes to stderr. Standard output
contains a JSON report. Add `-- --holdout` to run the holdout cases instead.

```powershell
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'hearth-build\target'
cargo run --locked -p hearth-assistant --example baseline
```
