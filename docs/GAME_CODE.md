# Your game's Rust code in the editor

A Bevy game written in Rust can live in an editor project and keep its code as
it is, like Unity compiles a project's C# scripts into the editor. The project
builds its own editor binary (the editor with the game's plugins built in) and
its own player binary. `games/capture_kit` is a complete example: the
open-source Capture Kit game, ported with three small changes (see its
[PORTING.md](../games/capture_kit/PORTING.md)).

## Layout

```
games/my_game/
  project.ron              name, startup scene
  assets/                  what the game loads (the editor's Assets tab)
    scenes/main.scn.ron    scenes made in the editor (can be empty)
  crates/my_game/
    Cargo.toml
    src/lib.rs             pub struct MyGamePlugin (what main() used to add)
    src/bin/editor.rs      editor_app::run(project, |app| { app.add_game_plugins(MyGamePlugin); })
    src/bin/player.rs      player::run(project, |app| { app.add_game_plugins(MyGamePlugin); })
```

The workspace builds `games/*/crates/*` together with the editor, so the game
shares the editor's compiled Bevy (no second Bevy build). Run the editor with
`cargo run --bin my-game-editor`, the game with `cargo run --bin my-game`.

## What the editor does with the game's code

`app.add_game_plugins(MyGamePlugin)` adds the plugins and then:

- **Game code runs only in Play mode.** Every per-frame system the plugins add
  (First … Last and the fixed schedules) gets a "playing" run condition; the
  game's own ordering and sets stay as written. Startup systems still run
  once, so the world the game builds shows up in the Scene view.
- **The game's start-up world is part of the editor.** What its Startup systems
  spawn is marked `GameSpawned`: it shows in the Hierarchy and Inspector, takes
  part in undo, is put back on Stop, and is kept when another scene opens, but
  it is not written into scene files (the game's code makes it again on every
  run). What you add in the editor is saved in the scene as usual.
- **Play / Stop like Unity.** Stop puts back every scene value (transforms,
  lights, reflected components), despawns what the game spawned while
  playing, and restores the game's **reflected resources** to their values at
  Play. Resources and components that are not reflected keep their play-time
  values; the Console lists the resources once (derive `Reflect` and
  `register_type` to fix).
- **The game's reflected components** become scene components (category
  "Game"): Inspector, Add Component, saved with scenes.
- **Its camera and UI.** A 3D camera the game spawns becomes a game camera:
  it renders in the Game view (full window in the player) and the game's Bevy
  UI goes to it, so the HUD lives inside the Game view and hides in the Scene
  view.

## Porting checklist

1. `main()` becomes a plugin: everything after `App::new()` except
   `DefaultPlugins` (the editor and player add them, with the project's
   `assets/` folder) and avian's `PhysicsPlugins` (the editor's physics adds
   them; adding them twice panics).
2. Command-line flags: the editor's own flags (`--project`, `--port`…) reach
   the game too; parse the game's flags only in the player binary, or use
   defaults.
3. Paths: the game's `assets/` is the project's `assets/`.
4. Derive `Reflect` (+ `#[reflect(Component)]` / `#[reflect(Resource)]` and
   `register_type`) on the components and resources that hold game state, so
   the Inspector can edit them and Stop can put them back.
5. Cursor grabbing on the primary window grabs the editor's window in Play.
