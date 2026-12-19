# Arena Test (arena_test)

A test game: the base mechanics of a third-person arena shooter (movement and its feel, jump,
dodge roll, sprint, wall jump, three guns and a blade, hit detection, health and SP, knock-backs,
respawn) and one bot, ported into the Bevy Engine Editor to find out which tools the engine still
lacks. The findings are in [GAPS.md](GAPS.md).

It is not a copy of a game: the mechanics' code is adapted from the owner's `s4league-bevy`
(read-only), the level, models, numbers, names and HUD are this project's own. Nothing from that
project's `assets/` or from any extracted game data is used.

## Run it

- In the editor: `cargo run --bin bevy-editor -- --project games/arena_test` (the editor builds and
  loads the game's Rust code, and reloads it when a file here changes; it opens
  `scenes/arena.scn.ron`). Press **Play**. Click the Game view to give it the mouse; Esc gives it back.
- The game alone: `cargo run --bin arena-test-player`.
- A build: in the editor, File > Build Settings > Build (it packages the `arena-test-player` binary with
  `project.ron` and `assets/`).

An editor that has not loaded the game's code (one built without hot reload) shows the game's
components as "Missing" cards and saves them back unchanged.

## Controls

| Key | Action |
|---|---|
| WASD | move (forward is fastest, sideways 0.9, backward 0.75) |
| Mouse | look and aim (the fighter faces where the camera looks; shots go through the crosshair) |
| Left mouse | fire / blade: tap = 3-step combo, hold = heavy slash (knocks into the air), in the air = slam |
| Right mouse | zoom (Rail) |
| Space | jump; with only A or D held, or A / D pressed up to 0.15 s after it: dodge roll (15 SP, also in the air) |
| Space against a wall mid-jump | wall jump (the jump must have started while moving; 20 SP; chain it between the pillars and the walls) |
| W twice (tap, then hold), or Shift | sprint (needs 20 SP, drains SP, ends on releasing W or firing) |
| R | reload (an empty magazine reloads by itself) |
| 1-4, Q, mouse wheel | weapons: Rifle, Scatter, Rail, Blade; Q / wheel down = next, wheel up = previous |
| Gamepad D-pad up / down | camera distance |

All keys are input actions (Project Settings > Input), so they can be rebound there.

## The weapons (`ArenaRules` on the "Game Rules" object; every number is editable there)

- **Rifle**: automatic, a spread pattern that grows while you hold and resets after 0.5 s,
  damage falls off from 25 to 50 m, x2 on upper-body hits.
- **Scatter**: 5 pellets a shell, pushes the target back, short range.
- **Rail**: hold to charge (1.5 s), release to fire; a full charge does x2.5 and knocks the target
  into the air; reloads one round at a time; right mouse zooms.
- **Blade**: the combo and the heavy slash lunge forward; the heavy and the slam knock into the air.

Spawn protection lasts 2 s after a respawn (no damage taken, no attacks); dead fighters come
back after 3 s at the "Respawn"-tagged point furthest from their enemy. Falling below -20 m kills.

## The bot

`BotBrain` on the "Bot" object (skill 0..1, sight, when to take cover, how long to stay there).
It looks for the player every 0.2-0.5 s (line of sight), picks the weapon by range (blade up close,
scatter at mid-short, rifle mid, rail far when skill > 0.55), keeps the weapon's range band while
strafing, hops and rolls now and then, fires in bursts with a trailing, leading aim and a small
error, hunts the last seen spot for 2.5 s after losing sight, and runs to a `CoverPoint` object
hidden from the player when its HP drops below 35 % or its magazine is empty (reloads there, comes
out after 3 s or when flanked). It moves through one function, `bot::steer_to`, which follows the
NavMesh's path corners (the "NavMesh Surface" object; baked when Play starts until you press Bake on
it in the editor) and walks straight when there is no mesh.

## How the project is put together

| What | Where |
|---|---|
| The level, fighters, camera, HUD, rules | `assets/scenes/arena.scn.ron` (written by `_dev/build_level.py`; edit it in the editor from now on) |
| Input actions, tags | `project.ron` |
| The game's code | `crates/arena_test/src/` |

The scene uses the engine's components wherever one exists: `CharacterController3d` (the fighters'
movement and collision), `ThirdPersonCamera` (the camera, over the right shoulder, with aim
mode for the Rail), `CameraEffects` (listens for camera shake), `Collider3d` (the level), the `Tag`
"Respawn" (spawn points), `HudBar` / `HudText` / `HudImage` / `HudHitMarker` and `FloatingText`
damage numbers (the HUD), `ObjectPool`s of `LineRenderer` tracers and `MeshPrimitive` sparks,
each with a `Lifetime` that gives it back to its pool, raycasts through the engine's
`PhysicsQueries`, the bot's paths from `NavMeshSurface` / `NavMeshes`. The
game's own components (Inspector category "Game"): `ArenaRules`, `Fighter`, `PlayerControlled`,
`BotBrain`, `CoverPoint`, `HudSlot`, `FighterVisual`, `WeaponModel`, and `FighterStatus` (added while
playing: HP, SP, state, ammo, kills, readable with `editor.entity`).

Code, file by file (source = `s4league-bevy/src`):

| File | What | Ported from |
|---|---|---|
| `actor.rs` | `Actor`, the state machine `St` (move, sprint, dodge, wall jump, attack, reload, flinch, blow, down, stand up, dead), `Intent`, `actor_update`, guns' fire logic, landings | `game.rs` (`Actor`, `St`, `Intent`, `actor_update`, `jump`, `bound_cling`, `wall_contact`, `start_action`, `gun_logic`, `respawn`) |
| `guns.rs` | spread pattern, pellet ring, damage falloff | `weapons.rs` (`smg_pattern`, `REVOLVER_PELLETS`, `dropoff`) |
| `melee.rs` | blade attacks: hit volumes, timings, follow-ups, tap / hold | `weapons.rs` (`MeleeAttack`, `Volume`, `overlaps`, `follow_up`, `HOLD_TIME`) |
| `combat.rs` | shots (raycasts), swings, damage and reactions, kills, respawn | `fx.rs` (`resolve_shots`), `game.rs` (`resolve_swings`, `apply_hits`, `launch`), `rules.rs` (respawn wait) |
| `input.rs` | input actions to `Intent`, the Rail's zoom (the camera's aim mode), the camera facing the spawn after a respawn | `player.rs` (`input`, `camera` zoom) |
| `bot.rs` | the bot's brain | `bot.rs` (`think`, `Bot`, `turn_toward`, `ground_ahead`, `Rng`) |
| `hud.rs`, `fx.rs` | HUD values, hit marker, damage numbers, camera shake; tracers and sparks | new (the source drew the original game's HUD and effects) |
| `rules.rs` | the scene components | `data.rs` (`Tempo`, `WeaponStats`: same fields, own values) |

Unit tests: `cargo test -p arena_test`.
