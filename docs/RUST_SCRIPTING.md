# Scripting in Rust

Game code is real Rust with Bevy's API, as Unity's game code is C#. You write
plain Bevy code in your own code editor (VS Code with rust-analyzer gives
autocomplete), save, press Recompile in the editor's toolbar, and a few
seconds later the editor runs it: components in Add Component and the
Inspector, systems in Play, compile errors in the Console. The built game runs the same code. Rhai scripts still work as an
optional extra ([SCRIPTING.md](SCRIPTING.md)).

Code: `crates/runtime/src/project_code.rs` (the project's files),
`crates/editor/src/game_build.rs` (compiling and reloading),
`crates/engine` (what scripts import), `crates/engine_macros` (the attributes).

## 1. What you need

- **Rust**, installed with rustup (https://rustup.rs). The editor runs `cargo`
  and `rustc` from `PATH`.
- **A code editor.** VS Code with the rust-analyzer extension is suggested:
  open the project folder and it works like any Rust project. Cursor or any
  other editor also work (Edit ▸ Preferences ▸ External Script Editor).

Never written Rust? [Section 18](#18-new-to-rust-the-first-hour) explains
the starter script line by line and the rules behind the usual first errors.

What a script is:

- one `.rs` file in the project's `src/` folder, a module of the project's crate;
- it holds components (`#[derive(Component, Reflect)]`, Unity's MonoBehaviour
  fields) and systems (`#[system(Update)]`, Unity's `Update()`);
- `src/lib.rs` has one `mod` line per script, so cargo compiles it;
- all scripts together are one cargo package, compiled as one crate;
- `use engine::prelude::*;` at the top gives Bevy's prelude and the engine.

## 2. Your first script

1. Open your project in the editor: start `bevy-editor.exe`. Without
   `--project` it shows the **Project Hub** (Unity Hub's start screen): your
   recent projects, the ones bundled with the editor, **Open Other…** and
   **New Project…**. Double-click a project, or make one from a template (a
   template with the **Rust** tag already has scripts, which the first open
   compiles; "Third Person (Rust)" is a small game to start from, see
   [section 19](#19-templates-the-third-person-demo)). From inside the editor, File ▸ Open Project… and File ▸ New
   Project… go back to the hub.
2. In the Assets panel, click ➕ ▸ 📜 **Rust Script** (or right-click the
   📜 Scripts folder ▸ Create Rust Script…). Type a name, e.g. `Spinner`, and
   press **Create**. The editor writes `src/spinner.rs` with a `Spinner`
   component and a system that turns every object that has one, and adds
   `mod spinner;` to `src/lib.rs`. A project without code gets its cargo
   package first (`Cargo.toml`, `src/lib.rs`, `src/bin/`). The status bar says
   "Created src/spinner.rs with the component Spinner: press Recompile in
   the toolbar (Ctrl+R) when its code is ready."
3. Nothing compiles while you write. The toolbar's **⟳ Recompile** button
   (right of Scene view / Game view) turns yellow, with "scripts changed"
   next to it: make more scripts, write their code, and press it (or
   **Ctrl+R**) when the code is ready. A project's first build covers the
   window with **Building your project**, the time and the crates compiled
   so far: nothing of the project can be used until its own editor is
   built. Every compile after that shows in the button's place (a spinner
   and **Compiling 0:03**) and at the right end of the status bar, and the
   editor stays usable. The Console gets one line, not one per second.
   The first build against an engine folder compiles the engine's own crates
   once: 13 min 22 s measured (2 cargo jobs). Every build after that, for
   every project, reuses them.
4. When the build is done the editor restarts by itself, where you were
   (same scene, camera, window, unsaved changes). The status bar shows
   **✔**. On a new empty project (engine already compiled), the component was
   in Add Component 16.7 s after Create.
5. Make a cube: GameObject ▸ 3D Object ▸ Cube. Drag `spinner.rs` from the
   Scripts folder onto it (or Inspector ▸ Add Component ▸ Game ▸ Spinner).
   The Spinner card shows its `speed` field; hover the field name to see its
   doc comment.
6. Press ▶ Play. The cube turns. Press ⏹ Stop: the scene comes back as it was.
7. Double-click `spinner.rs`: it opens in VS Code. Change `rotate_y` to
   `rotate_x` and save. Back in the editor the Recompile button is yellow:
   press it. It shows **Compiling 0:03**, then the editor restarts in about
   a second with the new code (a few seconds from the press for a small
   project). If you went back to VS Code meanwhile, the status bar shows
   **⟳ Reloading when you return** and the restart waits for you.

## 3. The project folder

```
my_game/
  project.ron              yours: Project Settings
  assets/                  yours: scenes, models, Rhai scripts …
  Cargo.toml               yours: the package (the editor keeps two lines in it, see section 11)
  Cargo.lock               the engine's lock, copied in (see section 11)
  src/lib.rs               yours: `pub fn plugin(app)` and one `mod` line per script
  src/spinner.rs           yours: a script
  src/bin/editor.rs        yours (3 lines): the editor with your code built in
  src/bin/player.rs        yours (3 lines): the game on its own
  .vscode/settings.json    written once: VS Code ignores target/, .editor/, build/
  .gitignore               the editor adds /target/, /.editor/, /build/, /.cargo/config.toml
  .cargo/config.toml       this computer: written by the editor before every build
  .editor/                 this computer: build record, deleted files, reload data
  target/release/          this computer: editor.exe (0.5 MB) and the engine's DLLs
  build/                   Build Game's output
```

Keep `.cargo/`, `.editor/`, `target/` and `build/` out of version control
(the `.gitignore` lines do that). `.cargo/config.toml` holds the absolute
path of the shared build folder, so it differs per computer; the editor
writes it again whenever it is not what it wants, so don't edit it.

## 4. A script file, explained

A complete small script: an object that bobs up and down.

```rust
use engine::prelude::*;

/// Moves the object up and down while playing.
#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct Bobber {
    /// How far it moves up and down, in meters.
    pub height: f32,
    /// Full cycles per second.
    pub speed: f32,
    /// Where it was at Start. Runtime state: not shown, not saved.
    #[reflect(ignore)]
    start_y: f32,
}

impl Default for Bobber {
    fn default() -> Self {
        Self { height: 0.5, speed: 1.0, start_y: 0.0 }
    }
}

/// Start: sees every Bobber once at each Play, before its first Update.
#[system(Start)]
fn start_bobbers(mut bobbers: Query<(&mut Bobber, &Transform), Added<Bobber>>) {
    for (mut bobber, transform) in &mut bobbers {
        bobber.start_y = transform.translation.y;
    }
}

/// Update: every frame while playing.
#[system(Update)]
fn move_bobbers(play: Res<PlayTime>, mut bobbers: Query<(&Bobber, &mut Transform)>) {
    let t = play.elapsed_secs();
    for (bobber, mut transform) in &mut bobbers {
        transform.translation.y = bobber.start_y + bobber.height * (t * bobber.speed * std::f32::consts::TAU).sin();
    }
}
```

**The component.** `#[derive(Component, Reflect)]` with
`#[reflect(Component, Default)]` makes it a scene component: it is in Add
Component (category "Game"), its fields show in the Inspector and are saved
with the scene. No `register_type` call is needed (Bevy's
`reflect_auto_register` finds it). `Default` gives the values a new
component starts with. A `///` comment on the type or a field is its tooltip
in the Inspector. A field without `pub` is reflected and saved as well.
Field types need `Reflect` too; a field that can't be reflected takes
`#[reflect(ignore)]` (it is then not shown and not saved).

**Start** is a system in the `Start` schedule with Bevy's `Added<T>` filter.
`Start` runs each frame before the fixed steps and `Update`. Every Play runs
the game's systems as if for the first time, so a `Query<.., Added<Bobber>>`
sees every object with a `Bobber` once at each Play, and an object spawned
while playing once, on the next frame, before its first `Update`. What a
start system inserts with `Commands` is there for `Update` in the same
frame. A resume from Pause is not a start. (Bevy's `Startup` is something
else: it runs once when the editor or the game opens.) Details:
[GAME_CODE.md, "Start, play time and finding objects"](GAME_CODE.md#start-play-time-and-finding-objects).

**Update** is a system in `Update`. It runs every frame while playing, never
while editing.

**Per-object state at run time** (what a Unity script keeps in private
fields) has two forms:

- A private field with `#[reflect(ignore)]`, as `start_y` above. It is not
  shown in the Inspector and not saved, and every Play starts it at its
  default again (the value the component's `Default` gives it), like a
  private field of a Unity script. So a score or a timer needs no reset;
  Start only sets what depends on the scene (`start_y`). This is the short
  form; the sample project's scripts use it.
- A second component marked `#[reflect(Component, LiveState)]`, inserted at
  Start with `Commands`. It is never saved and never offered in Add
  Component, the Inspector shows it read-only while playing, and Stop takes
  it off. Use it when you want to watch the state while the game runs.

**Order.** Start systems run before all `Update` systems of the same frame,
so no `after = …` is needed between a script's start and its update. Between
two systems of the same schedule, use `after` / `before` (section 5).

## 5. Attributes

Each attribute registers the function by itself; no plugin per script.
They are in `engine::prelude`.

| Attribute | What it does |
|---|---|
| `#[system(Update)]` | A system in that schedule. Any schedule: `Start` (Unity's Start, see section 4), `Update`, `FixedUpdate`, `PostUpdate`, `Startup`, `OnEnter(Level::Boss)` … |
| `#[system(Update, after = a, before = b)]` | Options, each `key = value`: `after`, `before`, `in_set`, `run_if`, `ambiguous_with`, `distributive_run_if` (Bevy's methods of the same name). Another key is a compile error that lists these. |
| `#[observer]` | A global observer (`fn f(event: On<MyEvent>, ..)`), Bevy's `app.add_observer`. No arguments. |
| `#[scene_gizmos]` | A system that draws `Gizmos<SceneGizmos>` in the Scene view while editing (Unity's `OnDrawGizmos`). Not drawn in the Game view or the built game. No arguments. |
| `#[ui_callback]` | A function the UI's On Click / On Value Changed / On End Edit lists can call by name. Its first parameter must be `call: In<UiCallArgs>`. See [UI_SYSTEM.md, "From Rust"](UI_SYSTEM.md#from-rust). |

```rust
#[system(FixedUpdate, run_if = physics_ready)]
fn push_boxes(/* … */) {}

#[observer]
fn on_add_door(add: On<Add, Door>, state: Option<Res<State<SimulationState>>>) {
    if !game_is_running(state) {
        return; // added in the Inspector while editing
    }
    info!("door {} appeared", add.entity);
}

#[scene_gizmos]
fn draw_ranges(mut gizmos: Gizmos<SceneGizmos>, turrets: Query<(&Turret, &GlobalTransform)>) {
    for (turret, at) in &turrets {
        gizmos.sphere(at.translation(), turret.range, Color::srgb(1.0, 0.5, 0.0));
    }
}
```

A function inside an `impl` block can't take an attribute (a compile error
says to move it out).

**The `plugin` function** in `src/lib.rs` runs once when the editor or the
game starts, before the attributes' functions are added. Use it for what an
attribute can't say: resources (`app.init_resource::<Score>()`), states
(`app.init_state::<Level>()`), messages (`app.add_message::<Hit>()`), system
sets and their order, data assets, chains and tuples of systems, and plugins
of other crates. Systems added there with `add_systems` are game systems
too: they also wait for Play.

## 6. Unity → Rust

| Unity | Rust here | More |
|---|---|---|
| `MonoBehaviour` | a component struct (`#[derive(Component, Reflect)]`, `#[reflect(Component, Default)]`) and `#[system]` functions that query it | [section 4](#4-a-script-file-explained) |
| public field | a field of the component: Inspector, saved with the scene | section 4 |
| `[Tooltip("…")]` | a `///` doc comment on the field | section 4 |
| `[SerializeField] private` | a field without `pub` (Bevy's `Reflect` covers every field) | section 4 |
| `Start()` | `#[system(Start)]` with `Query<.., Added<T>>` | section 4, [GAME_CODE.md](GAME_CODE.md#start-play-time-and-finding-objects) |
| `Update()` | `#[system(Update)]` | section 5 |
| `FixedUpdate()` | `#[system(FixedUpdate)]` (there `Res<Time>` is the fixed step) | section 5 |
| `GetComponent<T>()` | a `Query<&T>` parameter; `query.get(entity)` for another object | Bevy |
| `GameObject.Find("Player")` | `objects: SceneObjects`, `objects.find("Player")` | [GAME_CODE.md](GAME_CODE.md#start-play-time-and-finding-objects) |
| every object with a name | `objects.named("Ball")`; by the start of the name: `objects.find_all("Coin")` (each a `Vec<Entity>`) | same |
| `FindGameObjectsWithTag` | `objects.with_tag("Enemy")` (a `Vec<Entity>`) | same |
| `transform.Find("Arm/Hand")` | `objects.child(root, "Arm/Hand")` | same |
| `public GameObject door;` | `#[entities] pub door: Option<Entity>` (an object field in the Inspector) | same |
| `Instantiate(prefab)` | `commands.instantiate(Instantiate::parse("prefabs/crate.scn.ron")?.at(pos))` | [GAME_CODE.md](GAME_CODE.md#instantiate-object-pools-lines-and-sounds-from-rust) |
| `Destroy(obj)` | `commands.entity(e).despawn()` | Bevy |
| `ObjectPool<T>` | an `ObjectPool` component, the `ObjectPools` parameter (`get`, `release`) | [GAME_CODE.md](GAME_CODE.md#instantiate-object-pools-lines-and-sounds-from-rust) |
| `Time.deltaTime` | `time: Res<Time>`, `time.delta_secs()` | Bevy |
| `Time.time` (since Play) | `play: Res<PlayTime>`, `play.elapsed_secs()` | [GAME_CODE.md](GAME_CODE.md#start-play-time-and-finding-objects) |
| `Input.GetKeyDown(KeyCode.Space)` | `keys: Res<ButtonInput<KeyCode>>`, `keys.just_pressed(KeyCode::Space)` | Bevy |
| Input System actions | `actions: Res<InputActions>`, `actions.just_pressed("Jump")`, `actions.vector("Move")` | [INPUT_SYSTEM.md](INPUT_SYSTEM.md#from-rust) |
| `OnCollisionEnter` / `OnCollisionExit` | `#[observer] fn f(hit: On<CollisionEnter>, ..)` / `On<CollisionExit>` | [PHYSICS.md](PHYSICS.md#collisions-triggers-and-forces-in-rust) |
| `OnTriggerEnter` / `OnTriggerExit` | `On<TriggerEnter>` / `On<TriggerExit>` | same |
| `Rigidbody.AddForce(v, mode)` | `commands.entity(e).push_body(BodyPush::force(v, ForceMode::Force))`, `BodyPush::impulse(v)` | same |
| `Physics.Raycast` | `physics: PhysicsQueries`, `physics.raycast(origin, dir, max, &QueryFilter::new())` | [PHYSICS.md](PHYSICS.md#rust-games-physicsqueries) |
| `Camera.main.ScreenPointToRay(Input.mousePosition)` | `screen: GameScreen`, `screen.mouse_ray()` | [PHYSICS.md](PHYSICS.md#collisions-triggers-and-forces-in-rust) |
| `animator.SetFloat` / `SetTrigger` | `animators: Animators`, `animators.set_float(e, "Speed", v)`, `animators.trigger(e, "Jump")` | [COMPONENTS.md](COMPONENTS.md#animator--editor_gameplayanimatoranimator) |
| `button.onClick` | `#[ui_callback] fn f(call: In<UiCallArgs>, ..)` picked in the On Click list, or `#[observer] fn f(click: On<UiClicked>, ..)` | [UI_SYSTEM.md](UI_SYSTEM.md#from-rust) |
| `PlayOneShot` / `PlayClipAtPoint` | `sounds: Sounds`, `sounds.play("audio/coin.ogg")`, `sounds.play_at("audio/boom.ogg", position)` | [AUDIO.md](AUDIO.md#from-rust) |
| `SceneManager.LoadScene` | `scenes: ResMut<SceneSwitch>`, `scenes.request("scenes/level2.scn.ron")`, `scenes.load_index(1)?`, `scenes.reload()` | [GAME_CODE.md](GAME_CODE.md#start-play-time-and-finding-objects) |
| `ScriptableObject` | a data asset: `app.register_data_asset::<T>()` in `plugin`, a `DataRef<T>` field | [DATA_ASSETS.md](DATA_ASSETS.md) |
| `Debug.Log` / `LogWarning` / `LogError` | `info!("…")`, `warn!`, `error!`: they show in the Console | Bevy |
| coroutine, `Invoke` | no coroutines: a state component with a Bevy `Timer`, ticked in an `Update` system | Bevy |
| singleton (`GameManager.Instance`) | a resource: `app.init_resource::<Score>()` in `plugin`, then `Res<Score>` / `ResMut<Score>` (Stop puts it back) | [GAME_CODE.md](GAME_CODE.md#what-the-editor-does-with-the-games-code) |
| C# events, `SendMessage` | Bevy messages (`#[derive(Message)]`, `app.add_message`, `MessageWriter` / `MessageReader`) or events (`commands.trigger(..)` and an `#[observer]`) | Bevy |
| `OnDrawGizmos` | `#[scene_gizmos]` | section 5 |

## 7. When your code runs

| What | In the editor | In the built game |
|---|---|---|
| Per-frame systems (`First` … `Last`, `FixedUpdate`, attribute or `plugin`) | only while playing (not while editing, not while paused) | always |
| `PreStartup` / `Startup` / `PostStartup` | once when the editor opens (so again after every reload, which is a restart), not at Play | once at start |
| A state's first `OnEnter` (`init_state`) | at start-up, while editing; later changes only while playing | at start |
| Observers (`#[observer]`) | always, also while editing: check `game_is_running` when that matters. The physics contact events only fire while playing. | always |
| `#[scene_gizmos]` | every frame, also while editing; drawn on the Scene view's camera only | not drawn |
| `#[ui_callback]` | when a UI event list entry names it | the same |

What `Startup` systems spawn is the game's start-up world: it shows in the
Hierarchy and Inspector while editing, is not written into scene files, and
comes back as it was on Stop. Play copies the scene, the game's start-up
objects and its resources; Stop puts all of it back. The details are in
[GAME_CODE.md, "What the editor does with the game's code"](GAME_CODE.md#what-the-editor-does-with-the-games-code).

## 8. Compiling and reloading

**You say when.** Saving a file under `src/` (or `Cargo.toml`, or a
`build.rs`) only marks the code as changed (the editor notices in 0.3 s):
the toolbar's **⟳ Recompile** button turns yellow. Press it (or **Ctrl+R**,
or File ▸ Recompile Game Code) when the code is ready: cargo runs in the
background and the editor restarts into the new build. So a half-written
script is never compiled behind your back while you make the next one. Two
builds don't wait for you: a project's first one (without it its components
are Missing) and the check when the editor opens (it compiles what changed
while the editor was closed).

The button and the status bar's right end show where the code stands; the
same state is `editor.game_code`'s `state`:

| `state` | Status bar | Meaning |
|---|---|---|
| `up_to_date` | ✔ | The editor runs the code on disk. |
| `checking` | ✔ | The check when the editor opens (about 1 s when nothing changed). Play is allowed. |
| `changed` | Code changed (yellow; the Recompile button is yellow too) | The code changed and no build runs: it waits for Recompile. Play runs the code from before. (With Auto Recompile: Play is running, it compiles when Play stops.) |
| `compiling` | spinner, Compiling… N s (red with the error count once rustc reports one) | cargo builds. Play is refused. The Recompile button's place shows "Compiling 0:03"; a project's first build covers the whole window ("Building your project"). |
| `compiled` | ⟳ Reloading when you return | A new build waits for the editor's window to have the focus (and for Play to stop). Play is refused. |
| `failed` | ⛔ N compile errors (click: Console) | The build failed. The editor still runs the code from before. Play is refused. The Recompile button is red: fix the errors, press it again. |
| `no_code` | nothing | The project has no `Cargo.toml` (and the toolbar has no Recompile button). |

A file saved while cargo runs is not in that build: the button is yellow
again when it ends ("A script changed while this was compiling: press
Recompile again for the newest code").

**Why a restart.** A Bevy plugin can't be taken out of a running app: its
systems sit in the schedules and its component types in the world, and their
code would be gone. Unity reloads its script domain for the same reason; here
the whole editor restarts, which takes about a second. What survives: the
open scene with its unsaved changes (they come back as one undo step,
"Unsaved changes from before recompiling"), the window, the camera, the
panel layout and the API port. What does not: the undo history before the
reload, and the Console's old lines (a new process).

**Reload on focus.** The restart waits until the editor's window has the
focus: you pressed Recompile there, so usually it restarts the moment the
build is done; if you went back to VS Code meanwhile, the editor never
takes the keyboard from it, and restarts when you come back. Runs with
`--background` or `--hidden` restart at once.

**Compile errors.** rustc's errors and warnings go to the Console with the
absolute file, line and column. Double-click such a line to open that place
in your External Script Editor (right-click: Show in Code Tab). The Code tab
marks the line, `editor.code_errors` lists it (kind `rust`), and Play is
refused with the reason until the code compiles. A compile error shows 2 to
3 s after Recompile. Fix, save and press Recompile again.

**Ctrl+R** works also while typing in the Code tab (it saves the open file
first).

**Auto Recompile** (Edit ▸ Preferences, off by default) is the other way,
Unity's: every save compiles by itself and the editor reloads when you come
back to it. Then a file saved during Play compiles when Play stops ("The
game code changed: it compiles when Play stops").

**While playing.** A file saved during Play does not stop the game, and the
Recompile button waits for Stop (a restart would end the game).

## 9. In the editor

- **The Scripts folder.** The Assets panel's folder tree has 📜 **Scripts**
  under the assets folder: the project's `src/`. (`src/bin/` is not shown
  while it holds only `editor.rs` and `player.rs`: those are the start
  files of the two programs the project builds, the editor with your code
  and the game on its own, with nothing to edit. Don't delete them.) The path
  row's 📜 src button shows it too. A file that `src/lib.rs` doesn't declare
  is yellow with ⚠ (cargo doesn't compile it); right-click ▸ Add to lib.rs.
- **Create.** ➕ ▸ 📜 Rust Script, or right-click in the Scripts folder ▸
  Create Rust Script…. The name may be `DoorOpener`, `door opener` or
  `door_opener`: the file is `src/door_opener.rs`, the component
  `DoorOpener`. It always goes directly into `src/`.
- **Create on an object.** Inspector ▸ Add Component, type the name, then
  📜 New Rust script "name" (Unity's Add Component ▸ New script; the entry
  under it makes a Rhai script). The file is made the same way and opens in
  the Code tab, and the object gets the component at once: until the code
  has compiled (Recompile) it shows as "Name (not compiled yet)", after the
  reload it is the real component with its default values.
- **Attach.** Drag a script onto an object in the Inspector, a Hierarchy row
  or the Scene view: the components the file defines are added with their
  defaults, as one undo step. While the code is compiling, failed or not yet
  reloaded the drop is refused and the status bar says why.
- **The script button.** A game component's card has a small 📜 `file.rs`
  button: it opens the file at the type's line (Unity's Script field).
- **Open.** Double-click a script, or right-click ▸ Open: your External
  Script Editor. Right-click ▸ Open in Code Tab: the editor's own Code tab.
- **Delete.** Right-click ▸ Delete… (or select it and press Delete). The
  dialog names the components the file defines: objects with them show them
  as Missing after the reload. The `mod` line goes from `src/lib.rs` and the
  file moves to `.editor/deleted/<time>/src/`, from where you can put it
  back. `lib.rs` and the two `src/bin/` files can't be deleted.
- **Console.** Double-click a rustc error: the file opens at its line.
- **Edit ▸ Preferences…** (yours, every project, saved in
  `%APPDATA%/BevyEditor/preferences.ron`): **External Script Editor**
  (Visual Studio Code, Cursor, the system's default app, or a custom command
  with `{file}`, `{line}`, `{column}`, `{project}`) and **Auto Recompile**.
  VS Code and Cursor open at the line (`code -g file:line:column`); when the
  `code` command is not found, the file opens with the default app.
- **Assets ▸ Open Rust Project** (Unity's Open C# Project): the project
  folder in your External Script Editor.
- **File ▸ Open Project… / New Project…**: the Project Hub replaces the
  editor (after Save / Don't Save / Cancel for unsaved changes). A project
  with Rust code runs in its own editor binary, so the hub is always the
  stock `bevy-editor`, whose path every editor it starts gets in
  `BEVY_EDITOR_LAUNCHER`. A project's editor started by hand (`cargo run
  --bin editor`) doesn't have it and says in the status bar that
  `bevy-editor` has to be started to switch projects.

## 10. How fast it is, and why

Measured on the owner's computer, 2026-11-10:

| | Before (game code in the static editor) | Now (a small script crate) |
|---|---|---|
| One changed file, rebuild | 44.6 s (about 35 s compiling, about 10 s relinking) | cargo 3 to 4.6 s |
| Save to new code running in the editor | 44.6 s plus the restart | 5.5 to 6.4 s (0.3 s noticing, 3 to 4.6 s cargo, 1.3 s restart) |
| A compile error shown | | 2 to 3 s |
| Check when the editor opens, nothing changed | | about 1 s |
| Editor executable | 185 MB | 0.5 MB (plus the engine's two DLLs) |
| First build for an engine folder (once, shared by every project) | | 13 min 22 s at 2 cargo jobs |
| New empty project: Create ▸ Rust Script to the component in Add Component | | 16.7 s |
| Stock `bevy-editor.exe` on a built project to the API answering | | 1.9 s |

Three reasons:

1. **Only your crate compiles, quickly.** The editor builds with
   `--release`, so Bevy and the engine are the optimized build. Your own
   crate is the exception (`[profile.release.package.<name>]` in
   `Cargo.toml`): optimization level 1, incremental compilation, debug info,
   overflow checks. Bevy and the engine are never compiled again for a
   script change.
2. **The engine is in DLLs, so the link is small.** The project's
   `editor.exe` holds only your code. Bevy is `engine_bevy.dll` (41,185
   exported symbols) and the rest of the engine is `engine_dylib.dll`
   (16,708). Two DLLs because Windows allows 65,535 exports per DLL: one
   would have been at 90% of that.
3. **The editor restarts in about a second**, so a restart is a fine way to
   load new code.

## 11. Your own dependencies and `Cargo.toml`

**Adding a crate.** Add it under `[dependencies]` in `Cargo.toml` and save:
that is a code change, so it compiles and reloads. The new crate compiles
once. Random numbers need nothing new: `engine::rand` is there.

**What not to change, and why:**

- **The release profile** (`[profile.release]`) and `package."*"`
  overrides. They change how build scripts and proc macros are built, and
  with them the identity of every crate that uses one: cargo would compile
  all of Bevy again. Only `[profile.release.package.<your package>]` is
  yours to change.
- **Bevy's version and features.** The `bevy` line has
  `default-features = false`; its features come from the engine. Another
  feature set (also one turned on by a crate you add that depends on Bevy)
  makes cargo compile Bevy again for your project instead of reusing the
  engine's build. A crate that depends on Bevy must also use Bevy 0.19.1.
- **The `dynamic` feature** (`default = ["dynamic"]`): it links the engine as
  DLLs. Build Game turns it off by itself.
- **The package name.** Saved components are named by it
  (`my_game::spinner::Spinner`, see section 12).

**What the editor keeps up to date** before every build (`sync_machine_files`
in `project_code.rs`):

- `engine = { path = "…" }` points at this editor's engine folder (the
  project or the editor may have moved);
- the `bevy = { version = "…" }` line has the engine's Bevy version;
- `Cargo.lock` is the engine's lock: copied in when the project has none and
  again whenever the engine's lock changed (an engine upgrade;
  `.editor/engine_lock` remembers which one was taken). With other versions
  than the engine's, cargo would compile Bevy again or fail to resolve.
  Your own extra dependencies are resolved again by cargo, at the newest
  versions their requirements allow: to keep an exact version, write it in
  `Cargo.toml` (`= "=1.2.3"`);
- `.cargo/config.toml` (the engine's cargo settings with the shared build
  folder as an absolute path) and the `.gitignore` lines.

**The engine folder** is the source the project builds against: the folder
in `BEVY_EDITOR_ENGINE_DIR` when set, else `engine/` next to the editor's
executable (a packaged editor ships one), else the source tree the editor
was compiled from. Compiled engine crates are kept in that engine's build
folder and shared by every project.

## 12. Changing or removing a component

A scene file names each component by its full type path
(`my_game::spinner::Spinner`) and its fields by name. Scenes load the
forgiving way ([DATA_ASSETS.md, "Scene files a program doesn't fully know"](DATA_ASSETS.md#scene-files-a-program-doesnt-fully-know-unitys-missing-mono-script)):

- **A field added:** objects saved before take the field's default.
- **A field removed:** its saved value is dropped, with a warning in the
  Console.
- **A value that can't be read any more** (a field's type changed): the
  component is kept as its saved text, shown as Missing.
- **The type renamed, moved to another file (module), or the package
  renamed**, or **the script deleted:** the type path no longer exists. Each
  object keeps the component as its saved text, shown as a warning card
  ("⚠ Spinner (Missing)") with ✖ to remove it. Saving writes it back
  unchanged, so undoing the rename brings the values back. To move on, add
  the new component and remove the Missing card.

A changed `Default` only affects components added after the change: values
saved in scenes stay as they are.

## 13. Building the game

File ▸ Build Settings… (Ctrl+Shift+B) ▸ **Build** or **Build and Run**, or
`editor.build`. For a project with code the editor first builds the
project's own `player` binary with cargo: `--no-default-features` (the engine
linked in, one executable, no DLLs) and your crate fully optimized
(optimization level 3, no debug info, no incremental compilation). The editor
waits until cargo is done. Then it copies that executable (named after the
project), `project.ron` and the assets the build uses into
`<project>/build/<name>/`. Compile errors go to the Console as usual.

Build from the editor that runs your code (status bar ✔). The stock editor
before your code is built packages the stock player, which has none of it.

Measured with the sample project (12 scripts): Build Game takes 33 to 38 s
and the game's executable is 155 MB (the whole engine is inside).

## 14. Troubleshooting

**Opening a project without its code.** `bevy-editor.exe --project <dir>
--no-game-code` opens the project in the stock editor without starting or
building its code. Your components show as Missing (kept and saved back
unchanged), Auto Recompile is off for this session and the status bar shows
Code changed. Ctrl+R builds and restarts into the project's editor. Use it
when the project's own editor does not start (for example a panic in your
`plugin` function or a `Startup` system).

**A script function panicked** (Rust's exception: an `unwrap()` on
nothing, an index past the end, `panic!`). The Console shows one error with
the function, the message and the file and line, for example
`my_game::player::move_player panicked: called Option::unwrap() on a None
value (src\player.rs:42:30)`. That one function is switched off until Play
starts again; the editor and the rest of the game go on, as Unity goes on
after a script's exception. What the function changed before the panic
stays changed.

**"… can't run: error[B0001] …"** in the Console right after a reload. Two
parameters of that function reach the same component and at least one
changes it, for example `Query<&mut Transform>` twice, or `Query<&mut
Transform>` next to `Query<&Transform, With<Enemy>>`. Rust compiles it; Bevy
refuses it when the function is set up, because both could hold the same
object's Transform at once. The function never runs until it is fixed:
use one query for both, or add `Without<Enemy>` to the other so they can
never meet on the same object. (B0002 is the same with a resource: `Res<T>`
and `ResMut<T>` in one function.)

These two guards cover the functions registered by attribute (`#[system]`,
`#[observer]`, `#[scene_gizmos]`, `#[ui_callback]`). A system added by hand
in `plugin` with `app.add_systems` is a plain Bevy system: a panic there
ends the editor (the reason is then in `<project>/.editor/crash.log`, and
the next start names it in the Console). Wrap it to get the guard:
`app.add_systems(Update, engine::scripts::guarded(my_system))`.

**"could not run cargo … (Rust is not installed?)".** Install Rust with
rustup, then close and open the editor again, so it sees the new `PATH`.

**"the engine's source was not found".** The editor needs the engine's
source to build a project: an `engine` folder next to the editor's
executable, or the folder in `BEVY_EDITOR_ENGINE_DIR`.

**A file is not compiled** (⚠ in the Scripts folder). `src/lib.rs` has no
`mod` line for it: right-click ▸ Add to lib.rs. A file in a subfolder of
`src/` needs its `mod` line in its parent module's file instead.

**The first build takes long.** It compiles the engine's own crates for
this engine folder once (13 min 22 s measured). Builds after that take
seconds, for every project.

**A project on another drive than the editor** (the editor on `C:`, the
project on `E:`) works like any other. One difference you may notice in
its `target/release` folder: cargo cannot hard-link the engine's two
libraries across drives, so it copies them there on every build (about
210 MB), and the copies the running editor has loaded wait as
`engine_bevy.old.dll` / `engine_dylib.old.dll` until the next start
removes them.

**Compiling… counts seconds and no crates compile.** cargo waits for
another cargo that uses the same build folder: another project's build, a
build in a terminal, or rust-analyzer's check. It continues when that one
ends.

**The editor does not reload.** The status bar shows ⟳ Reloading when you
return: click on the editor's window. During Play it reloads when Play
stops.

**Two projects with the same package name** (a copied project folder). The
shared build folder keeps one project per package name: building the other
one cleans the package first, so your crate compiles from scratch each time
you switch. Rename one package in `Cargo.toml` (this renames its saved
components, see section 12).

**After an update of the editor** (a new `bevy-editor.exe` with a new
`engine` folder) the first start of a project takes longer: the stock editor
opens it (your components show as Missing meanwhile), compiles your code
against the new engine and restarts into the project's editor. Each build
records which state of the engine's source it was built against
(`.editor/game_code.json`); `bevy-editor.exe` starts a project's own editor
only when that still matches and its libraries are still there (a Rust
update replaces the standard library, which also means a full rebuild).

**"The engine itself changed since this editor was built".** The engine's
source changed while a project's editor was open. That editor has the
engine's DLLs (`engine_bevy.dll`, `engine_dylib.dll`) loaded, and Windows
doesn't let cargo replace a loaded file, so it doesn't try. Close it and
open the project again with `bevy-editor.exe`: the stock editor has the
engine built in, loads no DLLs and builds the project against the new
engine.

**Starting `target/release/editor.exe` directly** fails to find Rust's
standard library DLL. Start the project through `bevy-editor.exe` (it puts
the engine's and Rust's library folders on the path) or with
`cargo run --release --bin editor` in the project folder.

## 15. For an LLM

1. Run the editor with `--hidden --port <n>` (or `--background`): nothing
   shows on screen, and a new build restarts at once instead of waiting for
   the window's focus. The restarted editor keeps the same arguments and
   port.
2. `editor.create_script {name: "DoorOpener"}` returns `{file, module,
   component, package_created, files, game_code}`. A project without code
   gets its package first.
3. Write the script's code into `file` with your own file tools (the state
   becomes `changed`), then call `editor.recompile`. (With `auto_recompile`
   on, every save starts a build by itself.)
4. Poll `editor.game_code` (or `editor.info`'s `game_code`) about once a
   second: `compiling` → `compiled`, then the editor restarts.
   For a second or two the API does not answer (the old process ends, the
   new one opens the same port): retry until it answers. The new editor
   reports `checking` for about a second, then `up_to_date` with
   `loaded: true`.
5. On `failed`: `editor.code_errors` lists the errors (kind `rust`, file,
   line, column, message); `last_error` has the summary. Fix the file,
   `editor.recompile` again; go back to step 4.
6. `editor.component_types {filter: "DoorOpener"}`, then
   `editor.add_component {entity, component: "DoorOpener"}`, or drag the
   file with `editor.ui_drag` (rows from `editor.scripts {show: true}`).
7. `editor.play`, check, `editor.stop`. `editor.play` is refused while the
   state is `compiling`, `compiled` or `failed`.

`editor.scripts` lists the files, whether `lib.rs` declares each, and the
components each defines. `editor.preferences {auto_recompile}` changes the
saved preference; `editor.game_code {auto_recompile}` only this session.

## 16. What about hot reload without a restart?

Not built. Bevy 0.19.1 has a `hotpatching` feature (Dioxus subsecond, run
under `dx serve --hot-patch`). It was researched, not tried. It can only
patch the bodies of existing systems and observers while the game runs. New
systems, changed parameters, changed struct fields and new `#[system]`
functions always need the normal recompile and restart, so it could only be
an extra fast path on top of the restart, never replace it. The matching
`dx` 0.7.10 also has several blockers for this project layout (the
"Hot-patching experiment" item in [TODO.md](../TODO.md) lists them).

## 17. Rhai

Rhai scripts still work, as an optional extra: a `Script` component with a
`.rhai` file, reloaded without compiling (Assets ▸ ➕ ▸ 📜 Rhai Script). See
[SCRIPTING.md](SCRIPTING.md). Rust is the main way to write game code.

## 18. New to Rust: the first hour

For someone who knows C# and Unity and has not written Rust. It covers what
the starter script and the sample scripts use, nothing more.

The compiler is strict and its messages are part of the work: each names
the file and line, and most say what to write instead. They show in the
Console (double-click opens the line) and in VS Code as red underlines.
Read the first error only; later ones are often its consequences.

### The starter script, line by line

Create ▸ Rust Script writes this (with your name instead of `Spinner`):

```rust
use engine::prelude::*;

#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct Spinner {
    /// Turns per second.
    pub speed: f32,
}

impl Default for Spinner {
    fn default() -> Self {
        Self { speed: 0.25 }
    }
}

#[system(Update)]
fn update_spinner(time: Res<Time>, mut objects: Query<(&Spinner, &mut Transform)>) {
    for (spinner, mut transform) in &mut objects {
        transform.rotate_y(spinner.speed * std::f32::consts::TAU * time.delta_secs());
    }
}
```

| In the file | Meaning | C# / Unity |
|---|---|---|
| `use engine::prelude::*;` | import what scripts need | `using UnityEngine;` |
| `pub struct Spinner { pub speed: f32 }` | a type with one field; `pub` makes it visible outside this file; `f32` is `float` | a class with a public field |
| `#[derive(Component, Reflect)]` | the compiler writes code for the type: it can sit on objects, and the editor can show and save it | `: MonoBehaviour`, `[Serializable]` |
| `/// Turns per second.` | a doc comment: the field's tooltip in the Inspector | `[Tooltip("…")]` |
| `impl Default for Spinner { … }` | the values a new component starts with | `public float speed = 0.25f;` |
| `#[system(Update)] fn update_spinner(…)` | a function that runs every frame while playing | `void Update()` |
| `time: Res<Time>` | a parameter asks for what the function needs; `Res<T>` is the one global `T` | `Time.deltaTime` |
| `mut objects: Query<(&Spinner, &mut Transform)>` | every object that has both; `&` reads, `&mut` changes | the objects that have the script, and their `transform` |
| `for (spinner, mut transform) in &mut objects { … }` | once per such object | the body of `Update()` |

The big difference from Unity: a function is not a method of one object. It
runs once per frame and loops over all objects that have the component.
There is no `this`: the loop's variables are the object's components.

### The rules behind the usual first errors

- **`mut`.** `let x = 5.0;` can't change; `let mut x = 5.0;` can. The same
  word marks a parameter you change through (`mut objects`) and a
  reference you change through (`&mut Transform`). "cannot borrow as
  mutable" means one of these is missing.
- **Numbers don't convert by themselves.** Next to an `f32` write `2.0`, not
  `2` and not `2.0f`. Convert with `as`: `count as f32`.
- **`;` matters.** The last line of a function without `;` is its return
  value: `fn double(x: f32) -> f32 { x * 2.0 }`. A missing or extra `;`
  shows as "mismatched types".
- **No `null`.** Something that may be missing is an `Option`: `Some(value)`
  or `None`. Take the value out with
  `let Some(door) = objects.find("Door") else { return };` (leave when there
  is none) or `if let Some(door) = objects.find("Door") { … }`. A call that
  may fail gives a `Result` and reads the same way:
  `if let Ok(mut transform) = transforms.get_mut(door) { … }`.
  `.unwrap()` takes the value out without a check and panics when there is
  none (see section 14): fine for a quick test, not for a game.
- **Text.** `"hello"` is a `&str` (text you read); `String` owns its text.
  `"hello".to_string()` and `format!("Score: {score}")` make a `String`.
  `info!("speed {}", spinner.speed);` writes to the Console (`Debug.Log`).
- **`!` after a name** (`info!`, `format!`, `vec!`) is a macro. Call it like
  a function.
- **`..default()`** fills the fields you don't name:
  `Spinner { speed: 2.0, ..default() }`.
- **One owner per value.** "value used here after move" means you gave a
  value away (to a function, into a struct) and used it again. Pass a
  reference instead (`&name`) or copy it (`name.clone()`). In scripts this
  shows up with `String` and `Vec`; numbers, `Vec3` and `Entity` are simply
  copied.
- **Two parameters, one component.** `Query<&mut Transform>` twice in one
  function compiles, and Bevy refuses the function when the game loads
  (section 14, B0001). One query, or `With<Player>` on one and
  `Without<Player>` on the other.

### How to work

- Let rust-analyzer help in VS Code: hover a name for its type and
  documentation, Ctrl+click goes to the definition (also into Bevy's own
  source), Ctrl+. offers fixes such as a missing `use` line.
- Change one thing, save, look at the status bar. A red count there is a
  compile error: click it.
- Start from a small game that works: New Project ▸ Third Person (Rust)
  ([section 19](#19-templates-the-third-person-demo)). Three short scripts,
  each with comments in Unity's words.
- Copy from the sample (`rust_sample\src`, "Open Rust Sample.bat"):
  `spinner.rs` (start and update), `trigger_zone.rs` (17 lines: an event),
  `player.rs` (keys), `ui_demo.rs` (buttons), `gameplay_demo.rs` (HUD,
  sound, scene reload).
- The Unity → Rust table is [section 6](#6-unity--rust).
- The language itself: "The Rust Programming Language"
  (https://doc.rust-lang.org/book/), chapters 3 to 6 are enough to start.
  Bevy's API: https://docs.rs/bevy/0.19.1.

## 19. Templates: the third-person demo

The start screen's New Project form offers templates
(`editor_runtime::project_templates`):

- **Empty**: a sky, a sun, a camera and a ground, with the default input
  actions (Move, Look, Jump, Sprint and more) in Project Settings ▸ Input.
  No code until you make the first script.
- **Third Person (Rust)**: a small game to read and change. The first open
  compiles its three scripts, then the editor reloads with them.

What the third-person project has:

| File | What it shows |
|---|---|
| `src/player.rs` | Input actions (`actions.vector("Move")`, `just_pressed("Jump")`), moving a Character Controller from code (Unity's `CharacterController.SimpleMove`), camera-relative movement, a double jump, private fields (`#[reflect(ignore)]`), `before = …` to order a system |
| `src/coin.rs` | A component with one Inspector field, a system over all coins, an `#[observer]` for `TriggerEnter` (Unity's `OnTriggerEnter`), a sound, despawning an object, calling another script's method |
| `src/game.rs` | Counting at Start, `Changed<T>` to react only when the score changed, the HUD text, reloading the scene |
| `assets/scenes/main.scn.ron` | The course: "Player" (Character Controller with Keyboard off, the Player script, a capsule as its body), "Main Camera" (Third Person Camera), eight coins (a Collider with Sensor on, the Coin script), "Game" (the CoinGame script), "Score" and "Help" (HUD Text) |

Controls: WASD or the left stick moves, the mouse looks, Space jumps (once
more in the air), Left Shift sprints, R starts over. The steps are too high
to walk up; the high platform needs the double jump.

Things to try, smallest first:

1. Select Player: change Sprint Multiplier or Air Jumps on its Player card,
   press Play.
2. Duplicate a coin (Ctrl+D) and move it. The score counts it by itself:
   `start_game` counts the coins at Start.
3. In `coin.rs`, make coins bob up and down (section 4 has the code of a
   Bobber).
4. Replace the capsule: drag a model under Player, delete "Body".

**Making a template.** A template is a complete project in a folder under
`templates/` (next to `bevy-editor.exe`, or in the repository), plus a
`template.json` with `name` and `description`. Its `project.ron` must be
named "Template Game", which makes its package `template_game`: New Project
replaces that word in the code, `Cargo.toml` and the scenes with the new
project's package name. Build output, `.editor`, `.cargo` and `Cargo.lock`
are not copied.
