# Porting Game Menu into the editor

Bevy's own `game_menu` showcase example (bevyengine/bevy v0.19.1, MIT OR
Apache-2.0, see [CREDITS.md](CREDITS.md)) runs inside BevyEngineEditor with
its own Rust code: port #4, the first game made of bevy_ui screens. A splash
screen, a main menu, settings screens with selectable options and a "game"
screen, driven by two state machines (`GameState`, `MenuState`), buttons
read through `Interaction`, state-scoped despawns (`DespawnOnExit`) and a
Quit button that writes `AppExit`. How it works in general:
[docs/GAME_CODE.md](../../docs/GAME_CODE.md).

Run it: `cargo run --bin bevy-editor -- --project games/game_menu` (the editor
loads the game's code and reloads it as you edit it) or `cargo run --bin game-menu-player` (the game alone).

## What changed in the game

All in [crates/game_menu/src/lib.rs](crates/game_menu/src/lib.rs):

1. `main()` became `GameMenuPlugin`: the same calls without `DefaultPlugins`
   and `run()`.
2. `Clone` + `Reflect` on its components and resources (`#[reflect(Component)]`
   / `#[reflect(Resource)]`), `Reflect` on both state types with
   `.register_type_mutable_state::<..>()`, and the two `Setting<T>` types
   registered.

The game logic (about 700 lines) is unchanged. `export_game!` in `lib.rs` is what the editor loads; `src/bin/player.rs` is the
game on its own (`src/bin/editor.rs` is only for an editor without hot reload).

## Editor gaps the port found (all fixed in the editor, not in the game)

| What happened | Fix in the editor |
|---|---|
| Synthetic clicks (`editor.ui_click`) on the game's buttons did nothing: bevy_picking reads only the `WindowEvent` copy of each input event winit writes, and synthetic input wrote only the specific messages | synthetic input writes both, like winit |
| Still nothing: bevy_ui's `Interaction` reads the `Window` component's cursor position, which only winit sets | while synthetic input is in use the window's cursor is the synthetic pointer for the frame: set after Bevy reads input, with change detection bypassed, and the OS value put back in PostUpdate, before bevy_winit compares the window with its cache (a change there would move the real cursor). The real cursor stayed put across every test |
| After Stop and a second Play the Bevy logo stayed over the menu: the splash screen, built at start-up, came back without its `DespawnOnExit(GameState::Splash)` (an engine type over the game's state, never registered for reflection, so the Play backup skipped it) | Bevy's state-scoped markers (`DespawnOnExit`, `DisableOnEnter`, `EnableWhen`…) over a game's state type are game data, like `State<S>` |
| Then the splash came back as an empty node: Bevy's despawn-on-exit system queries with `Allow<Disabled>`, so it despawned the editor's disabled backup of the splash too | the Play backups' `PlayBackup` marker is a disabling component of its own, registered when the editor plugin is built (queries take the default filters when first used), so only the editor's backup code sees them |
| In the Game view the menu was 1.4x bigger than in the game's 1280x720 window: its fixed-pixel UI was laid out for the view's 527 px | the Game view shows the game's window scaled: the game cameras' targets get the scale (view height / project window height) for bevy_ui's layout, and the game's `Window` reports that window while its code runs (`game_screen.rs`) |
| A script driving the menu had to know button positions, which change with the Game view's size | `editor.ui_find` lists the game's buttons (`game_button`, named by their text) and texts, so `ui_click {target: "Settings", role: "game_button"}` works at any size |
| The Hierarchy showed only the camera: the menu screens have no `Transform`, and only the All toggle listed other entities | bevy_ui nodes are scene objects in the Hierarchy, `editor.tree` and `editor.find` (one rule, `ops::is_scene_object`), listed after the 3D / 2D objects, like Unity's Canvas objects |

Checked through the API with synthetic input only, clicking the buttons by
their text, three rounds of: Play → the splash for a second → the menu
(without the splash) → Settings → Display → Low → Back → Back → Quit. Quit stops Play and the editor stays; after Stop
`DisplayQuality` is back to Medium, the splash is there again for editing, no
undo step was added and the scene is unmodified. New Game shows the game
screen with the picked quality ("quality: High - volume: Volume(7)") and
returns to the menu after five seconds.

## Still to do

- The sound settings screen was not clicked through (same code path as
  display quality).
