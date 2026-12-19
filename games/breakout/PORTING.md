# Porting Breakout into the editor

Bevy's own `breakout` showcase example (bevyengine/bevy v0.19.1, MIT OR
Apache-2.0, see [CREDITS.md](CREDITS.md)) runs inside BevyEngineEditor with
its own Rust code: port #3, the first 2D game (a `Camera2d`, sprites, a 2D
mesh ball, a UI scoreboard, an observer that plays a sound). How it works in
general: [docs/GAME_CODE.md](../../docs/GAME_CODE.md).

Run it: `cargo run --bin bevy-editor -- --project games/breakout` (the editor
loads the game's code and reloads it as you edit it)
or `cargo run --bin breakout-player` (the game alone).

## What changed in the game

All in [crates/breakout/src/lib.rs](crates/breakout/src/lib.rs):

1. `main()` became `BreakoutPlugin`: the same calls without `DefaultPlugins`
   and `run()`.
2. The example's `stepping` helper (a debug overlay for Bevy's
   `bevy_debug_stepping` feature) is left out: the editor has Pause and Step.
3. `Clone` + `Reflect` (`#[reflect(Component)]` / `#[reflect(Resource)]`) on
   its components and on `Score`; `CollisionSound` gets `Reflect` only (with
   `Clone` its `sound.clone()` would have meant the resource instead of the
   handle; reflection copies it just as well).

The game logic (about 420 lines) is unchanged. `export_game!` in `lib.rs` is what the editor loads; `src/bin/player.rs` is the
game on its own (`src/bin/editor.rs` is only for an editor without hot reload).

## Editor gaps the port found (all fixed in the editor, not in the game)

| What happened | Fix in the editor |
|---|---|
| The game's `Camera2d` was ignored: only 3D cameras became game cameras, so the Game view had nothing to show | 2D cameras are adopted too (`GameCamera::two_d`); switching a camera between 2D and 3D sets Bevy's render graph explicitly |
| Bevy's 2D default (one unit per pixel of the window) would have cropped the game in a Game view smaller than its window | a game camera's window-dependent size is measured against the project's window (`GameResolution` from `project.ron`): the Game view shows the whole 1280×720 arena at any size |
| The Scene view could not show sprites (they only draw through Bevy's 2D render path) and had no 2D navigation | the 2D Scene view (toolbar's 2D button): the editor camera becomes a `Camera2d`; pan by dragging, zoom toward the cursor, XY grid scaled to the zoom, X/Y move handles, F frames the XY extent. A scene whose cameras are all 2D opens in it |
| Clicking a sprite selected nothing (picking ray-cast meshes only) | in 2D the topmost object whose bounds contain the click is picked, tested in its own space (scaled and rotated sprites pick exactly) |
| Bricks and walls were all listed as "Collider" (the first game component) | an unnamed object is named after its most specific game component, the one on the fewest objects: "Brick", "Wall" |
| The Game view's "▶ Playing" and focus hint covered the game's score in its top-left corner | they moved into the Game view's bar, right-aligned |

Checked through the API with synthetic input only: the project opens in the
2D Scene view framed on the arena; clicks select a brick, the paddle, a wall
and the ball; dragging the paddle's X handle moves it by exactly the dragged
distance (one undo step, undone cleanly). During Play the Game view shows the
arena and the scoreboard; with the ball aimed at the bricks four broke (score
4); Stop brings back all 56 bricks, score 0 and the ball's start position,
with the scene unmodified.

## Still to do

- At very low frame rates the ball can pass through a wall in one frame (the
  game's own collision check is per frame, as in the original example).
