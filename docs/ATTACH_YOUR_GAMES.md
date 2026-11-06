# Attaching the editor to your Bevy games

The editor can run inside any Bevy 0.19 game and show its live world: every
entity and component (editable when reflected), resources, states, every system
of every schedule in run order, a frame profiler, and the game's source code
with jump-to-definition. This page is the recipe, plus notes for the games in
`Rust_Bevy/` (from a read-only survey; none of them was changed).

## Recipe

1. In the game crate's `Cargo.toml` (the crate with `main.rs`):

   ```toml
   [features]
   editor = ["dep:editor"]

   [dependencies]
   editor = { path = "../../BevyEngineEditor/crates/editor", optional = true }
   ```

   Cargo resolves optional path dependencies even when the feature is off, so
   this line needs `BevyEngineEditor` next to the game. Keep it out of public
   release repos (or use a git dependency once the editor is on GitHub).

2. In `main.rs`, after `DefaultPlugins` and the game's plugins, before `run()`:

   ```rust
   #[cfg(feature = "editor")]
   if let Some(editor) = editor::EditorPlugin::attached_if_requested() {
       app.add_plugins(editor.with_source_dir(env!("CARGO_MANIFEST_DIR")));
   }
   ```

   In a builder chain, use a function plugin: `.add_plugins(attach_editor)` with
   `fn attach_editor(app: &mut App) { ...the lines above... }`.

3. Build with its own target dir (the editor adds Bevy features such as
   `bevy_remote` and `serialize`, which would otherwise rebuild Bevy in the
   game's normal target dir every time you switch):

   ```sh
   cargo run --features editor --target-dir target-editor -- --editor
   cargo run --features editor --target-dir target-editor -- --editor=overlay
   ```

   Without `--editor` (or `BEVY_EDITOR=1`) nothing changes, so scripted runs and
   tests stay untouched. `--editor` opens a second window; `--editor=overlay`
   draws the editor inside the game window and keeps the full frame rate (on
   Windows two windows halve it). Ctrl+Shift+E hides the panels.

4. Optional (recommended): the game's logs in the editor Console, and per-system
   timings in the Profiler, need the editor's tracing layer:
   `LogPlugin { custom_layer: editor::log_capture::capture_layer, .. }`.

Components show editable fields only if they `#[derive(Reflect)]` with
`#[reflect(Component)]`; the rest still appear with their name and size, and
the 📄 button jumps to their definition in the Code tab.

What you get: Hierarchy (all entities, labelled by their most telling
component), Inspector, Systems (every schedule in run order, with links to the
`fn` and to its `add_systems` line), Resources, States, Profiler (cost of each
system, with jump-to-code; the editor turns on Bevy's `trace` feature for this, time per
schedule, render passes on the GPU), Code (symbol search across the game's
workspace), pause/step of the game's virtual time, a free fly camera, and the
LLM API (`bevy-editor-mcp`), so Claude can inspect the running game too.

Set `BEVY_EDITOR_PORT` to move the attached editor's LLM API off the default
port 15702 (for example when a standalone editor already uses it).

## Import the game as an editor project

With the editor attached, `editor.import_project {"dir": "<folder>"}` turns the
game's live world into a new editor project (bring the game to the state worth
keeping first, e.g. a loaded level):

- names, transforms, hierarchy, lights, cameras, clear colour and ambient light
  become the editor's own components;
- meshes the game built in code are written as GLB files (`MeshAsset`), glTF
  scenes it loaded are copied (`GltfModel`), `StandardMaterial`s become
  `MaterialSpec`s (textures copied, or saved as PNG);
- the game's own components are kept as data (`ImportedData`, visible in the
  Inspector, readable by scripts), and `IMPORT.md` in the project lists each
  of them with the game functions that use it, plus what was not carried over
  (UI nodes, custom materials, physics colliders) and the game's resources;
- the game's source folders go into `project.ron` (`source_dirs`), so the
  imported project's Code tab still searches the game's code.

Open it with `bevy-editor --project <folder>`. The game's systems are Rust code
and don't come along; they keep running in the game itself.

## Notes per game

| Game | Insert in | Watch out for |
|------|-----------|---------------|
| **dmon-1-bevy** | `crates/dw-game/src/main.rs`, before `match app.run()` | Bevy is built with `default-features = false` and no `ui`: the editor adds `bevy_ui`/egui features (separate target dir!). `display_space` puts `CompositingSpace::Srgb` on every new camera, including the editor's (harmless). `control` exits on Escape: in two-window mode the editor window swallows keys, in overlay mode only the Game view passes them through. |
| **dungeonborne-bevy** | `crates/db_game/src/main.rs`, after `.add_plugins(DevToolsPlugin(dev))` (fn plugin) | HDR camera and `RenderAssetBytesPerFrame` limits; it is heavy, test in `--arena` and run one instance at a time. |
| **jade-cocoon-bevy** | `crates/jc-game/src/main.rs`, after the `ClearColor` insert, before `app.run()`; feature in `jc-game` only (jc-android compiles the same `main.rs`) | `display::fit_cameras` grabs **every** window camera without `display::Presents` and retargets it into the 4:3 picture, which would swallow the editor's cameras. One-line game-side fix: add `Without<editor_runtime::EditorOnly>` to its `ScreenCameras` query (all editor entities carry `EditorOnly`). |
| **capture-kit-bevy** | `crates/ck_game/src/main.rs`, after the `BaseToolsPlugin, StatusPlugin` line (fn plugin) | 3D third-person with `DistanceFog`; nothing special. |
| **palworld-bevy** | `crates/pw_game/src/main.rs`, after the same line as capture-kit | Same as capture-kit. |
| **s4league-bevy** | `src/main.rs` after `App::new()`'s plugins | Uses `set_error_handler(warn)`; skinned meshes with its own animation code. |

## Without changing the game

You can always browse a game's **code** without attaching it: start the editor
with `--source`, e.g.
`cargo run -p editor_app --release -- --source ../jade-cocoon-bevy` (repeatable).
The Code tab then has symbol search over that workspace (structs, components,
resources, plugins, every `fn`, and where each system is registered with
`add_systems`), syntax highlighting, and Open in VS Code.
For the live world, the editor has to be compiled into the game (Bevy has no
runtime plugin loading).
