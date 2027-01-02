---
name: fix-a-problem
description: Find out why a modded game crashes, won't start, or shows a black screen or missing textures, or why a mod does nothing, and fix it one small step at a time. Use when something is wrong with the game that's open in Firefellow.
---

# Fix a problem with a modded game

Change one thing, then have the player try the game. Several changes at once hide what helped.

## 1. Get the facts

Call `get_setup` and `list_health` first. A health warning that fits the problem is the answer more often than anything else.

If you don't know when it started, ask one question: what did they change just before it broke? That's the best clue there is.

## 2. Match the problem

| What happens | Check first |
|---|---|
| Crash before or at the main menu | missing masters (`list_plugins`), a missing or outdated script extender or mod loader, the mod they added last |
| Crash while loading a save | mods removed since the save was made, missing masters |
| Crash in one place | mods that change that place, and the conflicts between them (`mod_details`) |
| Purple or missing textures, black screen | the mod those textures belong to: is it on, and does another mod overwrite its files? |
| A mod does nothing | is it on, does another mod overwrite its files, does it need a script extender, a mod loader or another mod, and is its plugin active? |
| It worked yesterday | a game update: script extenders, and mods built on them, need a matching version |

`recent_logs` shows problems Firefellow itself ran into, such as a failed install. It doesn't show the game's own crash logs.

Name a mod as the cause only if something you read points to it.

## 3. Fix it in this order

1. The fix Firefellow offers for a health warning (`apply_health_fix`).
2. Sorting the load order (`sort_plugins`), in games that have a plugin list.
3. Changing which mod wins a file conflict (`move_mod_priority`).
4. Turning off the mod you suspect (`set_mod_enabled`), so they can test without it.

If something is missing, name it and add a search button so they can find it.

## 4. When nothing points to a cause

Narrow it down with the player. First have them copy their profile, from the profile menu at the top, so the real one stays as it is. In the copy, turn off half the mods and start the game. If it still breaks, the cause is in the half that's on. Keep halving that part until one mod is left.

## Never suggest

- Deleting or moving files in the game folder by hand. Firefellow keeps track of what it put there and can take it out again.
- Reinstalling the game as a first step.
