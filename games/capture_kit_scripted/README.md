# Capture Kit slice (BevyEngineEditor project)

A small slice of the owner's Capture Kit (`capture-kit-bevy`, MIT/Apache) rebuilt inside BevyEngineEditor to find
editor gaps: an island with a shader sea, a third-person player, three wild creatures built from the kit's
primitive body data, melee, orb capture with the kit's formula, gathering, orb crafting, a text HUD and a
day/night cycle. Work stopped early (the owner changed direction); the gap list is in [FEEDBACK.md](FEEDBACK.md).

## Status

Built and saved: `assets/scenes/island.scn.ron` (startup scene in `project.ron`). Played once briefly: creatures
wander and a Kindlet attacks, the camera follows, the HUD status line updates. Everything else below is written
but **not yet verified in play**; the editor crashed on Stop (see FEEDBACK.md) right after the first run, and the
HUD / colour fixes in `player.rhai` made after that have not been run.

## What is in it

| Path | What |
| --- | --- |
| `assets/scenes/island.scn.ron` | Island (grass + sand cylinders, a hill), sea plane with `shaders/sea.wgsl`, sun, sky colour, linear fog, Player, 2 trees, rock, crystal, Fluffin / Mossnut / Kindlet instances, orb + hidden shelf, 5 particle emitters, 8 HudTexts, World manager |
| `assets/prefabs/` | `Tree`, `Rock` (Blender glTF + collider + `node.rhai`), `Crystal` (cones), `Wild_Fluffin`, `Wild_Mossnut`, `Wild_Kindlet` (CharacterController3d + `creature.rhai` with per-species params, body from primitives) |
| `assets/scripts/player.rhai` | Camera-relative movement, sprint/stamina, jump, camera orbit + follow, melee (creatures by cone, nodes by raycast), orb aim/throw, crafting, inventory, party, experience, whole HUD |
| `assets/scripts/creature.rhai` | Stats from level (kit formulas), wander / notice / flee / fight, hit flash, damage, defeat drops, capture chance + 1-3 shakes, respawn |
| `assets/scripts/orb.rhai` | Reused dynamic-body orb (scripts cannot spawn): throw, hit detection, hold + shake, park |
| `assets/scripts/node.rhai` | Trees / rocks / crystals: hits give wood, fibre, stone, spark shards; break and grow back |
| `assets/scripts/world.rhai` | Day/night: sun angle and strength, sky / ambient / fog colour, clock on the HUD |
| `assets/shaders/sea.wgsl` | Vertex waves, deep-to-shallow colour, shore foam band, fresnel, sparkles |
| `assets/models/` | `tree.glb`, `rock.glb` from `tools/make_models.py` (Blender headless) |
| `assets/sfx/`, `assets/ui/icons/` | Copied from the kit (icons unused: no HUD image component) |
| `tools/` | `rpc.py` (JSON-RPC helper), `build_island.py`, `build_creatures.py`, `build_actors.py` (how the scene was built through the API) |

## Controls (as scripted)

| Key | Action |
| --- | --- |
| W A S D | Move relative to the camera |
| Shift | Sprint (8 stamina / s) |
| Space | Jump (8 stamina) |
| Left mouse / F | Attack; hit trees, rocks, crystals |
| Q | Hold to see the capture chance, release to throw an orb |
| C | Craft a Capture Orb (1 Spark Shard, 2 Stone, 1 Wood) |
| Arrow keys | Turn / tilt the camera (scripts get no mouse movement) |
| N | Skip 3 hours |
| F6 / F7 / F8 | Debug: auto-run, auto-sprint, face the nearest creature (synthetic input cannot hold keys) |

## Play it

In the editor: open `scenes/island.scn.ron`, press Play (save first: Stop crashed once). The packaged build
(`editor.build`) was not tried.
