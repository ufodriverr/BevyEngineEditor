# Porting Contributors into the editor

Bevy's own `contributors` showcase example (bevyengine/bevy v0.19.1, MIT OR
Apache-2.0, see [CREDITS.md](CREDITS.md)) runs inside BevyEngineEditor with
its own Rust code: port #6. Every author in the git log of the folder the
game was built in (`git log`, run where `CARGO_MANIFEST_DIR` points; without
it, 1000 "And Many More") is a Bevy logo sprite bouncing under gravity off
the window's edges (`window.size()`), with a seeded RNG for the bounce
heights; every three seconds the next one is highlighted and its name and
commit count shown. How it works in general:
[docs/GAME_CODE.md](../../docs/GAME_CODE.md).

Run it: `cargo run --bin bevy-editor -- --project games/contributors` (the editor
loads the game's code and reloads it as you edit it) or `cargo run --bin contributors-player` (the game alone).

## What changed in the game

All in [crates/contributors/src/lib.rs](crates/contributors/src/lib.rs):

1. `main()` became `ContributorsPlugin`: the same calls without
   `DefaultPlugins` and `run()`.
2. `Clone` + `Reflect` (`#[reflect(Resource)]` / `#[reflect(Component)]`) on
   its resources and components, except `SharedRng`: a `ChaCha8Rng` is
   neither `Clone` nor reflected.

`Cargo.toml` declares Bevy's `bevy_ci_testing` feature, which the code
checks with `cfg!`. The game logic (about 380 lines) is unchanged.

## Editor gaps the port found

None new. What it relies on, fixed while porting the earlier games:

- The window bounds: `window.size()` while the game runs is the game's
  window as the Game view shows it (`game_screen.rs`), so the bounds (max
  596 x 322 measured while playing) match what the 2D camera shows (the
  project's 720 px high window) at any Game view size. Before, they came
  from the 1600x900 editor window and the birds flew off the view.
- The selected name is a `game_text` in `editor.ui_find`.

Stop puts all 1000 sprites back where Startup placed them, adds no undo
step and leaves the scene unmodified. It warns that it could not put back
`SharedRng` (neither `Clone` nor `Reflect`): the RNG keeps its state across
Plays, so the bounce heights differ from one Play to the next. A game that
needs the same run every Play would make its RNG `Clone`.

## Measured

1000 moving sprites while playing (debug build): main world 5.4 ms, editor
UI 1.1 ms a frame; the rest of the 50 ms frame is Windows throttling the
unfocused window. The archetype count stays at 502 over Play / Stop cycles.
