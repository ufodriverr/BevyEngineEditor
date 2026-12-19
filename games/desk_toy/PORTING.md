# Porting Desk Toy into the editor

Bevy's own `desk_toy` showcase example (bevyengine/bevy v0.19.1, MIT OR
Apache-2.0, see [CREDITS.md](CREDITS.md)) runs inside BevyEngineEditor with
its own Rust code: port #7. The Bevy logo with googly eyes can be dragged
(the pupils wobble with the drag); Space turns the window into a desk toy
(no decorations, always on top, transparent clear color, clicks pass
through everywhere but the logo) and back; a right click on the logo quits.
How it works in general: [docs/GAME_CODE.md](../../docs/GAME_CODE.md).

Run it: `cargo run --bin bevy-editor -- --project games/desk_toy` (the editor
loads the game's code and reloads it as you edit it) or `cargo run --bin desk-toy-player` (the game alone).

## What changed in the game

All in [crates/desk_toy/src/lib.rs](crates/desk_toy/src/lib.rs):

1. `main()` became `DeskToyPlugin`: the same calls without `DefaultPlugins`
   and `run()`. Its window settings moved to [project.ron](project.ron):
   the title is the project's `name`, and `transparent: true` (with macOS's
   `CompositeAlphaMode::PostMultiplied`) is `transparent_window: true`,
   which the player applies when it creates its window.
2. `Clone` + `Reflect` (`#[reflect(Resource)]` / `#[reflect(Component)]`) on
   its resources and components.

The game logic (about 330 lines) is unchanged.

## Editor gaps the port found (fixed in the editor, not in the game)

| What happened | Fix in the editor |
|---|---|
| The logo could not be dragged: `get_cursor_world_pos` takes `Single<(&Camera, &GlobalTransform)>`, which matched the editor's cameras too, so Bevy skipped it and the cursor never reached the world. The same thing turned the Scene camera in Alien Cake Addict | the editor's own cameras, grid and preview (`EditorView`) carry a disabling component (`HiddenFromGame`) while game code runs, from Play's first frame; the editor's per-frame systems run in `EditorUpdate`, after the game's `Update` |
| Space would have taken the decorations off the editor and kept it on top of every window | game code's changes to the `Window` are dropped in the editor with a warning naming the fields (`decorations, window_level`) |
| Off the logo, `update_cursor_hit_test` would have made the editor window click-through (only while its decorations were off, which no longer happens, but a game could set it directly) | the editor window always keeps `CursorOptions::hit_test` |
| The player had no way to create a transparent window | `project.ron`'s `transparent_window` |

Checked through the API with synthetic input: a drag of 150 x 80 screen
pixels moves the logo 204.9 x 109.3 world units (the game's 720 px high
window shown 527 px high: the cursor, the Game view scale and
`viewport_to_world_2d` agree); Space hides the instructions and clears to
transparent (black in the Game view, the editor window is not transparent),
with the warning `Game code changed the window's decorations, window_level`;
the editor window keeps its decorations, level and hit test; Stop puts the
logo back with no undo step.

The player (`cargo run --bin desk-toy-player`) creates its window transparent with
the project's title (read back through `--remote`).

## Still to do

- Seeing the desktop through the player's window, and clicking through it
  off the logo, needs a person at the computer (not checked).
