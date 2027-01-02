---
name: game-setup
description: Set up a game Firefellow doesn't support yet, so its mods install, update and uninstall through Firefellow. Use when the player wants to add a game, when Firefellow says it doesn't support a game, or when a mod download came from a game Firefellow doesn't know.
---

# Set up a game Firefellow doesn't support

You end up with one setup that the player approves. It tells Firefellow where this game's mods go. After that Firefellow installs, backs up and removes the game's mods by itself, without you. So the setup has to work for this game's mods in general, not only for the one you looked at.

You only describe the setup. Firefellow checks it, the player decides, and Firefellow does all the file work.

## 1. Find the game

Call `find_games` with the game's name.

- `support` is `built_in`: Firefellow already knows this game. Stop, and tell the player to add it on the Games page.
- `support` is `experimental`: it was already set up this way. Go on only if the player wants to change that setup.
- `support` is `none`: go on with its handle.
- No match: call `choose_game_folder`.

## 2. Look at the game

Call `look_in_game_folder` with the handle and no folder. Read `findings` first. Firefellow worked them out from the real files, so trust them over what you remember about the game. Open another folder only if it could change your choice.

## 3. Look at a mod

A real mod is the best evidence. Unless the player already picked one, call `choose_mod_file` and ask for a typical mod for this game, not a mod loader or a tool. Then call `look_in_mod_file`. If it has a README or install notes, read them with `read_mod_text`.

If they have no mod yet, explain that one mod makes the setup much more reliable, and that they can download one from the game's Nexus Mods page first. If they'd rather go on without it, do that only when the findings leave little doubt.

Weigh the evidence in this order:

1. what the mod's own notes say
2. how the mod's files are packed
3. Firefellow's findings about the game
4. what you remember about the game

## 4. Pick the layout

| `layout` | Use it when | Also fill in |
|---|---|---|
| `bepinex` | Unity game. Its mods are `.dll` plugins for BepInEx, or are packed with a `BepInEx` folder. | |
| `melonloader` | Unity game. Its mods are `.dll` files whose notes ask for MelonLoader. | |
| `unreal_pak` | Unreal Engine game. Its mods are `.pak` files, sometimes with `.ucas` and `.utoc`. | `mods_folder`, usually `<Project>/Content/Paks/~mods` |
| `game_folders` | Mods are packed like the game's own folder. At the top they have folders the game has too, and files get added or replaced in them. | `folders`, with those names |
| `mods_folder` | The game loads every mod from one folder, such as `Mods`. | `mods_folder` |

`program` is the game's main `.exe`, usually the first one in `findings.programs`. Paths are relative to the game folder and use `/`.

A `.dll` mod for a Unity game needs either BepInEx or MelonLoader, and the two don't mix. Its notes say which. If they don't, and the game folder doesn't have either one, ask the player what the mod's page lists as a requirement.

## 5. Suggest it

Call `propose_game_setup`. Pass the mod's handle too, so Firefellow can try the setup on it. Fill in `nexus_domain` only if you saw it in this chat: it's the name after nexusmods.com/ in the game's address. An error like `Firefellow doesn't support the game "examplequest" yet` names it too: `examplequest`.

- If Firefellow finds a problem, it says what. Fix that one thing and suggest again. After three tries, stop and tell the player what's in the way.
- If the player says no, ask what looked wrong.

`why` is for the player. Say what you saw, not how sure you are.

## 6. After they approve

Firefellow adds a button that opens the game. Tell the player, in a few short steps:

1. Open the game with that button.
2. If the result says `loader_missing`, they need that mod loader first. Say its name and which download fits the game: 64-bit or 32-bit, and Mono or IL2CPP for Unity. They can install its archive in Firefellow like any mod.
3. Install one mod, turn it on, and start the game. Add more once that works.

Say once that this setup is experimental.

## When not to set it up

Say so plainly instead of suggesting a setup when:

- the game reads mods from outside its own folder, such as Documents or AppData
- the mods replace or patch the game's `.exe`, or come as a program to run
- every mod also has to be added to a list in one of the game's files
- every mod needs a folder of its own, and the game's mods are packed as loose files without one
- you still can't tell where mods go after looking at the game and at a mod

If `anti_cheat` lists anything, tell the player that mods can get them banned online. Go on only if they want mods for playing offline.
