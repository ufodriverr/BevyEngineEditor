//! Rhai scripting for editor scenes.
//!
//! Add a [`Script`] component (`path` relative to the assets folder) to an
//! entity. While the game is playing, the script's `start()` runs once and
//! `update(dt)` every frame, with `this` bound to the entity:
//!
//! ```rhai
//! fn start() {
//!     this.speed = 90.0;              // custom per-entity variables persist between frames
//! }
//! fn update(dt) {
//!     this.rotate_y(this.speed * dt); // degrees
//!     if key_pressed("Space") { this.position += vec3(0.0, dt, 0.0); }
//! }
//! ```
//!
//! Scripts are reloaded when their file changes. See `docs/SCRIPTING.md`.

// Per-frame maps keyed by entity ids: Bevy's (foldhash) map, faster than std's SipHash.
use bevy::platform::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use bevy::prelude::*;
use editor_runtime::scene::SceneAppExt;
use editor_runtime::script_debug::{ScriptBreakpoints, ScriptDebugSession, ScriptFrameTimes, ScriptTrace};
use editor_runtime::{EditorOnly, MaterialSpec, ReflectLiveState, SimulationState};
use rhai::{AST, CallFnOptions, Dynamic, Engine, EvalAltResult, ImmutableString, Map, NativeCallContext, Scope};

mod animator;
mod ik;
mod components;
mod nav;
mod effects;
mod mixer;
mod particles;
mod debug;
pub mod params;
mod player;
mod promesh;
mod spline;
mod watch;
#[cfg(feature = "physics")]
mod physics;

mod api;
mod runner;
pub use runner::*;

/// Attach a Rhai script to an entity.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Script {
    /// Path relative to the assets folder, e.g. "scripts/spinner.rhai".
    #[reflect(@editor_runtime::AssetField::Script)]
    pub path: String,
    /// Values for the script's `param("name", default)` calls (filled from the
    /// script source; edit them in the Inspector).
    #[reflect(default)]
    pub params: editor_runtime::ScriptParams,
}

/// Live view of a running script, refreshed 4 times a second during Play and
/// shown in the Inspector (not saved).
#[derive(Component, Reflect, Default, Clone, Debug)]
#[reflect(Component, Default, LiveState)]
pub struct ScriptState {
    /// The script's `this.name = value` variables.
    pub variables: String,
    /// The latest error ("" while the script runs cleanly).
    pub last_error: String,
    /// Average time the script takes per frame, in milliseconds.
    pub cpu_ms: f32,
}

/// Runtime state of a running script (not saved).
#[derive(Component, Default)]
pub struct ScriptInstance {
    pub started: bool,
    pub vars: Map,
    pub loaded_path: String,
    pub last_error: Option<String>,
    /// Pending `after` / `every` calls.
    pub timers: Vec<ScriptTimer>,
}

/// A script function to call later: `after(2.0, "explode")` (once) or
/// `every(1.0, "tick")` (repeating), Unity's Invoke / InvokeRepeating.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptTimer {
    pub function: String,
    /// `play_time()` at which it is due.
    pub due: f64,
    /// The interval of an `every` timer.
    pub every: Option<f64>,
}

impl ScriptTimer {
    /// Take the timers due at `now` from `timers` (their functions, in order):
    /// one-shots go, repeating ones move to their next time (at most one
    /// call a frame, however far behind).
    pub fn take_due(timers: &mut Vec<ScriptTimer>, now: f64) -> Vec<String> {
        let mut due = Vec::new();
        timers.retain_mut(|t| {
            if t.due > now {
                return true;
            }
            due.push(t.function.clone());
            match t.every {
                Some(step) => {
                    while t.due <= now {
                        t.due += step;
                    }
                    true
                }
                None => false,
            }
        });
        due
    }
}

/// Sent when a script calls `emit(name, data)` (or a helper such as
/// `play_sound(path)` / `set_text(target, text)`). Other plugins react to these,
/// so new script features don't require changes to the scripting crate.
#[derive(Message, Clone, Debug)]
pub struct ScriptEvent {
    /// The entity whose script sent the event.
    pub entity: Entity,
    pub name: String,
    pub data: serde_json::Value,
}

/// Engine code asking an object's script to run one of its functions this
/// frame: a UI button's `on_click()`, a toggle's or slider's
/// `on_value_changed(value)`. Runs after `start` and before `update`, when
/// the script defines the function.
#[derive(Message, Clone, Debug)]
pub struct ScriptCall {
    pub entity: Entity,
    pub function: String,
    pub args: Vec<serde_json::Value>,
}

/// The set the script runner is in (`Update`, while playing): systems that
/// send [`ScriptCall`]s go before it.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RunScripts;

/// Where scripts are loaded from (the project's assets folder).
#[derive(Resource, Clone, Debug)]
pub struct ScriptRoot(pub PathBuf);

pub struct ScriptingPlugin {
    /// Assets folder that script paths are relative to.
    pub assets_dir: PathBuf,
    /// Reload a script when its file changes (the editor; a built game reads
    /// each script once). See `watch`.
    pub hot_reload: bool,
}

/// Entities that lost a part the scripts' snapshot reads (a material, a
/// parent or children, a name, visibility, a tag) while playing. Change
/// detection doesn't see a removal, so observers note them (the events) and
/// the next script run refreshes them.
#[derive(Resource, Default)]
pub(crate) struct SnapshotRemovals(pub(crate) Vec<Entity>);

fn note_removal<B: Bundle>(remove: On<Remove, B>, state: Option<Res<State<SimulationState>>>, mut removals: ResMut<SnapshotRemovals>) {
    if state.is_some_and(|s| *s.get() != SimulationState::Editing) {
        removals.0.push(remove.entity);
    }
}

impl Plugin for ScriptingPlugin {
    fn build(&self, app: &mut App) {
        let host = ScriptHost::new();
        if self.hot_reload
            && let Some(w) = watch::start(&self.assets_dir)
        {
            app.insert_resource(w);
        }
        // What scripts can call, for the editor's completion.
        let api = host.api();
        app.register_scene_component::<Script>("Scripting")
            .insert_resource(ScriptRoot(self.assets_dir.clone()))
            .insert_resource(host)
            .insert_resource(api)
            .add_message::<ScriptEvent>()
            .add_message::<ScriptCall>()
            .register_type::<ScriptState>()
            .init_resource::<params::ParamCache>()
            .add_systems(Update, watch::apply_script_file_changes.before(params::sync_script_params).before(RunScripts))
            .add_systems(Update, params::sync_script_params)
            .init_resource::<ScriptBreakpoints>()
            .init_resource::<ScriptDebugSession>()
            .init_resource::<SnapshotRemovals>()
            .add_observer(note_removal::<MaterialSpec>)
            .add_observer(note_removal::<ChildOf>)
            .add_observer(note_removal::<Children>)
            .add_observer(note_removal::<Name>)
            .add_observer(note_removal::<Visibility>)
            .add_observer(note_removal::<editor_runtime::Tag>)
            .add_systems(OnEnter(SimulationState::Editing), (reset_scripts, |mut s: ResMut<ScriptDebugSession>| s.clear()));
        // Scripts see physics bodies the frame play starts (and drive characters before they move).
        #[cfg(feature = "physics")]
        app.add_systems(
            Update,
            run_scripts
                .in_set(RunScripts)
                .run_if(in_state(SimulationState::Playing))
                .after(editor_physics::PhysicsSetupSystems::Apply)
                .before(editor_physics::PhysicsSetupSystems::Characters),
        );
        #[cfg(not(feature = "physics"))]
        app.add_systems(Update, run_scripts.in_set(RunScripts).run_if(in_state(SimulationState::Playing)));
        #[cfg(feature = "physics")]
        physics::build(app);
    }
}

// ---------------------------------------------------------------------------
// The data scripts see
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct EntityData {
    name: String,
    /// Its `Tag` ("Untagged" without one): `this.tag`, `find_with_tag`.
    tag: String,
    /// The parent and the children (ids), for `this.parent`, `this.children`, `this.child(..)`.
    parent: Option<u64>,
    children: Vec<u64>,
    /// Local transform (what `position` / `rotation` / `scale` read and write).
    transform: Transform,
    /// The parent's world transform as of the last frame (identity at the top
    /// of the hierarchy): world values follow this frame's local changes.
    parent_world: Transform,
    color: Option<Color>,
    visible: bool,
    /// A prefab instance whose own child (the prefab's root) has the same
    /// name: `find` / `find_all` return that root, where the scripts are.
    instance_wrapper: bool,
    dirty_transform: bool,
    dirty_color: bool,
    dirty_visible: bool,
    dirty_tag: bool,
}

impl EntityData {
    fn world_position(&self) -> Vec3 {
        self.parent_world.transform_point(self.transform.translation)
    }

    fn set_world_position(&mut self, p: Vec3) {
        self.transform.translation = self.parent_world.compute_affine().inverse().transform_point3(p);
        self.dirty_transform = true;
    }

    fn world_rotation(&self) -> Quat {
        self.parent_world.rotation * self.transform.rotation
    }

    fn set_world_rotation(&mut self, r: Quat) {
        self.transform.rotation = (self.parent_world.rotation.inverse() * r).normalize();
        self.dirty_transform = true;
    }
}

fn euler_degrees(q: Quat) -> Vec3 {
    let (y, x, z) = q.to_euler(EulerRot::YXZ);
    Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
}

fn from_euler_degrees(v: Vec3) -> Quat {
    Quat::from_euler(EulerRot::YXZ, v.y.to_radians(), v.x.to_radians(), v.z.to_radians())
}

#[derive(Clone, Debug)]
struct SpawnRequest {
    pending_id: u64,
    kind: String,
    /// `pool.pool_get(..)`: take the object from this pool instead (`kind` unused).
    pool: Option<u64>,
}

#[derive(Default)]
struct Ctx {
    entities: HashMap<u64, EntityData>,
    /// `e.parent = p` / `e.parent = ()` this frame, in order (after spawns).
    reparents: Vec<(u64, Option<u64>)>,
    vars: HashMap<u64, Map>,
    destroy: Vec<u64>,
    spawns: Vec<SpawnRequest>,
    next_pending: u64,
    events: Vec<(u64, String, serde_json::Value)>,
    current_entity: u64,
    keys_down: Vec<String>,
    keys_just: Vec<String>,
    /// The project's input actions this frame (`action_pressed("Jump")`).
    actions: Vec<editor_runtime::input_actions::ActionState>,
    /// Player prefs and bindings (`prefs_get`, `binding_name`, `start_rebind`).
    player: player::PlayerCtx,
    /// The Animators' live values and the scripts' requests (`anim_set_float`, `anim_trigger`).
    anim: animator::AnimCtx,
    /// The scripts' SplineAnimate requests (`spline_play`, `spline_seek`).
    spline: spline::SplineCtx,
    /// NavMesh agents and meshes, and the scripts' requests (`set_destination`).
    nav: nav::NavCtx,
    /// The scripts' requests to IK constraints (`ik_weight`, `ik_target`).
    ik: ik::IkCtx,
    /// Lines, trails and pools, and the scripts' requests (`set_line_points`, `pool_release`).
    effects: effects::EffectsCtx,
    /// ProBuilder meshes scripts made or edited this frame (`promesh_create`, `promesh_op`).
    promesh: promesh::ProMeshCtx,
    /// Particle systems and the scripts' requests (`particles_play`, `particles_emit`).
    particles: particles::ParticlesCtx,
    /// Audio Mixer parameters and snapshots, and the scripts' requests (`mixer_set`, `mixer_transition`).
    mixer: mixer::MixerCtx,
    mouse_down: Vec<String>,
    mouse_just: Vec<String>,
    /// Mouse movement this frame in pixels (zero without the Game view focus).
    mouse_delta: Vec2,
    /// The game's window and camera this frame (`mouse_position`, `mouse_ray`..).
    screen: ScreenSnapshot,
    /// Each scripted entity's pending `after` / `every` calls (moved in from
    /// its `ScriptInstance` for the frame, like `vars`).
    timers: HashMap<u64, Vec<ScriptTimer>>,
    /// `lock_cursor(..)` this frame.
    cursor_lock: Option<bool>,
    /// `set_fullscreen(..)` this frame.
    fullscreen_request: Option<bool>,
    /// `global_set` values: kept across `load_scene` / `reload_scene`,
    /// cleared when Play stops.
    globals: Map,
    time: f64,
    dt: f64,
    rng: u64,
    current_script: String,
    /// Seconds since Play started (or since the first scripted frame).
    play_time: f64,
    /// Read-only world while a script runs (see `components`).
    world: Option<components::WorldPtr>,
    /// Queued component changes: (entity id, op, "script.rhai:line" it came from).
    component_ops: Vec<(u64, components::ComponentOp, String)>,
    /// `Script.params` of the scripted entities that have any.
    params: HashMap<u64, editor_runtime::ScriptParams>,
    /// Messages sent this frame: (target id, name, data, sender id).
    messages: Vec<(u64, String, Dynamic, u64)>,
    /// The running scene (relative to assets) and a `load_scene` request.
    current_scene: String,
    scene_request: Option<String>,
    /// File > Build Settings: build index → scene path.
    scenes_in_build: Vec<String>,
    /// `quit()` was called this frame.
    quit: bool,
    #[cfg(feature = "physics")]
    phys: physics::PhysCtx,
}

const PENDING_BASE: u64 = u64::MAX / 2;

/// The game's window and main camera as scripts see them for one frame. In
/// the editor that is the Game view: scripts run inside the game's screen
/// (`editor::game_screen`), so the cursor is in the game's own pixels.
#[derive(Default, Clone)]
struct ScreenSnapshot {
    /// Cursor in window pixels from the top left, `None` outside the window.
    cursor: Option<Vec2>,
    /// Window size in (logical) pixels.
    size: Vec2,
    /// The primary game camera (or the game's only one) and where it is.
    camera: Option<(Camera, GlobalTransform)>,
    /// The window is fullscreen (in the editor: the Game view is maximized).
    fullscreen: bool,
}

impl ScreenSnapshot {
    /// `#{ origin, direction }` of the ray from the camera through a screen
    /// point (Unity's `ScreenPointToRay`), or `()` without a camera.
    fn ray(&self, point: Vec2) -> Dynamic {
        let Some((camera, at)) = &self.camera else { return Dynamic::UNIT };
        match camera.viewport_to_world(at, point) {
            Ok(ray) => {
                let mut m = Map::new();
                m.insert("origin".into(), Dynamic::from(ray.origin));
                m.insert("direction".into(), Dynamic::from(*ray.direction));
                Dynamic::from_map(m)
            }
            Err(_) => Dynamic::UNIT,
        }
    }

    /// Where a world point is on the screen (pixels from the top left), or
    /// `()` behind the camera or without one.
    fn to_screen(&self, point: Vec3) -> Dynamic {
        let Some((camera, at)) = &self.camera else { return Dynamic::UNIT };
        camera.world_to_viewport(at, point).map(|p| Dynamic::from(Vec3::new(p.x, p.y, 0.0))).unwrap_or(Dynamic::UNIT)
    }
}

type Shared = Arc<Mutex<Ctx>>;

fn lock(ctx: &Shared) -> MutexGuard<'_, Ctx> {
    ctx.lock().unwrap_or_else(|e| e.into_inner())
}

/// Handle to an entity, as seen by scripts (`this`, `find(..)`, `spawn(..)`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScriptEntity {
    pub id: u64,
}

#[derive(Resource)]
pub struct ScriptHost {
    engine: Engine,
    /// The same engine with the debugger hook (runs while breakpoints are armed).
    debug_engine: Engine,
    ctx: Shared,
    /// Breakpoints and the recording in progress (see `debug`).
    dbg: debug::DebugHandle,
    /// Compiled scripts (or why they don't compile), until their file changes.
    asts: HashMap<String, Result<AST, String>>,
    errors_logged: HashMap<String, String>,
    /// Per entity: smoothed script time (ms) and the latest error (for [`ScriptState`]).
    cost_ms: HashMap<Entity, f32>,
    entity_errors: HashMap<Entity, String>,
    state_refreshed: f64,
    /// Messages to deliver at the start of the next frame, per target entity.
    inbox: HashMap<u64, Vec<(String, Dynamic, u64)>>,
    /// `time()` when Play started; reset when leaving Play.
    play_start: Option<f64>,
    /// The next run rebuilds the scripts' entity snapshot whole: set at Stop
    /// (so the next Play starts fresh) and after a run without scripts (its
    /// change ticks went by unseen). Otherwise only what changed, and what
    /// lost a part ([`SnapshotRemovals`]), is refreshed.
    snapshot_stale: bool,
    /// Scripts that call `raycast` or an overlap query (they need a collider
    /// snapshot each frame).
    #[cfg(feature = "physics")]
    collider_query_paths: std::collections::HashSet<String>,
}

fn normalize_key(name: &str) -> String {
    let n = name.trim();
    let lower = n.to_ascii_lowercase();
    match lower.as_str() {
        "up" => "ArrowUp".into(),
        "down" => "ArrowDown".into(),
        "left" => "ArrowLeft".into(),
        "right" => "ArrowRight".into(),
        "shift" => "ShiftLeft".into(),
        "ctrl" | "control" => "ControlLeft".into(),
        "alt" => "AltLeft".into(),
        "esc" => "Escape".into(),
        "return" => "Enter".into(),
        _ if n.len() == 1 && n.chars().all(|c| c.is_ascii_alphabetic()) => format!("Key{}", n.to_ascii_uppercase()),
        _ if n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()) => format!("Digit{n}"),
        _ => {
            let mut c = n.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        }
    }
}

fn err(msg: impl Into<String>) -> Box<EvalAltResult> {
    msg.into().into()
}

impl ScriptHost {
    /// Before a script callback runs (named in a breakpoint's trace).
    fn begin_call(&self, name: &str) {
        let mut g = debug::dlock(&self.dbg);
        if g.armed {
            g.call = name.to_string();
        }
    }

    /// After a callback: the trace it recorded, if a breakpoint was hit (one per frame).
    fn end_call(&self, hit: &mut Option<ScriptTrace>) {
        if let Some(t) = debug::take_trace(&self.dbg, &self.ctx) {
            debug::dlock(&self.dbg).armed = false;
            hit.get_or_insert(t);
        }
    }

    /// The engine to run scripts with this call.
    fn runner(&self) -> &Engine {
        if debug::dlock(&self.dbg).armed { &self.debug_engine } else { &self.engine }
    }

    /// The functions, methods and properties scripts can use.
    pub fn api(&self) -> editor_runtime::script_api::ScriptApi {
        self.api_and_unnamed().0
    }

    /// The API, the signatures whose arguments have no names yet, and the
    /// names without a doc.
    fn api_and_unnamed(&self) -> (editor_runtime::script_api::ScriptApi, Vec<String>, Vec<String>) {
        let mut api = editor_runtime::script_api::ScriptApi::from_signatures(&self.engine.gen_fn_signatures(false), &["Entity", "Vec3"]);
        let mut names: Vec<(&str, &[&str])> = api::PARAM_NAMES.to_vec();
        let mut docs: Vec<(&str, &str)> = api::DOCS.to_vec();
        names.extend_from_slice(player::PARAM_NAMES);
        docs.extend_from_slice(player::DOCS);
        names.extend_from_slice(animator::PARAM_NAMES);
        names.extend_from_slice(ik::PARAM_NAMES);
        docs.extend_from_slice(animator::DOCS);
        names.extend_from_slice(spline::PARAM_NAMES);
        docs.extend_from_slice(spline::DOCS);
        names.extend_from_slice(nav::PARAM_NAMES);
        docs.extend_from_slice(nav::DOCS);
        docs.extend_from_slice(ik::DOCS);
        names.extend_from_slice(effects::PARAM_NAMES);
        docs.extend_from_slice(effects::DOCS);
        names.extend_from_slice(promesh::PARAM_NAMES);
        docs.extend_from_slice(promesh::DOCS);
        names.extend_from_slice(particles::PARAM_NAMES);
        docs.extend_from_slice(particles::DOCS);
        names.extend_from_slice(mixer::PARAM_NAMES);
        docs.extend_from_slice(mixer::DOCS);
        #[cfg(feature = "physics")]
        {
            names.extend_from_slice(physics::PARAM_NAMES);
            docs.extend_from_slice(physics::DOCS);
        }
        let unnamed = api.name_params(&names);
        let undocumented = api.document(&docs);
        // Rhai's own math / string / array / map functions, after the editor's
        // (they keep Rhai's argument names).
        api.add_builtins(&self.engine.gen_fn_signatures(true), api::RHAI_BUILTINS);
        (api, unnamed, undocumented)
    }

    fn new() -> Self {
        let ctx: Shared = Arc::new(Mutex::new(Ctx { rng: 0x9E37_79B9_7F4A_7C15, next_pending: PENDING_BASE, ..default() }));
        // Two engines with the same functions: Rhai's debugger hook slows every statement
        // (15-25% in a tight loop) and can't be removed again, so the hooked copy only
        // runs while breakpoints are set. A compiled script (AST) runs on either.
        let engine = Self::build_engine(&ctx);
        let mut debug_engine = Self::build_engine(&ctx);
        let dbg = debug::DebugHandle::default();
        debug::install(&mut debug_engine, dbg.clone(), ctx.clone());
        Self {
            engine,
            debug_engine,
            ctx,
            dbg,
            asts: HashMap::new(),
            errors_logged: HashMap::new(),
            inbox: HashMap::new(),
            play_start: None,
            snapshot_stale: true,
            cost_ms: HashMap::new(),
            entity_errors: HashMap::new(),
            state_refreshed: f64::NEG_INFINITY,
            #[cfg(feature = "physics")]
            collider_query_paths: Default::default(),
        }
    }


    fn log_error_once(&mut self, key: &str, msg: String) {
        if self.errors_logged.get(key) != Some(&msg) {
            error!(target: "script", "{msg}");
            self.errors_logged.insert(key.to_string(), msg);
        }
    }

    /// Forget the compiled `paths` (their files changed): the next use reads
    /// them again, and reports an error again even if it is the same (the
    /// editor drops a file's errors when it is saved).
    pub(crate) fn forget(&mut self, paths: &[String]) {
        for p in paths {
            self.errors_logged.remove(p);
            if self.asts.remove(p).is_some() {
                info!(target: "script", "{p} changed: reloading");
            }
        }
    }

    /// The AST for a script path: compiled on first use and kept (an error
    /// too) until the file changes ([`ScriptHost::forget`]).
    fn ast(&mut self, root: &std::path::Path, path: &str) -> Result<AST, String> {
        if let Some(cached) = self.asts.get(path) {
            return cached.clone();
        }
        let compiled = self.compile(root, path);
        self.asts.insert(path.to_string(), compiled.clone());
        compiled
    }

    fn compile(&mut self, root: &std::path::Path, path: &str) -> Result<AST, String> {
        let full = root.join(path);
        let source = std::fs::read_to_string(&full).map_err(|e| format!("{}: {e}", full.display()))?;
        let mut ast = self.engine.compile(&source).map_err(|e| format!("{path}: {e}"))?;
        // Breakpoints match by source name.
        ast.set_source(path);
        // Mistakes that compile: a `\n` in a backtick string, code outside a fn.
        // (Not "x.rhai: ", so the editor does not take it for an error.)
        for l in editor_runtime::script_lint::lint(&source) {
            warn!(target: "script", "{path}:{}:{}: {}", l.line, l.column, l.message);
        }
        #[cfg(feature = "physics")]
        if ["raycast", "overlap_", "check_", "_cast", "closest_point"].iter().any(|f| source.contains(f)) {
            self.collider_query_paths.insert(path.to_string());
        } else {
            self.collider_query_paths.remove(path);
        }
        self.errors_logged.remove(path);
        Ok(ast)
    }
}


#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::ScriptHost;

    /// Every `.rhai` file under `dir`.
    fn rhai_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                rhai_files(&path, out);
            } else if path.extension().is_some_and(|x| x == "rhai") {
                out.push(path);
            }
        }
    }

    /// The template, the sample project's and the games' scripts have no
    /// lint warnings (a `\n` in a backtick string, code outside a fn).
    #[test]
    fn project_scripts_lint_clean() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = vec![root.join("crates/editor/src/templates/new_script.rhai")];
        rhai_files(&root.join("sample_project/assets"), &mut files);
        for game in std::fs::read_dir(root.join("games")).unwrap().flatten() {
            rhai_files(&game.path().join("assets"), &mut files);
        }
        assert!(files.len() > 10, "scripts not found: {}", files.len());
        let found: Vec<String> = files
            .iter()
            .flat_map(|f| {
                let source = std::fs::read_to_string(f).unwrap();
                editor_runtime::script_lint::lint(&source)
                    .into_iter()
                    .map(move |l| format!("{}:{}: {}", f.display(), l.line, l.message))
            })
            .collect();
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    /// Every sample script and the editor's "New script" template must parse.
    /// (The scripts are the twelve the sample project had before its scenes
    /// moved to Rust scripts; they are kept here as this crate's test scripts.)
    #[test]
    fn sample_scripts_and_template_compile() {
        let host = ScriptHost::new();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = vec![root.join("crates/editor/src/templates/new_script.rhai")];
        for entry in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sample_scripts")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|x| x == "rhai") {
                files.push(path);
            }
        }
        assert!(files.len() > 3, "sample scripts not found");
        for file in &files {
            let source = std::fs::read_to_string(file).unwrap().replace("{{NAME}}", "test");
            if let Err(e) = host.engine.compile(&source) {
                panic!("{}: {e}", file.display());
            }
        }
    }
}

#[cfg(test)]
mod api_tests {
    use super::*;
    use editor_runtime::script_api::ApiKind;

    #[test]
    fn scripts_reach_children_parent_and_globals() {
        let host = ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            let node = |name: &str, parent: Option<u64>, children: Vec<u64>| EntityData {
                name: name.into(),
                parent,
                children,
                ..default()
            };
            // Body(1) > Arm(2) > Hand(3); Body > Eye(4); Arm > Eye(5) (deeper).
            g.entities.insert(1, node("Body", None, vec![2, 4]));
            g.entities.insert(2, node("Arm", Some(1), vec![3, 5]));
            g.entities.insert(3, node("Hand", Some(2), vec![]));
            g.entities.insert(4, node("Eye", Some(1), vec![]));
            g.entities.insert(5, node("Eye", Some(2), vec![]));
        }
        let mut scope = Scope::new();
        scope.push("body", ScriptEntity { id: 1 });
        scope.push("hand", ScriptEntity { id: 3 });
        let eval = |scope: &mut Scope, code: &str| host.engine.eval_with_scope::<Dynamic>(scope, code).unwrap().to_string();
        assert_eq!(eval(&mut scope, "body.child(\"Hand\").name"), "Hand");
        assert_eq!(eval(&mut scope, "body.child(\"Eye\").id"), "4", "nearest first");
        assert_eq!(eval(&mut scope, "body.child(\"Arm/Eye\").id"), "5", "a path of child names");
        assert_eq!(eval(&mut scope, "body.child(\"Nope\") == ()"), "true");
        assert_eq!(eval(&mut scope, "hand.parent.parent.name"), "Body");
        assert_eq!(eval(&mut scope, "body.parent == ()"), "true");
        assert_eq!(eval(&mut scope, "body.children.len()"), "2");
        assert_eq!(eval(&mut scope, "global_set(\"class\", \"warden\"); global_get(\"class\")"), "warden");
        assert_eq!(eval(&mut scope, "global_get(\"missing\", 3)"), "3");
        assert_eq!(eval(&mut scope, "global_has(\"class\")"), "true");
        assert!(lock(&host.ctx).globals.contains_key("class"));
    }

    #[test]
    fn timers_fall_due_once_a_frame() {
        let mut timers = vec![
            ScriptTimer { function: "boom".into(), due: 2.0, every: None },
            ScriptTimer { function: "tick".into(), due: 1.0, every: Some(0.25) },
        ];
        assert_eq!(ScriptTimer::take_due(&mut timers, 0.5), Vec::<String>::new());
        assert_eq!(ScriptTimer::take_due(&mut timers, 1.0), vec!["tick"]);
        assert_eq!(timers[1].due, 1.25);
        // Far behind: one call, then the next time after now.
        assert_eq!(ScriptTimer::take_due(&mut timers, 2.1), vec!["boom", "tick"]);
        assert_eq!(timers, vec![ScriptTimer { function: "tick".into(), due: 2.25, every: Some(0.25) }]);
    }

    #[test]
    fn after_every_and_cancel_queue_on_the_calling_entity() {
        let host = ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            g.current_entity = 7;
            g.play_time = 10.0;
        }
        host.engine.run(r#"after(2, "boom"); every(0.5, "tick"); after(1.5, "beep"); cancel("boom"); every(0, "spin")"#).unwrap();
        let g = lock(&host.ctx);
        let got: Vec<(&str, f64, Option<f64>)> = g.timers[&7].iter().map(|t| (t.function.as_str(), t.due, t.every)).collect();
        assert_eq!(got, vec![("tick", 10.5, Some(0.5)), ("beep", 11.5, None), ("spin", 10.0, Some(0.001))]);
    }

    #[test]
    fn the_api_lists_rhai_builtins() {
        let api = ScriptHost::new().api();
        let get = |n: &str, k: ApiKind, r: &str| api.entries.iter().find(|e| e.name == n && e.kind == k && e.receiver == r);
        let sin = get("sin", ApiKind::Function, "").expect("sin");
        assert_eq!(sin.signatures, vec!["sin(x: f64) -> f64"]);
        assert!(!sin.doc.is_empty());
        let contains = get("contains", ApiKind::Method, "String").expect("string.contains");
        assert!(contains.signatures.iter().any(|s| s == "contains(match_string: String) -> bool"), "{:?}", contains.signatures);
        assert!(get("push", ApiKind::Method, "Array").is_some() && get("keys", ApiKind::Method, "Map").is_some());
        // Only the overloads scripts meet.
        let max = get("max", ApiKind::Function, "").expect("max");
        assert!(max.signatures.iter().all(|s| !s.contains("i8") && !s.contains("f32") && !s.contains("u128")), "{:?}", max.signatures);
        // The editor's own clamp stays the editor's.
        assert!(api.entries.iter().filter(|e| e.name == "clamp").all(|e| !e.doc.contains("Rhai")));
        let missing: Vec<&str> =
            api::RHAI_BUILTINS.iter().map(|(n, _)| *n).filter(|n| !api.entries.iter().any(|e| e.name == *n)).collect();
        assert!(missing.is_empty(), "RHAI_BUILTINS rows that match no Rhai function: {missing:?}");
    }

    #[test]
    fn find_returns_the_prefab_root_not_its_instance() {
        let host = ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            g.entities.insert(1, EntityData { name: "Rock".into(), children: vec![2], instance_wrapper: true, ..default() });
            g.entities.insert(2, EntityData { name: "Rock".into(), parent: Some(1), children: vec![0], ..default() });
            // A node of the rock's model with the same name, deeper down (lower id).
            g.entities.insert(0, EntityData { name: "Rock".into(), parent: Some(2), ..default() });
            g.entities.insert(3, EntityData { name: "Rocket".into(), ..default() });
        }
        let eval = |code: &str| host.engine.eval::<Dynamic>(code).unwrap().to_string();
        assert_eq!(eval("find(\"Rock\").id"), "2");
        assert_eq!(eval("find_all(\"Rock\").map(|e| e.id)"), "[0, 2, 3]");
        assert_eq!(eval("find(\"Rock\").parent.id"), "1", "the instance is still its parent");
    }

    #[test]
    fn child_objects_see_world_space() {
        let host = ScriptHost::new();
        {
            // A child at local (0, 0, -2) under a parent at (10, 0, 0) turned 90° left.
            let parent_world = Transform::from_xyz(10.0, 0.0, 0.0).with_rotation(Quat::from_rotation_y(90f32.to_radians()));
            lock(&host.ctx).entities.insert(
                1,
                EntityData { name: "Hero".into(), transform: Transform::from_xyz(0.0, 0.0, -2.0), parent_world, ..default() },
            );
        }
        let mut scope = Scope::new();
        scope.push("hero", ScriptEntity { id: 1 });
        let v = |scope: &mut Scope, code: &str| host.engine.eval_with_scope::<Vec3>(scope, code).unwrap();
        let near = |a: Vec3, b: Vec3| assert!(a.distance(b) < 1e-4, "{a} != {b}");
        // Local -Z under a parent turned left is world -X.
        near(v(&mut scope, "hero.forward"), Vec3::NEG_X);
        near(v(&mut scope, "hero.world_position"), Vec3::new(8.0, 0.0, 0.0));
        near(v(&mut scope, "hero.world_rotation"), Vec3::new(0.0, 90.0, 0.0));
        // look_at takes a world point: face +Z in the world.
        near(v(&mut scope, "hero.look_at(vec3(8.0, 0.0, 5.0)); hero.forward"), Vec3::Z);
        near(v(&mut scope, "hero.world_rotation = vec3(0.0, 0.0, 0.0); hero.forward"), Vec3::NEG_Z);
        near(v(&mut scope, "hero.rotation"), Vec3::new(0.0, -90.0, 0.0));
        // Setting the world position moves the local one to match.
        near(v(&mut scope, "hero.world_position = vec3(10.0, 1.0, 3.0); hero.position"), Vec3::new(-3.0, 1.0, 0.0));
        assert!(lock(&host.ctx).entities[&1].dirty_transform);
    }

    #[test]
    fn event_data_carries_entities() {
        let host = ScriptHost::new();
        let mut scope = Scope::new();
        scope.push("me", ScriptEntity { id: 42 });
        scope.push("fresh", ScriptEntity { id: PENDING_BASE });
        let d = host.engine.eval_with_scope::<Dynamic>(&mut scope, "#{ target: me, count: 5, list: [fresh] }").unwrap();
        let mut v = components::event_json(&d);
        assert_eq!(v, serde_json::json!({ "target": { "entity": 42 }, "count": 5, "list": [{ "entity": PENDING_BASE }] }));
        // An object instantiated this frame gets its real id.
        let real = Entity::from_raw_u32(9).unwrap();
        components::remap_event_entities(&mut v, &HashMap::from([(PENDING_BASE, real)]));
        assert_eq!(v["list"][0]["entity"], serde_json::json!(real.to_bits()));
        assert_eq!(components::event_json(&Dynamic::from("Goblin")), serde_json::json!("Goblin"));
    }

    #[test]
    fn the_api_lists_what_scripts_call() {
        let api = ScriptHost::new().api();
        let find = |n: &str, k: ApiKind| api.entries.iter().find(|e| e.name == n && e.kind == k);
        assert!(find("vec3", ApiKind::Function).is_some(), "{:#?}", api.entries.iter().take(20).collect::<Vec<_>>());
        assert!(find("position", ApiKind::Property).is_some_and(|e| e.receiver == "Entity"));
        assert!(find("rotate_y", ApiKind::Method).is_some_and(|e| e.receiver == "Entity"));
        assert!(find("x", ApiKind::Property).is_some_and(|e| e.receiver == "Vec3"));
        assert!(api.entries.len() > 40, "{} entries", api.entries.len());
    }

    #[test]
    fn every_argument_has_a_name() {
        let (api, unnamed, _) = ScriptHost::new().api_and_unnamed();
        assert!(unnamed.is_empty(), "add these to PARAM_NAMES (api.rs / physics.rs / player.rs / animator.rs): {unnamed:#?}");
        let mut names: Vec<(&str, &[&str])> = api::PARAM_NAMES.to_vec();
        names.extend_from_slice(player::PARAM_NAMES);
        names.extend_from_slice(animator::PARAM_NAMES);
        names.extend_from_slice(spline::PARAM_NAMES);
        names.extend_from_slice(nav::PARAM_NAMES);
        names.extend_from_slice(ik::PARAM_NAMES);
        names.extend_from_slice(effects::PARAM_NAMES);
        names.extend_from_slice(promesh::PARAM_NAMES);
        names.extend_from_slice(particles::PARAM_NAMES);
        names.extend_from_slice(mixer::PARAM_NAMES);
        #[cfg(feature = "physics")]
        names.extend_from_slice(physics::PARAM_NAMES);
        for (n, args) in names {
            let used = api.entries.iter().any(|e| {
                e.name == n && e.signatures.iter().any(|s| s.contains(&format!("({}: ", args[0])) && s.matches(": ").count() == args.len())
            });
            assert!(used, "PARAM_NAMES row ({n}, {args:?}) matches no function");
        }
        let rotate = api.entries.iter().find(|e| e.name == "rotate_y").unwrap();
        assert_eq!(rotate.signatures, vec!["rotate_y(degrees: f64)"]);
    }

    #[test]
    fn every_api_entry_has_a_doc() {
        let (api, _, undocumented) = ScriptHost::new().api_and_unnamed();
        assert!(undocumented.is_empty(), "add these to DOCS (api.rs / physics.rs / player.rs / animator.rs): {undocumented:#?}");
        let mut docs: Vec<(&str, &str)> = api::DOCS.to_vec();
        docs.extend_from_slice(player::DOCS);
        docs.extend_from_slice(animator::DOCS);
        docs.extend_from_slice(spline::DOCS);
        docs.extend_from_slice(nav::DOCS);
        docs.extend_from_slice(ik::DOCS);
        docs.extend_from_slice(effects::DOCS);
        docs.extend_from_slice(promesh::DOCS);
        docs.extend_from_slice(particles::DOCS);
        docs.extend_from_slice(mixer::DOCS);
        #[cfg(feature = "physics")]
        docs.extend_from_slice(physics::DOCS);
        for (n, doc) in docs {
            assert!(api.entries.iter().any(|e| e.name == n), "DOCS row {n} matches no API entry");
            assert!(doc.ends_with('.') && !doc.contains("  "), "DOCS row {n}: one or two full sentences");
        }
    }

    /// Every API name can be written in a script: Rhai reserves some words
    /// (`spawn`, `go`, `thread`…), and a function registered under one can never be called.
    #[test]
    fn every_api_name_parses_in_a_script() {
        let host = ScriptHost::new();
        let (api, _, _) = host.api_and_unnamed();
        for e in &api.entries {
            let src = match e.kind {
                editor_runtime::script_api::ApiKind::Function => format!("fn t() {{ {}(); }}", e.name),
                editor_runtime::script_api::ApiKind::Method => format!("fn t(x) {{ x.{}(); }}", e.name),
                editor_runtime::script_api::ApiKind::Property => format!("fn t(x) {{ x.{} }}", e.name),
            };
            assert!(host.engine.compile(&src).is_ok(), "`{}` can't be written in a script: {:?}", e.name, host.engine.compile(&src).err());
        }
        assert!(host.engine.compile("fn t() { instantiate(\"cube\", vec3(0.0, 1.0, 0.0)); }").is_ok());
    }
}

