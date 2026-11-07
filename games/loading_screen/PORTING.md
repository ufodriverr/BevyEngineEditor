# Porting Loading Screen into the editor

Bevy's own `loading_screen` showcase example (bevyengine/bevy v0.19.1, MIT OR
Apache-2.0, see [CREDITS.md](CREDITS.md)) runs inside BevyEngineEditor with
its own Rust code: port #5. Keys 1 and 2 unload the current level and load
another (the animated fox, the Flight Helmet) through one-shot systems kept
in a resource (`SystemId`s); a loading screen on its own 2D camera
(`order: 1`, over the level's 3D camera) stays up until the glTF and its
dependencies are loaded and a system added to the render sub-app reports no
pipelines left to compile. How it works in general:
[docs/GAME_CODE.md](../../docs/GAME_CODE.md).

Run it: `cargo run --bin loading-screen-editor` (the editor with the game
built in) or `cargo run --bin loading-screen` (the game alone).

## What changed in the game

All in [crates/loading_screen/src/lib.rs](crates/loading_screen/src/lib.rs):

1. `main()` became `LoadingScreenPlugin`: the same calls without
   `DefaultPlugins` and `run()`.
2. `Clone` + `Reflect` (`#[reflect(Resource)]` / `#[reflect(Component)]`) on
   its resources and components; `LevelData` gets `Clone` only, since its
   `SystemId`s are not reflected.

The game logic (about 300 lines, including the render-world system) is
unchanged. Two small binaries: `src/bin/editor.rs` and `src/bin/player.rs`.

## Editor gaps the port found (fixed in the editor, not in the game)

| What happened | Fix in the editor |
|---|---|
| `editor.entity` showed every game camera's `Camera` as null, `set_component` on it failed and BRP `world.query` skipped it: Bevy registers `Range<f32>` (a `Viewport`'s `depth`) without serde type data, and the editor gives game cameras a viewport (the Game view) | `reflect_json::register_serde_gaps` registers it in the runtime (editor and player); cameras read and patch as JSON |

What worked without changes: the one-shot level systems run from the game's
Update systems while playing; cameras, lights and glTF scenes spawned while
playing render in the Game view, the 2D loading-screen camera composites over
the 3D level camera, and Stop removes them all; the render-sub-app system
runs as in the game.

Checked through the API with synthetic keys: while editing, the Game view
shows the start-up state ("Loading...", since Update systems wait for
Play); Play shows "Press 1 or 2"; 1 loads the fox, 2 the Flight Helmet
(each new level camera replaces the old one); Stop leaves `LevelReady`, the
two start-up cameras, no undo step and an unmodified scene.

## Still to do

- The loading screen between levels was too short to catch on a
  screenshot at the unfocused editor's frame rate.
