# Porting Capture Kit into the editor

Capture Kit (`../../../capture-kit-bevy`, MIT / Apache-2.0, the owner's own kit)
runs inside BevyEngineEditor with its own Rust code. How it works in general:
[docs/GAME_CODE.md](../../docs/GAME_CODE.md).

Run it: `cargo run --bin bevy-editor -- --project games/capture_kit` (the editor
loads the game's code and reloads it as you edit it)
or `cargo run --bin capture-kit-player` (the game alone).

## What changed in the game

1. `src/main.rs` became `src/lib.rs` with `CaptureKitPlugin`: the same plugins
   and resources `main()` added, without `DefaultPlugins` and avian's
   `PhysicsPlugins` (the editor and the player add those).
2. `editor_runtime::export_game!(CaptureKitPlugin)` in `lib.rs` (what the editor
   loads) and a small binary, `src/bin/player.rs` (the game on its own; `src/bin/editor.rs`
   is only for an editor without hot reload).
3. `Cargo.toml` files for the editor's workspace (same Bevy 0.19.1 and avian
   0.7.0, so no second Bevy build).
4. `Clone` added to the derive of the 21 state types Stop listed (rosters,
   missions, menus, HUD frames, the sound mixer…) and of two field types:
   one word each.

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
| Stop could not reset the game's state: none of its 52 resources and 106 components is reflected, so the second Play had no creatures (the roster still listed the first Play's) and the player started where the last Play ended | at Play every game object and resource is copied with its `Clone` (Bevy's `EntityCloner`, into disabled backups); Stop puts back what changed and names the types it couldn't copy |
| Copying everything also copied avian's bookkeeping: the backups shared collider-tree slots with the originals and avian panicked on the next Play | only a body's motion is copied; avian's own components stay with the original |
| The first Play counted as an edit (the scene showed as modified) | adopting the game's camera is derived data, not an undo step |
| Mouse-look locked the cursor in the editor window as soon as Play started; typing in an editor field moved the player | Game view focus like Unity's: the game gets input and may lock the cursor only while it has the focus (Play or a click on it; Escape or a click elsewhere takes it back) |
| "Quit Game" in its menu would have closed the editor | a game quitting while playing stops Play |
| The Inspector showed its components by name only | every component and resource derives `Reflect` (+ `#[reflect(Component)]` / `#[reflect(Resource)]`; the field types too, ck_core's behind its `reflect` feature); Bevy's auto-registration does the rest. Health, Stamina, Brain, Inventory… are live-editable while playing and Stop puts them back |
| Stop serialized the objects the game spawned while playing, only to despawn them (and warned about their run-time material handles) | the partial restore despawns objects the target scene doesn't have first |
| The packaged game crashed at start: the player loaded its startup scene in `Startup`, which cleared the world the game had just built | the player loads it in `PostStartup` after that world is marked `GameSpawned`, like the editor |
| Its herds are data (world.ron `spawns`), invisible while editing, and game systems can't draw while editing | `add_scene_gizmos` (Unity's `OnDrawGizmos`): `creatures::draw_herds` draws each herd as a ring on the ground in the Scene view. The herds stay in world.ron: its progression check needs them |
| Its HUD was 1.7x too big in the Game view (`UiScale` from the editor window's size: 0.83 instead of 0.48), nameplates (`world_to_viewport`) sat 300 px right and 97 px below their creatures, tooltips the same distance from the cursor | the Game view is the game's window, scaled: while its code runs the `Window` reports that window (the project's height at the view's aspect) and a cursor relative to the view, and the game cameras' viewports start at the window's corner (`game_screen.rs`) |
| The packaged game found its `content/` tables only through its source folder | `content/` moved to `assets/content/`: packaged with the assets, listed in the Assets tab, editable in the Code tab |

## Still to do

- Not reflected: `Db` (the content tables, `Arc<GameData>`), and
  `Step::setup` (a function pointer, `#[reflect(ignore)]`).
- An object the game despawns while playing (a harvested node) comes back on
  Stop without its avian body and collider.
- Turn parts of the code-built world into editor scenes / prefabs (the
  importer, `editor.import_project`, can capture them).
