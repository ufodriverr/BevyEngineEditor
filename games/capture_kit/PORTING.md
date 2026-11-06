# Porting Capture Kit into the editor

Capture Kit (`../../../capture-kit-bevy`, MIT / Apache-2.0, the owner's own kit)
runs inside BevyEngineEditor with its own Rust code. How it works in general:
[docs/GAME_CODE.md](../../docs/GAME_CODE.md).

Run it: `cargo run --bin capture-kit-editor` (the editor with the game built in)
or `cargo run --bin capture-kit` (the game alone).

## What changed in the game

1. `src/main.rs` became `src/lib.rs` with `CaptureKitPlugin`: the same plugins
   and resources `main()` added, without `DefaultPlugins` and avian's
   `PhysicsPlugins` (the editor and the player add those).
2. Two small binaries: `src/bin/editor.rs` and `src/bin/player.rs`.
3. `Cargo.toml` files for the editor's workspace (same Bevy 0.19.1 and avian
   0.7.0, so no second Bevy build).

Everything else (about 14,000 lines, 40 modules, its content RON files,
sounds and icons) is unchanged and its unit tests pass in the editor's
workspace.

## Editor gaps the port found (all fixed in the editor, not in the game)

| What happened | Fix in the editor |
|---|---|
| The game's 106 per-frame systems ran while editing | `add_game_plugins` gives each new per-frame system a "playing" condition |
| The world the game builds at start-up was wiped: the editor opened its startup scene after the game's Startup and cleared every scene object | that world is marked `GameSpawned`: kept by scene opening, not saved into scene files, still put back on Stop |
| The Game view rendered the default scene's camera, not the game's | a 3D camera spawned by game code becomes a game camera |
| The game's HUD covered the whole editor window, also while editing | the game's UI goes to its camera: it lives in the Game view and hides in the Scene view |
| A new project starts with a camera, sun and ground that clash with the game's own | the project's `scenes/main.scn.ron` is empty |
| Stop could not reset the game's resources | reflected game resources are restored on Stop; the Console lists the ones that aren't reflected |

## Still to do

- Derive `Reflect` on Capture Kit's resources (`Progress`, `GameLog`,
  `PlayerInput`, `Settings`, …) and on its gameplay components (`Player`,
  creatures, inventory), so Stop puts all of them back and the Inspector can
  edit them. Right now Stop restores positions and despawns what Play
  spawned, but HP, inventory and progress keep their play-time values.
- `content/` (creatures, items, recipes as RON) sits next to `assets/`; moving
  it into `assets/content` would show it in the editor's Assets tab.
- The game locks the cursor for mouse-look; in the editor that grabs the
  editor window while playing.
- Turn parts of the code-built world into editor scenes / prefabs (the
  importer, `editor.import_project`, can capture them).
