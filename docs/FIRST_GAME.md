# Your first game with Rust code

From nothing to a built game in a few minutes of work (plus the first build
of Bevy). You need the [Rust toolchain](https://rustup.rs) and this
repository; on Linux also
[Bevy's system packages](https://github.com/bevyengine/bevy/blob/main/docs/linux_dependencies.md).

## 1. Make the project

In the repository's folder:

```sh
cargo run --bin bevy-editor -- --new-game "My Game"
```

This creates `games/my_game/` and opens it in the editor:

```
games/my_game/
  project.ron                  name, start-up scene, window
  assets/                      scenes, models, textures, scripts, sounds
  crates/my_game/
    Cargo.toml
    src/lib.rs                 the game's code: a Spinner component, a system, the plugin
    src/bin/player.rs          the game on its own
  AGENTS.md                    notes for a coding agent working on this game
```

The status bar says "Compiling game code…" and then "Game code loaded". Next
time, open the project with
`cargo run --bin bevy-editor -- --project games/my_game`.

This page's game lives in the engine's workspace (`games/`), which suits a
game developed together with the engine. A project anywhere else on disk is
made with **File ▸ New Project…** (the Project Hub) and is described in
[RUST_SCRIPTING.md](RUST_SCRIPTING.md); its code reloads the same way.

## 2. Put something in the scene

- Right-click the Hierarchy ▸ 3D Object ▸ Cube (or GameObject ▸ 3D Object).
- With the cube selected: Inspector ▸ Add Component ▸ Game ▸ **Spinner**.
  That component is defined in `src/lib.rs`; its `speed` field is editable
  because the type derives `Reflect`.
- Ctrl+S saves the scene as `assets/scenes/main.scn.ron`, the project's
  start-up scene (a new project opens with a ground, a sun and a camera).

## 3. Play

Ctrl+P (or the ▶ button). The cube turns: the game's per-frame systems run
only while the game plays (its `Startup` systems run when the code is
loaded, so a world built in code shows up while editing too). Change `speed` in the Inspector while it plays to try values;
Ctrl+P again stops and puts the scene back as it was.

## 4. Change the code

Open `games/my_game/crates/my_game/src/lib.rs` in your editor of choice (or
in the editor's Code tab) and change what `spin` does, for example turn
around another axis:

```rust
transform.rotate_x(spinner.speed * std::f32::consts::TAU * time.delta_secs());
```

Save. The editor compiles in the background and, a few seconds later, says
"Game code reloaded". It did not close; the cube is still selected. Press
Play: it turns the new way.

Now add a field:

```rust
pub struct Spinner {
    /// Turns per second.
    pub speed: f32,
    /// Moves up and down this far while turning.
    pub bob: f32,
}
```

(and `bob: 0.0` in its `Default`). Save. This changes a type, so the build
is a full one of the game's crate (longer); afterwards the cube's Spinner
shows `bob` with its default and keeps the `speed` you set.

A typo? The Console shows rustc's error, the Code tab marks the line, and
the code that was loaded keeps running until the next build succeeds.

## 5. Let an LLM help

Start Claude Code (or another MCP client) in the repository's folder: the
`.mcp.json` there gives it the editor's tools. Ask for things like "add a
component that makes its object follow the mouse" or "build a small level out
of cubes and save it". It edits `src/lib.rs` (and has the editor recompile and load it), creates
objects through the editor's API, and takes screenshots to look at the
result; you keep arranging and tuning in the Inspector. `AGENTS.md` tells it
how the project works; [LLM_CONTROL.md](LLM_CONTROL.md) lists what it can do.

## 6. Build the game

File ▸ Build Settings… (Ctrl+Shift+B) ▸ Build. The first time, the editor
builds the game's own player on its own (a build of Bevy: several minutes,
in the background; the status bar says when it is done). The result is in
`games/my_game/build/<name>/`: the game's executable, `project.ron` and the
assets the scenes use.

Without the editor, `cargo run --bin my-game-player` runs the game from its project
folder.

## Where to go next

- [GAME_CODE.md](GAME_CODE.md): how the reload works, what makes a build
  fast or full, what the editor does with a game's plugins.
- [COMPONENTS.md](COMPONENTS.md): the engine's components and object fields.
- [SCRIPTING.md](SCRIPTING.md): Rhai scripts for small behaviours.
- [PHYSICS.md](PHYSICS.md), [UI_SYSTEM.md](UI_SYSTEM.md),
  [INPUT_SYSTEM.md](INPUT_SYSTEM.md), [AUDIO.md](AUDIO.md).
