# Working in this repository (for coding agents)

This is the Bevy Engine Editor: a Unity-like editor for Bevy 0.19.1, the runtime its games use, and games made
with it. People and LLMs work on a game together: the person arranges scenes, tunes values in the Inspector
and previews; the agent writes Rust or Rhai code and can also drive the editor through its API.

## Layout

- `crates/editor` the editor (UI, tools, the remote API's methods); `crates/editor_app` its binary `bevy-editor`.
- `crates/runtime` (`editor_runtime`) what editor and games share: scene format, project, components.
- `crates/player` the stock game runner `bevy-player`; `crates/mcp` the MCP server and CLI `bevy-editor-mcp`.
- `crates/{physics,gameplay,game_ui,scripting,shaders,game_plugins}` engine features for games.
- `crates/engine` what a project's scripts `use` (`engine::prelude::*`), `crates/engine_macros` its attributes,
  `crates/engine_bevy` and `crates/engine_dylib` the two DLLs a project's own editor and scripts share.
- `games/<name>/` game projects inside this workspace: `project.ron`, `assets/`, `crates/<name>/` (the Rust code).
- `sample_project/`, `templates/` projects that are cargo packages of their own (`Cargo.toml`, `src/` with one
  file per script): what a user's project looks like (docs/RUST_SCRIPTING.md).
- `docs/` one guide per area; start with `docs/ARCHITECTURE.md`, `docs/RUST_SCRIPTING.md`, `docs/GAME_CODE.md`,
  `docs/LLM_CONTROL.md`.

## Building and testing

- Build and test through the whole workspace: `cargo build --workspace`, `cargo test --workspace`.
  Never `-p <crate>`: one crate alone resolves other Bevy features and rebuilds Bevy.
- `.cargo/config.toml` sets 2 build jobs; pass `--jobs <n>` for more. The first build is long (Bevy), later ones are not.
- On Windows start the dev editor with `cargo run --bin bevy-editor` or `bevy-editor-mcp launch`, not the
  `.exe` directly: it needs Bevy's shared library on `PATH` (docs/GAME_CODE.md, Platforms).
- After changing an `editor.*` method's help or parameters (`crates/api_spec`), regenerate the table in
  `docs/LLM_CONTROL.md` with `bevy-editor-mcp docs` (a test checks it).
- UI checks go through the editor's API (screenshots, synthetic input), not the real mouse or keyboard.

## Working on a game's Rust code with the editor open

The editor compiles a project's Rust code and swaps it in while it runs (docs/GAME_CODE.md; for a project
that is its own package, docs/RUST_SCRIPTING.md, sections 8 and 15).

1. Start it: `cargo run --bin bevy-editor -- --project games/<name>` (or the MCP tool `editor_launch`). A
   project that is its own package is handed to that project's own editor (built first when needed, same
   port): wait until `editor.game_code` says `mode: "hot_reload"`, `loaded: true`.
2. Edit the game's `.rs` files with your normal tools and save. The editor notices (`game_code.state` is
   `changed`) but builds only when asked, unless the person turned Auto Recompile on in Preferences.
3. Call the MCP tool `editor_recompile` (shell: `bevy-editor-mcp call recompile '{"wait": true}'`). It waits
   for the build and the reload and answers `result`: `loaded`, or `failed` with rustc's `errors` (file,
   line, message; the old code keeps running: fix, save, call again), or `pending` (the game is playing: the
   build loads at Stop). Without the wait, poll `editor.info` → `game_code` until `compiling` is false.

Do not run `cargo build` / `cargo run` for the workspace while the editor is open just to see whether the code
compiles: it rewrites the game's library files and costs the editor one full rebuild. Use `cargo check`, or
let the editor build and read `editor.code_errors`. If you changed the engine's own crates, the running
editor must be restarted (`game_code.needs_restart`).

Changing only function bodies reloads in seconds. Changing types (a field, a derive, a signature) takes a
full build of the game's crate; plan edits accordingly (make the data changes in one go).

## Making things a person can edit

- A component the person should see or tune: `#[derive(Component, Reflect)]` with `#[reflect(Component)]`
  (plus `Default`). It then appears under Add Component ▸ Game, in the Inspector, and is saved in scenes.
- Prefer scene objects with components over spawning everything in code: what the code spawns at start-up is
  shown but not saved in the scene; what is in the scene the person can move, duplicate and tune.
- Fields that name files or objects: `#[reflect(@editor_runtime::AssetField::…)]`, `Entity` (docs/COMPONENTS.md).
- Tables of values shared by scenes: data assets (docs/DATA_ASSETS.md).
- Small behaviours without a rebuild: Rhai scripts (docs/SCRIPTING.md).

## Driving the editor

`bevy-editor-mcp call <method> [json]` or the MCP tools; `editor.help` lists every method. Typical loop:
`info` → `scene_tree` / `find` → `spawn` / `set_component` / `set_transform` → `screenshot` → `play` →
`logs` → `stop` → `save_scene`. Scene-changing calls are undoable.

## Conventions

- Comments say why, in plain words; docs are updated with the code (the matching `docs/*.md`).
- Tests sit next to the code (`#[cfg(test)] mod tests`); a fix comes with a test where one is practical.
- `TODO.md` is what is open, `DONE.md` what was finished, `CHANGELOG.md` what changed for users.
- Ports of existing games copy mechanics, never a commercial game's assets, name or look.
