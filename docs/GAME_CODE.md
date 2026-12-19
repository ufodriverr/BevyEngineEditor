# Your game's Rust code in the editor

**New projects use the package layout of [RUST_SCRIPTING.md](RUST_SCRIPTING.md):**
the project folder is a cargo package (`Cargo.toml`, `src/lib.rs`, one file
per script) that Assets ▸ ➕ ▸ Rust Script makes, anywhere on disk. Start
there. The `games/*` layout below is for games inside the engine's own
workspace. Both kinds reload the same way, and everything on this page from
"Changing the code while the editor runs" on applies to both; what differs
for a project package (how it is built, the one restart when it opens) is in
[RUST_SCRIPTING.md, section 8](RUST_SCRIPTING.md#8-compiling-and-reloading).

A Bevy game written in Rust can live in an editor project and keep its code as
it is. The editor compiles the project's code and loads it while it runs, like
Unity does with a project's C# scripts: **save a `.rs` file, press Recompile,
and the running editor takes the new code in without closing** (the window,
the scene, the selection, the undo history and every open panel stay as they
are).

`games/capture_kit` is a complete example: the open-source Capture Kit game,
ported with three small changes (see its
[PORTING.md](../games/capture_kit/PORTING.md)). `games/arena_test` goes the other way: its
level, fighters, camera and HUD are an editor scene of the engine's components
(`CharacterController3d`, `ThirdPersonCamera`, `Collider3d`, `HudBar`…) plus the game's own
reflected ones, and its Rust systems drive them (what that needed from the engine:
[GAPS.md](../games/arena_test/GAPS.md)).

## Layout

```
games/my_game/
  project.ron              name, startup scene
  assets/                  what the game loads (the editor's Assets tab)
    scenes/main.scn.ron    scenes made in the editor (can be empty)
  crates/my_game/
    Cargo.toml             [lib] crate-type = ["rlib", "cdylib"]
    src/lib.rs             pub struct MyGamePlugin;   (what main() used to add)
                           editor_runtime::export_game!(MyGamePlugin);
    src/bin/player.rs      fn main() { player::run(project, my_game::add_game); }
```

- `crate-type = ["rlib", "cdylib"]`: the editor loads the game from the shared
  library (`cdylib`), the game's own player links it in (`rlib`).
- `export_game!(MyGamePlugin)` (a plugin, a tuple of plugins or a constructor
  call like `MyPlugin::new()`) is the library's entry point for the editor
  and gives the crate `pub fn add_game(app: &mut App)` for the player.
- The workspace builds `games/*/crates/*` together with the editor, so the game
  shares the editor's compiled Bevy (no second Bevy build).

Open the project with the stock editor, run the game on its own with its player:

```
cargo run --bin bevy-editor -- --project games/my_game
cargo run --bin my-game-player
```

The editor finds the game's crate by itself: the project folder's own
`Cargo.toml` or the first `crates/*/Cargo.toml` whose `[lib]` lists `cdylib`.

Bevy's state types over a game's state type count as the game's own:
`State<S>` / `NextState<S>` come back on Stop, and so do the state-scoped
markers (`DespawnOnExit(MyState::Splash)`…) on objects built at start-up.
The Play backups are hidden from every query, including Bevy's systems that
look at `Disabled` entities on purpose.

## Changing the code while the editor runs

Edit the game's Rust code anywhere: in the editor's Code tab, in your IDE, or
let an LLM do it. When a `.rs` file, a `Cargo.toml` or the `Cargo.lock` of the
project changes, the toolbar's **⟳ Recompile** button lights up and the status
bar says the code changed (`editor.game_code` state `changed`). **Recompile
(the button, File > Recompile Game Code, Ctrl+R, `editor.recompile`)** saves
the file open in the Code tab, builds the game's library in the background
(you keep working; the status bar counts the seconds) and then swaps it in
between two frames.

With **Edit > Preferences > Auto Recompile** on (`editor.preferences
{"auto_recompile": true}`; off by default, and yours, not the project's) a
saved file starts the build by itself.

What the swap does, in about a tenth of a second:

1. the scene's objects are written down as scene text;
2. the old code is taken out: its systems, resources, observers, reflected
   types and the world it built at start-up;
3. the new library is loaded, its plugins are built and its start-up systems
   run;
4. the scene's objects get their components back from the text, by type name.
   A new field takes its default, a removed field is dropped, a component whose
   type is gone becomes a "Missing" card (nothing is lost: it returns when the
   type does).

Unsaved changes of the scene stay unsaved changes, the selection stays
selected, undo and redo keep working.

- **While the game plays** a finished build waits for Stop ("Game code
  compiled: it loads when Play stops"; `editor.info` game_code.pending).
- **A compile error changes nothing**: the code that was loaded keeps running.
  The status bar says how many errors, the Console has rustc's messages with
  file and line, the Code tab marks the line ("Doesn't compile, line 36:
  mismatched types", Go to line), `editor.code_errors` lists them (kind
  "rust") and `editor.info` game_code.last_error has the summary.
- **Play is refused** while the code is compiling or failed to compile
  (`editor.play` says why).

### Fast and full builds

How long the build takes depends on what the edit changed:

| The edit | Build | Arena Test (3,500 lines) | Capture Kit (12,000 lines) |
|---|---|---|---|
| Bodies of systems, observers, helper functions and methods, a plugin's `build`, an `f32`/`f64` constant, comments | incremental | about 2 s | about 13 s (7 s with Fast code builds) |
| Anything that changes what the game's data *is*: a struct, enum or field, a derive or `#[reflect]` / `#[require]` / `#[component]` attribute, a function's signature, a new function, another kind of constant, a `Cargo.toml` | all of the game's crates | about 12 s | about 100 s (40 s) |

(Measured on Linux, on 4 cores that also rendered the editor in software;
the swap itself takes 0.05 to 0.4 s. On Windows 11, 2026-12-19, at the 2
cargo jobs `.cargo/config.toml` sets: Arena Test about 6 s for a body edit
and 20 to 24 s for a type edit, the sample project's 12 scripts about 4 s and
20 to 23 s (12 s at 8 jobs), the swap 15 to 60 ms. The time is
rustc's, so it grows with the size
of the crate that was edited. A game split into several crates rebuilds only the
edited one and those that depend on it.) The status bar says which kind it
is, and for a full build which files made it one: "Compiling game code (a
full build: its types changed in rules.rs)…".

**Edit ▸ Project Settings ▸ Fast code builds** (`fast_code_builds` in
`project.ron`) compiles the game's own crates unoptimized while they are
built for the editor: about half the build time, slower game code while
playing in the editor (the engine and the game's dependencies stay
optimized; the built game is not affected). Worth it for a big game.

The editor builds the game's crates for loading with a few flags of its own
(through a `RUSTC_WRAPPER`, cargo's settings stay as they are): no ThinLTO
between the crate's codegen units and no debug info, which makes the builds
shorter and the loaded library a tenth of the size. A panic in the game's
code still says its file and line; start the editor with
`BEVY_EDITOR_GAME_DEBUGINFO=1` to keep full debug info (line numbers inside
backtraces, a debugger).

The reason: Bevy keeps a component's layout, drop function, hooks and required
components for as long as the program runs. So every build of the game's code
gets an identity (a hash of the parts of the source that decide its types, see
`crates/editor/src/hot_reload/signature.rs`). The same identity means the same
types: the new library takes the old one's place and rustc's incremental cache
is used. A different identity means types that share nothing with the old
ones, which is what makes a changed struct safe to load into the running
editor, and costs a full build of the game's crates. Every `.rs` file under a
game crate's folder counts (`src/`, `build.rs`, files pulled in with
`#[path]` or `include!`).

Some function bodies and constants count as "data":

- what the engine keeps a pointer to: bodies in trait impls other than
  `Plugin` (`Default`, `Drop`, `Clone`…) and component hooks (functions that
  take a `HookContext` or a `DeferredWorld`);
- what those name: a helper function or an `f32`/`f64` constant used by a
  struct, an attribute, a trait impl or a hook (`const SIZE: f32` in
  `[f32; SIZE as usize]`, `fn fresh() -> Stats` called by `Default`).
  Constants are followed all the way, functions one step: the helpers of
  such a helper are ordinary code again. (After an edit to one of those
  deeper helpers, what the engine itself calls through the old library, a
  required component's constructor or a `Drop`, behaves as before until the
  next full build; File > Recompile Game Code From Scratch makes one.)
- `const fn`s, functions that declare items of their own and functions that
  call `configure_sets` (their text counts, what they name does not: the
  systems a plugin's `build` adds stay fast to edit).

A game whose plugins call `register_component_hooks`,
`register_required_components` or `register_disabling_component` gets a new
identity with every build (Bevy refuses those calls for a component that
already exists), so each of its edits is a full build.

**File > Recompile Game Code From Scratch** (`editor.recompile` with
`{"clean": true}`) builds under a new identity whatever changed: every type of the game is made anew (for the rare case that the
loaded code misbehaves in a way a fresh start would cure).

### What a reload can't do

- **The engine's own crates.** When the editor's crates or a dependency the
  editor itself is made of were rebuilt (you edited the engine, or `cargo
  update` moved Bevy), the library no longer fits the running editor: it is
  not loaded and the editor asks for a restart (`game_code.needs_restart`).
  The same goes for a crate outside the project folder that the game depends
  on by path and that an earlier library already brought in. A new
  dependency of the game alone (`rand`, `serde_json`…) is compiled into the
  game's library and loads like the rest.
- **Rendering set up by the game's plugins** in Bevy's render app (a custom
  render pass, a custom material's pipeline) is not loaded into the running
  editor, with a warning. It works in the built game and in an editor
  without hot reload (below).
- **Old libraries stay in memory** until the editor closes (Bevy holds
  pointers into them that nobody can list). A long session grows by the
  library's size with each reload (tens of megabytes). Their files in
  `<project>/.editor/hot` are removed as they are replaced (on Windows,
  which locks a loaded library, when the editor starts next).
- Hooks and required components a plugin registers on the *engine's*
  component types, and orderings between system sets, stay until the editor
  restarts even when the new code no longer asks for them.
- `static` variables of the game start fresh with every reload (each library
  has its own).
- `app.is_plugin_added::<P>()` answers for Bevy's default plugins as it does
  in the built game (the editor has them; adding one again is the same
  "plugin was already added" error). For any other plugin the editor
  happens to have (egui, the frame-time diagnostics, physics) the answer
  while loading into the running editor is "no", and a game that adds its
  own gets a second copy next to the editor's.
- A change to a type saved while the build is running is noticed when the
  build ends ("Game code changed while it was being built"): that library
  is not loaded and the build starts again.
- **`cargo build` in a terminal** compiles the game's crates without their
  identity, into the same files. The editor notices and builds them again
  (one full build). To check that the code compiles without that, use
  `cargo check`, or let the editor build and read `editor.code_errors`.

### Platforms

Hot reload links the editor against Bevy as a shared library
(`bevy/dynamic_linking`) so that the editor and the game's library share one
copy of the engine (a project package's editor shares the engine's two DLLs
instead, see [RUST_SCRIPTING.md](RUST_SCRIPTING.md#10-how-fast-it-is-and-why)). It was
developed on Linux and is tested there and on Windows 11 (2026-12-19: the
smoke test below passes on `games/arena_test`, on the sample project and on a
project made from a template). macOS is expected to work but is untested: if
the editor does not start or the game's library does not load there, use an
editor without hot reload (below) and please report it.

To check it on your machine, start the editor on a game and run the smoke
test, which makes each kind of edit to one of the game's source files, checks
what the editor did and puts the file back:

```
cargo run --bin bevy-editor -- --project games/arena_test
python tools/reload_smoke_test.py
```

`cargo run` and the editor's MCP launcher (`bevy-editor-mcp launch`) set the
library path for the editor. On Linux and macOS the built `bevy-editor` also
starts directly; on Windows a double-click on `target/debug/bevy-editor.exe`
needs the folder with `bevy_dylib-*.dll` (the build folder's `debug/deps`,
here `target-physics/debug/deps`) and the Rust toolchain's library folder
(`rustc --print target-libdir`) on `PATH`. The packaged build
(`--no-default-features`) and a project package's own editor need neither.

## Build Game

**Build Game** packages the game's own player binary with `project.ron` and
`assets/` (a project without Rust code ships the stock `bevy-player`).

The player that ships must not need the editor's shared libraries, so the
editor builds it on its own (`cargo build -p my_game --bin my-game-player`: a
statically linked Bevy with only the player's features) in a build folder of
its own, `target/standalone`, so that it and the editor's builds do not undo
each other. The first time that
is a build of Bevy and takes several minutes: the editor goes on working,
the status bar shows it, and Build Game finishes by itself when the player is
ready (`editor.info` build). Later builds only compile what changed.

## Without hot reload

An editor can also link a game's code in, as before: Recompile Game Code then
rebuilds that editor and restarts it into the new binary (same window, scene
and unsaved changes; a few seconds more than the build). Use it for a game
whose plugins set up rendering, or on a platform where the shared-library
build gives trouble.

Each game crate declares its own editor binary behind a feature, so that the
workspace's normal build does not link one editor per game:

```toml
[features]
own_editor = ["dep:editor_app"]

[[bin]]
name = "my-game-editor"
path = "src/bin/editor.rs"
required-features = ["own_editor"]

[dependencies]
editor_app = { path = "../../../../crates/editor_app", default-features = false, optional = true }
```

```rust
// src/bin/editor.rs
fn main() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    editor_app::game_editor!(project, my_game::add_game, "my-game-player");
}
```

```
cargo run -p my_game --bin my-game-editor --features own_editor
```

Building one package alone resolves Bevy's features for it alone: this is a
separate, statically linked build of Bevy (the first build takes as long as
the engine's). `game_editor!` links the game in when the editor is built
without hot reload, and loads the library like the stock editor otherwise.

## What the editor does with the game's code

The game's plugins are added through `add_game_plugins` (by the library the
editor loads and by the player's `add_game`), which then:

- **Fields that name files show as object fields** when the game marks them
  (`#[reflect(@editor_runtime::AssetField::Image)]` on a `String` field), and
  every `Entity` field does: see [COMPONENTS.md](COMPONENTS.md#object-fields).
- **Game code runs only in Play mode.** Every per-frame system the plugins add
  (First … Last and the fixed schedules) gets a "playing" run condition; the
  game's own ordering and sets stay as written. Startup systems still run
  once, so the world the game builds shows up in the Scene view. So do the
  game's states (`init_state`): their first entry happens at start-up, and a
  world built in `OnEnter(MyState::Default)` shows up while editing too.
  Nothing changes the state again until Play (the systems that would are
  waiting for it).
- **The game's start-up world is part of the editor.** What its Startup systems
  spawn is marked `GameSpawned`: it shows in the Hierarchy and Inspector, takes
  part in undo, is put back on Stop, and is kept when another scene opens, but
  it is not written into scene files (the game's code makes it again on every
  run). What you add in the editor is saved in the scene as usual.
- **Play / Stop like Unity.** At Play the editor copies the game's start-up
  objects and all its resources, using each type's `Clone` (or its
  reflection) through Bevy's `EntityCloner`. Stop puts back whatever changed,
  re-creates objects the game despawned, despawns what it spawned (objects,
  UI, sounds) and removes resources it inserted, so every Play starts from
  the same state. A type with neither `Clone` nor `Reflect` can't be copied:
  if it changed while playing, Stop names it in the Console ("derive Clone to
  fix"), and that one word is the fix. Unchanged objects aren't touched, so
  Stop stays fast. Physics: a body's motion (position, rotation, velocities)
  is put back; avian's own bookkeeping (collider-tree keys, island links) is
  never copied. An object the game despawned while playing comes back
  without its avian body and collider. It comes back with a new id: the
  game's reflected components and resources that remember it (a
  `Game { player: Option<Entity> }`, a map keyed by entity) are pointed at
  the new one. The game's state (`State<MyState>`) is put back as well.
- **Input and the cursor, like Unity's Game view.** Play gives the game the
  keyboard and mouse; Escape (the game sees it too, e.g. for its pause menu)
  or a click on an editor panel takes them back, and a click on the game
  returns them. Without the focus the game gets no input and can't lock or
  hide the cursor, so mouse-look can't trap you in the editor.
- **Quitting.** When the game quits while playing (`AppExit`, a "Quit Game"
  button), Play stops and the editor stays open.
- **The game's reflected components** become scene components (category
  "Game"): Inspector, Add Component, saved with scenes. A type only needs
  `#[derive(Reflect)]` with `#[reflect(Component)]` (or `Resource`): Bevy's
  `reflect_auto_register` (on in the editor's build) registers it, no
  `register_type` call. Field types need `Reflect` too; a crate without
  Bevy can derive it from `bevy_reflect` behind a feature (Capture Kit's
  `ck_core`), and fields that can't be reflected (function pointers) take
  `#[reflect(ignore)]`. Such a field is not part of what Stop puts back,
  so each Play makes the game's scene components again from their saved
  fields: an ignored field starts every Play at its default (the
  component's own `Default` with `#[reflect(Default)]`, else the field
  type's), like a Unity script's private field. Objects the game's code
  built at start-up keep the state that code gave them. State the game
  only adds while playing takes
  `#[reflect(Component, LiveState)]` instead: the Inspector shows it
  read-only, but it is not a scene component (never saved, not in Add
  Component). Tables shared by several scenes go into data assets
  (`app.register_data_asset::<T>()`, [DATA_ASSETS.md](DATA_ASSETS.md)). A
  scene made with the game's components still opens in the stock editor: they
  show as Missing cards and are saved back unchanged.
- **Scene gizmos** (Unity's `OnDrawGizmos`). The game's per-frame systems
  wait for Play, but drawing helpers for the Scene view should run while
  editing: add them with `app.add_scene_gizmos(my_system)` (also from inside
  a game plugin) and draw with `Gizmos<SceneGizmos>`. They render on the
  editor's camera only: not in the Game view, not in the packaged game.
  Capture Kit draws its herds (world.ron `spawns`) as rings on the ground
  this way.
- **glTF scenes the game spawns** (`WorldAssetRoot`, the old `SceneRoot`)
  are one object each, like an imported model: the Hierarchy names it after
  its file ("tile", "alien"), a click on any part selects it, and the parts
  Bevy builds from the file are not saved or restored as scene data.
- **Its camera and UI.** A 2D or 3D camera the game spawns becomes a game
  camera: it renders in the Game view (full window in the player) and the
  game's Bevy UI goes to it, so the HUD lives inside the Game view and hides
  in the Scene view. A 2D camera's size is measured against the project's
  window (`project.ron`'s `window_width` / `window_height`): Bevy's one unit
  per pixel shows the same area in the Game view as in the game's window, at
  any Game view size. A game whose cameras are all 2D opens in the 2D Scene
  view, where its sprites can be clicked, moved and framed.
- **The Game view is the game's window, scaled**, as Unity's Game view at
  a fixed resolution: the project's window height (`project.ron`; or the
  aspect menu's fixed resolution) at the view's aspect, scaled to fit. The
  game's UI is laid out for that window, so it looks as the player will see
  it at any view size. While the game's `Update` (and `FixedUpdate`, state
  transitions) runs, its `Window` is that window (720 high for a 1280x720
  project) and the cursor is in its pixels, relative to the view's corner
  (`None` outside it). So a UI scaled from the window height
  (`UiScale = height / 1080`), a tooltip at the cursor, a nameplate at
  `Camera::world_to_viewport` and a world bounded by `window.size()` work as
  in the game's own window, and `viewport_to_world(cursor)` still aims
  right. A cursor warp lands on the same spot of the Game view and IME
  works. Fullscreen is a request: game code sends a `FullscreenRequest`
  (`engine::prelude`; Rhai's `set_fullscreen` sends the same), which the
  player applies to its window and the editor answers by maximizing the
  Game view (Stop restores the layout); a ported game that writes its
  `Window`'s `mode` itself gets the same. Other changes to the `Window`
  (resolution, title, decorations, minimize) do nothing in the editor,
  with a warning naming them; the player applies them. The game's own systems in `PostUpdate` and `Last` see that window
  too, and so do its `PreStartup` / `Startup` / `PostStartup` systems (they
  run once when the editor opens, before the Game view is laid out: the
  window is the project's window size at scale 1, with no cursor; a
  fullscreen switch there is ignored). Bevy's and the editor's systems in
  those schedules still see the real window: a schedule build pass puts the
  game's systems between an enter and a leave system and every other
  system before or after them, keeping the order the game and Bevy asked
  for. When the game orders systems of one schedule on both sides of one of
  Bevy's (`a.before(TransformSystems::Propagate)`, `b.after(..)`), they
  can't be kept together: that schedule stays as it was, with a warning,
  and its game systems see the editor window. `First` and `PreUpdate` are
  not covered.
- **Pointer events are in the game's pixels.** While the game runs in the
  Game view, Bevy's `Pointer<..>` events (their `pointer_location`, a
  drag's `distance` and `delta`, a move's `delta`) are measured in the
  game's window, as in the player, so Bevy's slider widget and a game's own
  drag code follow the pointer at any Game view size. (Bevy hit-tests the
  pointers in the real window first; the positions are mapped just before
  it turns them into events, and put back after.) UI code that measures a
  pointer against a camera's viewport subtracts
  `editor_runtime::game_code::GameWindowOrigin` first (zero in the player).
- **The editor's cameras are not the game's**, as a Unity game never sees
  the Scene view camera. While the game's code runs, the editor's cameras,
  grid and preview are hidden from its queries, so `Single<(&Camera,
  &GlobalTransform)>`, `Query<&mut Transform, With<Camera3d>>` and a
  despawn of `With<Camera>` work on the game's own cameras only (also in
  its `Startup`, `PostUpdate` and `Last` systems, see above).
- **Window settings** that only apply when the window is created
  (`transparent`) are the project's: `project.ron`'s `transparent_window`
  makes the player's window transparent. The editor's window never is (a
  transparent clear color shows black in the Game view), and a game can't
  make it click-through (`CursorOptions::hit_test` stays on).

## Instantiate, object pools, lines and sounds from Rust

What Unity games do with `Instantiate`, `ObjectPool<T>`, `LineRenderer` and
`AudioSource.PlayClipAtPoint` (details in [EFFECTS.md](EFFECTS.md)):

```rust
use editor_runtime::instantiate::{Instantiate, InstantiateCommandsExt, Instantiated, ObjectPool, ObjectPools, PoolFactory};
use editor_runtime::effects::{LineColor, LineRenderer, LineWidth};

// Instantiate: a primitive, a model or a prefab (copied whole; the result is
// the file's root object, components and children included). The entity is
// returned now and filled when the commands apply, this frame.
fn spawn_crate(mut commands: Commands) -> Result {
    let req = Instantiate::parse("prefabs/crate.scn.ron")?.at(Vec3::new(0.0, 1.0, 0.0));
    let root = commands.instantiate(req);
    Ok(())
}

// A model's parts load in the background: wait for its message.
fn on_ready(mut done: MessageReader<Instantiated>) {
    for m in done.read() { info!("{} is complete", m.root); }
}

// A pool of bullets: an `ObjectPool` on an object (in the scene, or spawned by
// code; it fills up to `prewarm` when Play starts or when it is added while
// playing). `get` takes a released object or makes one; `release` hides it
// (`InPool`). A `Lifetime` on the pooled objects releases them by itself.
fn fire(mut pools: ObjectPools, pool: Single<Entity, With<BulletPool>>) -> Result {
    let bullet = pools.get(*pool, Transform::from_xyz(0.0, 1.5, 0.0))?;
    // ... later
    pools.release(bullet)?;
    Ok(())
}

// Objects built in code instead of a prefab (Unity's createFunc).
fn make_pool(mut commands: Commands) {
    commands.spawn((
        Name::new("Tracer Pool"),
        ObjectPool { prefab: String::new(), prewarm: 16, max_size: 64 },
        PoolFactory::new(|world, e| {
            world.entity_mut(e).insert(LineRenderer { width: LineWidth::constant(0.02), ..default() });
        }),
    ));
}
```

- `World` functions for exclusive systems and commands:
  `editor_runtime::instantiate::{instantiate, pool_get, pool_release, pool_prewarm}`
  act at once (`games/arena_test`'s `fx.rs` uses them).
- Lines: change `LineRenderer::points` (or `color`, `width`); the mesh is
  rebuilt because the component changed. Trails: `TrailRendererState::clear()`.
- A one-shot sound at a point:
  `editor_gameplay::play_clip_at_point(&mut commands, assets.load("audio/boom.ogg"), position, 0.8)`.
- Released objects are hidden, not stopped: filter your systems
  `Without<InPool>` where a released object must not act.

## Porting checklist

1. `main()` becomes a plugin: everything after `App::new()` except
   `DefaultPlugins` (the editor and player add them, with the project's
   `assets/` folder) and avian's `PhysicsPlugins` (the editor's physics adds
   them; adding them twice panics).
2. Command-line flags: the editor's own flags (`--project`, `--port`…) reach
   the game too; parse the game's flags only in the player binary, or use
   defaults.
3. Paths: the game's `assets/` is the project's `assets/`.
4. Press Play, play a little, press Stop: the Console lists the game types
   that changed but can't be copied. Add `Clone` to their derive (and to the
   types of their fields). For editing them in the Inspector, derive
   `Reflect` with `#[reflect(Component)]`. A state type: derive `Reflect` and
   add `.register_type_mutable_state::<MyState>()` (Project Settings ▸
   Resources then shows the state, and an `Entity` a resource remembers is remapped on Stop
   only when that resource is reflected).
5. Nothing to do for the cursor or quitting: the editor's Game view focus
   keeps a cursor lock inside Play, and quitting stops Play.

## Start, play time and finding objects

All in `use engine::prelude::*;` (code: `crates/runtime/src/game_code.rs`,
`play.rs`, `scene_objects.rs`, `scene_switch.rs`).

**Start (Unity's `Start`) is the `Start` schedule with Bevy's `Added<T>`.**
`Start` is a schedule of the main loop between input / state transitions and
the fixed steps (`editor_runtime::play::Start`), so a start system runs
before an object's first `FixedUpdate` and `Update`, and what it inserts
with `Commands` is there for `Update` in the same frame. Every Play runs the
game's
per-frame systems as if for the first time, so a `Query<.., Added<T>>` sees
every object with a `T` at its first run in each Play (the first Play, the
next one after Stop, scene objects and what the game built at start-up),
once; objects spawned while playing, and the objects of a scene switched to,
once when they appear. Any `T`: your components or the engine's. A resume
from Pause is not a start. `Changed<T>` also counts everything as changed at
the first run of a Play. An observer `On<Add, T>` is not a Start: it also
fires while editing (adding the component in the Inspector).

```rust
#[system(Start)]
fn start_doors(mut doors: Query<(&Door, &mut Transform), Added<Door>>) {
    for (door, mut t) in &mut doors {
        t.translation.y = door.closed_height;
    }
}
```

**`PlayTime`** (Rhai's `play_time()`): game time since Play started, zero at
its first frame; Paused doesn't count, the time scale does, a scene switch
doesn't reset it. In the player it counts from the start.

```rust
#[system(Update)]
fn blink(play: Res<PlayTime>, mut lights: Query<&mut PointLight, With<Beacon>>) {
    let on = play.elapsed_secs() % 1.0 < 0.5;
    for mut light in &mut lights { light.intensity = if on { 2000.0 } else { 0.0 }; }
}
```

**`SceneObjects`** finds objects as Rhai scripts do: `find(name)` (the one
nearest the top of the hierarchy; a prefab instance's root, not its
wrapper), `named(name)` (every object of exactly that name),
`find_all(prefix)` (prefab instances count once), `with_tag(tag)`,
`child(root, "Arm/Hand")` (a name searches all descendants nearest first;
a path goes step by step), `name(e)`, `parent(e)` and `children(e)` as the
Hierarchy shows them (a model's glTF scene root is skipped). Scene objects
are the objects with a `Transform` or a UI `Node` that aren't the editor's.
Calls within one system run share one name index.

```rust
#[system(Update)]
fn follow_player(objects: SceneObjects, mut transforms: Query<&mut Transform>) {
    let (Some(player), Some(camera)) = (objects.find("Player"), objects.find("Main Camera")) else { return };
    let Ok(target) = transforms.get(player).map(|t| t.translation) else { return };
    if let Ok(mut cam) = transforms.get_mut(camera) { cam.translation = target + Vec3::new(0.0, 5.0, 8.0); }
}
```

**A reference to another object** (Unity's `public GameObject door;`) is a
field of type `Option<Entity>`: empty by default, shown in the Inspector as
an object field (pick it with ☉, or drop a Hierarchy row on it), saved with
the scene. Put Bevy's `#[entities]` on the field: with it the reference
follows its object when the scene is opened, switched to, put back by Stop
or undo, or instantiated as a prefab; without it a saved reference points
at a wrong object after loading. (A plain `Entity` field works the same but
has no default, so the component can't derive `Default`.) A reference to an
object the game's code spawns at start-up doesn't survive Stop; keep those
in code.

```rust
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct Lever {
    #[entities]
    pub door: Option<Entity>,
}

#[system(Update)]
fn pull(levers: Query<&Lever, Added<Lever>>, mut doors: Query<&mut Visibility>) {
    for lever in &levers {
        if let Some(door) = lever.door && let Ok(mut v) = doors.get_mut(door) {
            *v = Visibility::Hidden;
        }
    }
}
```

**`SceneSwitch`** (Unity's `SceneManager.LoadScene`): `request(path)`,
`reload()` (the running scene over, in the editor as it was when Play
started), `load_index(i)` (File > Build Settings order, 0 is the startup
scene; an index past the list is an `Err` naming the scenes),
`current_index()`, `scenes_in_build()`. The switch happens at the start of
the next frame; in the editor Stop returns to the scene you were editing.

```rust
#[system(Update)]
fn restart(keys: Res<ButtonInput<KeyCode>>, mut scenes: ResMut<SceneSwitch>) -> Result {
    if keys.just_pressed(KeyCode::KeyR) { scenes.reload(); }
    if keys.just_pressed(KeyCode::KeyN) { scenes.load_index(1)?; }
    Ok(())
}
```
