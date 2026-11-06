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

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use bevy::prelude::*;
use editor_runtime::scene::SceneAppExt;
use editor_runtime::script_debug::{ScriptBreakpoints, ScriptDebugSession, ScriptTrace};
use editor_runtime::{EditorOnly, MaterialSpec, MeshPrimitive, ReflectLiveState, SimulationState};
use rhai::{CallFnOptions, Dynamic, Engine, EvalAltResult, ImmutableString, Map, Scope, AST};

mod components;
mod debug;
pub mod params;
#[cfg(feature = "physics")]
mod physics;

/// Attach a Rhai script to an entity.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Script {
    /// Path relative to the assets folder, e.g. "scripts/spinner.rhai".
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

/// Where scripts are loaded from (the project's assets folder).
#[derive(Resource, Clone, Debug)]
pub struct ScriptRoot(pub PathBuf);

pub struct ScriptingPlugin {
    /// Assets folder that script paths are relative to.
    pub assets_dir: PathBuf,
}

impl Plugin for ScriptingPlugin {
    fn build(&self, app: &mut App) {
        let host = ScriptHost::new();
        // What scripts can call, for the editor's completion.
        let api = host.api();
        app.register_scene_component::<Script>("Scripting")
            .insert_resource(ScriptRoot(self.assets_dir.clone()))
            .insert_resource(host)
            .insert_resource(api)
            .add_message::<ScriptEvent>()
            .register_type::<ScriptState>()
            .init_resource::<params::ParamCache>()
            .add_systems(Update, params::sync_script_params)
            .init_resource::<ScriptBreakpoints>()
            .init_resource::<ScriptDebugSession>()
            .add_systems(OnEnter(SimulationState::Editing), (reset_scripts, |mut s: ResMut<ScriptDebugSession>| s.clear()));
        // Scripts see physics bodies the frame play starts (and drive characters before they move).
        #[cfg(feature = "physics")]
        app.add_systems(
            Update,
            run_scripts
                .run_if(in_state(SimulationState::Playing))
                .after(editor_physics::PhysicsSetupSystems::Apply)
                .before(editor_physics::PhysicsSetupSystems::Characters),
        );
        #[cfg(not(feature = "physics"))]
        app.add_systems(Update, run_scripts.run_if(in_state(SimulationState::Playing)));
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
    transform: Transform,
    world_position: Vec3,
    color: Option<Color>,
    visible: bool,
    dirty_transform: bool,
    dirty_color: bool,
    dirty_visible: bool,
}

#[derive(Clone, Debug)]
struct SpawnRequest {
    pending_id: u64,
    kind: String,
}

#[derive(Default)]
struct Ctx {
    entities: HashMap<u64, EntityData>,
    vars: HashMap<u64, Map>,
    destroy: Vec<u64>,
    spawns: Vec<SpawnRequest>,
    next_pending: u64,
    events: Vec<(u64, String, serde_json::Value)>,
    current_entity: u64,
    keys_down: Vec<String>,
    keys_just: Vec<String>,
    mouse_down: Vec<String>,
    mouse_just: Vec<String>,
    time: f64,
    dt: f64,
    rng: u64,
    current_script: String,
    /// Seconds since Play started (or since the first scripted frame).
    play_time: f64,
    /// Read-only world while a script runs (see `components`).
    world: Option<components::WorldPtr>,
    /// Queued component changes: (entity id, op).
    component_ops: Vec<(u64, components::ComponentOp)>,
    /// `Script.params` of the scripted entities that have any.
    params: HashMap<u64, editor_runtime::ScriptParams>,
    /// Messages sent this frame: (target id, name, data, sender id).
    messages: Vec<(u64, String, Dynamic, u64)>,
    #[cfg(feature = "physics")]
    phys: physics::PhysCtx,
}

const PENDING_BASE: u64 = u64::MAX / 2;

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
    asts: HashMap<String, (AST, Option<SystemTime>, f64)>,
    errors_logged: HashMap<String, String>,
    /// Per entity: smoothed script time (ms) and the latest error (for [`ScriptState`]).
    cost_ms: HashMap<Entity, f32>,
    entity_errors: HashMap<Entity, String>,
    state_refreshed: f64,
    /// Messages to deliver at the start of the next frame, per target entity.
    inbox: HashMap<u64, Vec<(String, Dynamic, u64)>>,
    /// `time()` when Play started; reset when leaving Play.
    play_start: Option<f64>,
    /// Scripts that call `raycast` (they need a collider snapshot each frame).
    #[cfg(feature = "physics")]
    raycast_paths: std::collections::HashSet<String>,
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
        editor_runtime::script_api::ScriptApi::from_signatures(&self.engine.gen_fn_signatures(false), &["Entity", "Vec3"])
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
            cost_ms: HashMap::new(),
            entity_errors: HashMap::new(),
            state_refreshed: f64::NEG_INFINITY,
            #[cfg(feature = "physics")]
            raycast_paths: Default::default(),
        }
    }

    /// An engine with every script function registered (they share `ctx`).
    fn build_engine(ctx: &Shared) -> Engine {
        let mut engine = Engine::new();
        engine.set_max_operations(2_000_000);
        engine.set_max_call_levels(64);
        // Rhai's debug-build defaults (32 / 16) reject ordinary code such as a string
        // interpolation inside two nested `if`s in a function.
        engine.set_max_expr_depths(128, 128);
        {
            let c = ctx.clone();
            engine.on_print(move |s| {
                let script = lock(&c).current_script.clone();
                info!(target: "script", "[{script}] {s}");
            });
            let c = ctx.clone();
            engine.on_debug(move |s, _src, pos| {
                let script = lock(&c).current_script.clone();
                debug!(target: "script", "[{script}:{pos}] {s}");
            });
        }

        // ---- Vec3 ---------------------------------------------------------
        engine
            .register_type_with_name::<Vec3>("Vec3")
            .register_fn("vec3", |x: f64, y: f64, z: f64| Vec3::new(x as f32, y as f32, z as f32))
            .register_fn("vec3", |x: i64, y: i64, z: i64| Vec3::new(x as f32, y as f32, z as f32))
            .register_fn("vec3", |v: f64| Vec3::splat(v as f32))
            .register_get_set("x", |v: &mut Vec3| v.x as f64, |v: &mut Vec3, x: f64| v.x = x as f32)
            .register_get_set("y", |v: &mut Vec3| v.y as f64, |v: &mut Vec3, y: f64| v.y = y as f32)
            .register_get_set("z", |v: &mut Vec3| v.z as f64, |v: &mut Vec3, z: f64| v.z = z as f32)
            .register_fn("+", |a: Vec3, b: Vec3| a + b)
            .register_fn("-", |a: Vec3, b: Vec3| a - b)
            .register_fn("-", |a: Vec3| -a)
            .register_fn("*", |a: Vec3, s: f64| a * s as f32)
            .register_fn("*", |s: f64, a: Vec3| a * s as f32)
            .register_fn("*", |a: Vec3, b: Vec3| a * b)
            .register_fn("/", |a: Vec3, s: f64| a / s as f32)
            .register_fn("==", |a: Vec3, b: Vec3| a == b)
            .register_fn("length", |v: &mut Vec3| v.length() as f64)
            .register_fn("normalized", |v: &mut Vec3| v.normalize_or_zero())
            .register_fn("dot", |a: Vec3, b: Vec3| a.dot(b) as f64)
            .register_fn("cross", |a: Vec3, b: Vec3| a.cross(b))
            .register_fn("lerp", |a: Vec3, b: Vec3, t: f64| a.lerp(b, t as f32))
            .register_fn("distance", |a: Vec3, b: Vec3| a.distance(b) as f64)
            .register_fn("to_string", |v: &mut Vec3| format!("({:.3}, {:.3}, {:.3})", v.x, v.y, v.z))
            .register_fn("to_debug", |v: &mut Vec3| format!("vec3({:.3}, {:.3}, {:.3})", v.x, v.y, v.z));

        // ---- math helpers --------------------------------------------------
        engine
            .register_fn("lerp", |a: f64, b: f64, t: f64| a + (b - a) * t)
            .register_fn("clamp", |v: f64, lo: f64, hi: f64| v.clamp(lo, hi))
            .register_fn("max", |a: f64, b: f64| a.max(b))
            .register_fn("min", |a: f64, b: f64| a.min(b))
            .register_fn("deg", |rad: f64| rad.to_degrees())
            .register_fn("rad", |deg: f64| deg.to_radians());
        {
            let c = ctx.clone();
            engine.register_fn("random", move || {
                let mut g = lock(&c);
                g.rng ^= g.rng << 13;
                g.rng ^= g.rng >> 7;
                g.rng ^= g.rng << 17;
                (g.rng >> 11) as f64 / (1u64 << 53) as f64
            });
            let c = ctx.clone();
            engine.register_fn("random_range", move |lo: f64, hi: f64| {
                let mut g = lock(&c);
                g.rng ^= g.rng << 13;
                g.rng ^= g.rng >> 7;
                g.rng ^= g.rng << 17;
                lo + (hi - lo) * ((g.rng >> 11) as f64 / (1u64 << 53) as f64)
            });
        }

        // ---- time & input --------------------------------------------------
        {
            let c = ctx.clone();
            engine.register_fn("time", move || lock(&c).time);
            let c = ctx.clone();
            engine.register_fn("delta_time", move || lock(&c).dt);
            let c = ctx.clone();
            engine.register_fn("play_time", move || lock(&c).play_time);
            // Inspector-editable parameters: `let speed = param("speed", 3.0);`.
            let c = ctx.clone();
            engine.register_fn("param", move |name: &str, default: Dynamic| -> Dynamic {
                let g = lock(&c);
                match g.params.get(&g.current_entity).and_then(|p| p.get(name)) {
                    Some(v) => params::to_dynamic(v, &default),
                    None => default,
                }
            });
            let c = ctx.clone();
            engine.register_fn("key_pressed", move |k: &str| lock(&c).keys_down.contains(&normalize_key(k)));
            let c = ctx.clone();
            engine.register_fn("key_just_pressed", move |k: &str| lock(&c).keys_just.contains(&normalize_key(k)));
            let c = ctx.clone();
            engine.register_fn("mouse_pressed", move |b: &str| lock(&c).mouse_down.iter().any(|m| m.eq_ignore_ascii_case(b)));
            let c = ctx.clone();
            engine.register_fn("mouse_just_pressed", move |b: &str| {
                lock(&c).mouse_just.iter().any(|m| m.eq_ignore_ascii_case(b))
            });
            let c = ctx.clone();
            engine.register_fn("axis", move |neg: &str, pos: &str| {
                let g = lock(&c);
                let n = g.keys_down.contains(&normalize_key(neg)) as i32;
                let p = g.keys_down.contains(&normalize_key(pos)) as i32;
                (p - n) as f64
            });
        }

        // ---- entities ------------------------------------------------------
        engine.register_type_with_name::<ScriptEntity>("Entity");
        macro_rules! with_entity {
            ($c:expr, $e:expr, |$d:ident| $body:expr) => {{
                let mut g = lock(&$c);
                match g.entities.get_mut(&$e.id) {
                    Some($d) => Ok($body),
                    None => Err(err(format!("entity {} no longer exists", $e.id))),
                }
            }};
        }
        {
            let c = ctx.clone();
            engine.register_get("id", |e: &mut ScriptEntity| e.id as i64);
            engine.register_fn("==", |a: ScriptEntity, b: ScriptEntity| a.id == b.id);
            engine.register_fn("to_string", |e: &mut ScriptEntity| format!("Entity({})", e.id));
            let c2 = c.clone();
            engine.register_get("name", move |e: &mut ScriptEntity| -> Result<ImmutableString, Box<EvalAltResult>> {
                with_entity!(c2, e, |d| d.name.clone().into())
            });
            let c2 = c.clone();
            engine.register_get("exists", move |e: &mut ScriptEntity| {
                let g = lock(&c2);
                g.entities.contains_key(&e.id) && !g.destroy.contains(&e.id)
            });
            let c2 = c.clone();
            engine.register_get_set(
                "position",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                        with_entity!(c3, e, |d| d.transform.translation)
                    }
                },
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.transform.translation = v;
                        d.dirty_transform = true;
                    })
                },
            );
            let c2 = c.clone();
            engine.register_get("world_position", move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                with_entity!(c2, e, |d| d.world_position)
            });
            let c2 = c.clone();
            engine.register_get_set(
                "scale",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                        with_entity!(c3, e, |d| d.transform.scale)
                    }
                },
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.transform.scale = v;
                        d.dirty_transform = true;
                    })
                },
            );
            // Rotation as Euler degrees (x = pitch, y = yaw, z = roll).
            let c2 = c.clone();
            engine.register_get_set(
                "rotation",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                        with_entity!(c3, e, |d| {
                            let (y, x, z) = d.transform.rotation.to_euler(EulerRot::YXZ);
                            Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
                        })
                    }
                },
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.transform.rotation =
                            Quat::from_euler(EulerRot::YXZ, v.y.to_radians(), v.x.to_radians(), v.z.to_radians());
                        d.dirty_transform = true;
                    })
                },
            );
            for (prop, dir) in [("forward", Vec3::NEG_Z), ("right", Vec3::X), ("up", Vec3::Y)] {
                let c2 = c.clone();
                engine.register_get(prop, move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| d.transform.rotation * dir)
                });
            }
            let c2 = c.clone();
            engine.register_get_set(
                "color",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                        with_entity!(c3, e, |d| {
                            let s = d.color.unwrap_or(Color::WHITE).to_srgba();
                            Vec3::new(s.red, s.green, s.blue)
                        })
                    }
                },
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.color = Some(Color::srgb(v.x, v.y, v.z));
                        d.dirty_color = true;
                    })
                },
            );
            let c2 = c.clone();
            engine.register_get_set(
                "visible",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<bool, Box<EvalAltResult>> { with_entity!(c3, e, |d| d.visible) }
                },
                move |e: &mut ScriptEntity, v: bool| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.visible = v;
                        d.dirty_visible = true;
                    })
                },
            );
            let c2 = c.clone();
            engine.register_fn("translate", move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                with_entity!(c2, e, |d| {
                    d.transform.translation += v;
                    d.dirty_transform = true;
                })
            });
            let c2 = c.clone();
            engine.register_fn(
                "translate_local",
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        let r = d.transform.rotation;
                        d.transform.translation += r * v;
                        d.dirty_transform = true;
                    })
                },
            );
            for (name, axis) in [("rotate_x", Vec3::X), ("rotate_y", Vec3::Y), ("rotate_z", Vec3::Z)] {
                let c2 = c.clone();
                engine.register_fn(name, move |e: &mut ScriptEntity, deg: f64| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.transform.rotate(Quat::from_axis_angle(axis, (deg as f32).to_radians()));
                        d.dirty_transform = true;
                    })
                });
            }
            let c2 = c.clone();
            engine.register_fn("look_at", move |e: &mut ScriptEntity, target: Vec3| -> Result<(), Box<EvalAltResult>> {
                with_entity!(c2, e, |d| {
                    if (target - d.transform.translation).length_squared() > 1e-8 {
                        d.transform.look_at(target, Vec3::Y);
                        d.dirty_transform = true;
                    }
                })
            });
            let c2 = c.clone();
            engine.register_fn("distance_to", move |e: &mut ScriptEntity, o: ScriptEntity| -> Result<f64, Box<EvalAltResult>> {
                let g = lock(&c2);
                let a = g.entities.get(&e.id).ok_or_else(|| err("entity no longer exists"))?;
                let b = g.entities.get(&o.id).ok_or_else(|| err("other entity no longer exists"))?;
                Ok(a.world_position.distance(b.world_position) as f64)
            });
            let c2 = c.clone();
            engine.register_fn("destroy", move |e: &mut ScriptEntity| {
                let mut g = lock(&c2);
                if !g.destroy.contains(&e.id) {
                    g.destroy.push(e.id);
                }
            });
            // Custom variables: `this.speed = 3` / `this.speed`.
            let c2 = c.clone();
            engine.register_indexer_get(move |e: &mut ScriptEntity, key: &str| -> Dynamic {
                lock(&c2).vars.get(&e.id).and_then(|m| m.get(key).cloned()).unwrap_or(Dynamic::UNIT)
            });
            let c2 = c.clone();
            engine.register_indexer_set(move |e: &mut ScriptEntity, key: &str, value: Dynamic| {
                lock(&c2).vars.entry(e.id).or_default().insert(key.into(), value);
            });
            let c2 = c.clone();
            engine.register_fn("has", move |e: &mut ScriptEntity, key: &str| {
                lock(&c2).vars.get(&e.id).is_some_and(|m| m.contains_key(key))
            });

            // Any reflected component: get / set / add / remove / has_component.
            let c2 = c.clone();
            engine.register_fn("get", move |e: &mut ScriptEntity, name: &str| -> Result<Dynamic, Box<EvalAltResult>> {
                let g = lock(&c2);
                let world = g.world.ok_or_else(|| err("get() only works while scripts run"))?;
                // SAFETY: see components::WorldPtr.
                let world = unsafe { &*world.0 };
                let entity = Entity::try_from_bits(e.id).ok_or_else(|| err("get(): entity spawned this frame; try next frame"))?;
                let Some((type_path, mut value)) = components::read_component(world, entity, name).map_err(err)? else {
                    return Ok(Dynamic::UNIT);
                };
                for (id, op) in &g.component_ops {
                    if let (true, components::ComponentOp::Set { type_path: t, patch }) = (*id == e.id, op)
                        && *t == type_path
                    {
                        components::merge(&mut value, patch);
                    }
                }
                Ok(components::json_to_dynamic(&value))
            });
            let c2 = c.clone();
            engine.register_fn("set", move |e: &mut ScriptEntity, name: &str, value: Dynamic| -> Result<(), Box<EvalAltResult>> {
                let mut g = lock(&c2);
                let world = g.world.ok_or_else(|| err("set() only works while scripts run"))?;
                // SAFETY: see components::WorldPtr.
                let type_path = components::type_path_of(unsafe { &*world.0 }, name).map_err(err)?;
                let patch = components::dynamic_to_json(&value).map_err(err)?;
                g.component_ops.push((e.id, components::ComponentOp::Set { type_path, patch }));
                Ok(())
            });
            let c2 = c.clone();
            engine.register_fn("add", move |e: &mut ScriptEntity, name: &str| -> Result<(), Box<EvalAltResult>> {
                let mut g = lock(&c2);
                let world = g.world.ok_or_else(|| err("add() only works while scripts run"))?;
                // SAFETY: see components::WorldPtr.
                let type_path = components::type_path_of(unsafe { &*world.0 }, name).map_err(err)?;
                g.component_ops.push((e.id, components::ComponentOp::Add { type_path }));
                Ok(())
            });
            let c2 = c.clone();
            engine.register_fn("remove", move |e: &mut ScriptEntity, name: &str| -> Result<(), Box<EvalAltResult>> {
                let mut g = lock(&c2);
                let world = g.world.ok_or_else(|| err("remove() only works while scripts run"))?;
                // SAFETY: see components::WorldPtr.
                let type_path = components::type_path_of(unsafe { &*world.0 }, name).map_err(err)?;
                g.component_ops.push((e.id, components::ComponentOp::Remove { type_path }));
                Ok(())
            });
            let c2 = c.clone();
            engine.register_fn("has_component", move |e: &mut ScriptEntity, name: &str| -> Result<bool, Box<EvalAltResult>> {
                let g = lock(&c2);
                let world = g.world.ok_or_else(|| err("has_component() only works while scripts run"))?;
                let Some(entity) = Entity::try_from_bits(e.id) else { return Ok(false) };
                // SAFETY: see components::WorldPtr.
                Ok(components::read_component(unsafe { &*world.0 }, entity, name).map_err(err)?.is_some())
            });

            // Messages between scripts: delivered next frame to `fn on_message(name, data, sender)`.
            let c2 = c.clone();
            engine.register_fn("send", move |target: ScriptEntity, name: &str, data: Dynamic| {
                let mut g = lock(&c2);
                let sender = g.current_entity;
                g.messages.push((target.id, name.to_string(), data, sender));
            });
            let c2 = c.clone();
            engine.register_fn("send", move |target: &str, name: &str, data: Dynamic| {
                let mut g = lock(&c2);
                let sender = g.current_entity;
                let ids: Vec<u64> = g.entities.iter().filter(|(_, d)| d.name == target).map(|(id, _)| *id).collect();
                for id in ids {
                    g.messages.push((id, name.to_string(), data.clone(), sender));
                }
            });
            let c2 = c.clone();
            engine.register_fn("broadcast", move |name: &str, data: Dynamic| {
                let mut g = lock(&c2);
                let sender = g.current_entity;
                // u64::MAX = every scripted entity.
                g.messages.push((u64::MAX, name.to_string(), data, sender));
            });

            // Globals: find / spawn / destroy.
            let c2 = c.clone();
            engine.register_fn("find", move |name: &str| -> Dynamic {
                let g = lock(&c2);
                match g.entities.iter().filter(|(_, d)| d.name == name).map(|(id, _)| *id).min() {
                    Some(id) => Dynamic::from(ScriptEntity { id }),
                    None => Dynamic::UNIT,
                }
            });
            let c2 = c.clone();
            engine.register_fn("find_all", move |prefix: &str| -> rhai::Array {
                let g = lock(&c2);
                let mut ids: Vec<u64> = g.entities.iter().filter(|(_, d)| d.name.starts_with(prefix)).map(|(id, _)| *id).collect();
                ids.sort();
                ids.into_iter().map(|id| Dynamic::from(ScriptEntity { id })).collect()
            });
            let c2 = c.clone();
            let spawn = move |kind: &str, pos: Vec3| -> ScriptEntity {
                let mut g = lock(&c2);
                let id = g.next_pending;
                g.next_pending += 1;
                g.entities.insert(
                    id,
                    EntityData {
                        name: kind.to_string(),
                        transform: Transform::from_translation(pos),
                        world_position: pos,
                        color: None,
                        visible: true,
                        dirty_transform: true,
                        ..default()
                    },
                );
                g.spawns.push(SpawnRequest { pending_id: id, kind: kind.to_string() });
                ScriptEntity { id }
            };
            let s2 = spawn.clone();
            engine.register_fn("spawn", move |kind: &str, pos: Vec3| s2(kind, pos));
            engine.register_fn("spawn", move |kind: &str| spawn(kind, Vec3::ZERO));
            let c2 = c.clone();
            engine.register_fn("destroy", move |e: ScriptEntity| {
                let mut g = lock(&c2);
                if !g.destroy.contains(&e.id) {
                    g.destroy.push(e.id);
                }
            });
        }

        // ---- events for other plugins ------------------------------------
        {
            let c = ctx.clone();
            let emit = move |name: &str, data: Dynamic| {
                let value = rhai::serde::from_dynamic::<serde_json::Value>(&data).unwrap_or(serde_json::Value::Null);
                let mut g = lock(&c);
                let sender = g.current_entity;
                g.events.push((sender, name.to_string(), value));
            };
            let e2 = emit.clone();
            engine.register_fn("emit", move |name: &str| e2(name, Dynamic::UNIT));
            let e2 = emit.clone();
            engine.register_fn("emit", move |name: &str, data: Dynamic| e2(name, data));
            let e2 = emit.clone();
            engine.register_fn("play_sound", move |path: &str| e2("play_sound", Dynamic::from(path.to_string())));
            let e2 = emit.clone();
            engine.register_fn("set_text", move |target: &str, text: Dynamic| {
                let mut m = Map::new();
                m.insert("target".into(), Dynamic::from(target.to_string()));
                m.insert("text".into(), Dynamic::from(text.to_string()));
                e2("set_text", Dynamic::from_map(m))
            });
        }

        #[cfg(feature = "physics")]
        physics::register(&mut engine, ctx);

        engine
    }

    fn log_error_once(&mut self, key: &str, msg: String) {
        if self.errors_logged.get(key) != Some(&msg) {
            error!(target: "script", "{msg}");
            self.errors_logged.insert(key.to_string(), msg);
        }
    }

    /// Get (compile / hot-reload) the AST for a script path.
    fn ast(&mut self, root: &std::path::Path, path: &str, now: f64) -> Result<AST, String> {
        let full = root.join(path);
        if let Some((ast, mtime, checked)) = self.asts.get_mut(path) {
            if now - *checked < 0.5 {
                return Ok(ast.clone());
            }
            *checked = now;
            let current = std::fs::metadata(&full).and_then(|m| m.modified()).ok();
            if current == *mtime {
                return Ok(ast.clone());
            }
        }
        let source = std::fs::read_to_string(&full).map_err(|e| format!("{}: {e}", full.display()))?;
        let mut ast = self.engine.compile(&source).map_err(|e| format!("{path}: {e}"))?;
        // Breakpoints match by source name.
        ast.set_source(path);
        let mtime = std::fs::metadata(&full).and_then(|m| m.modified()).ok();
        #[cfg(feature = "physics")]
        if source.contains("raycast") {
            self.raycast_paths.insert(path.to_string());
        } else {
            self.raycast_paths.remove(path);
        }
        if self.asts.contains_key(path) {
            info!(target: "script", "reloaded {path}");
        }
        self.asts.insert(path.to_string(), (ast.clone(), mtime, now));
        self.errors_logged.remove(path);
        Ok(ast)
    }
}

fn has_fn(ast: &AST, name: &str) -> bool {
    ast.iter_functions().any(|f| f.name == name)
}

/// Exclusive system: run every script once per frame.
pub fn run_scripts(world: &mut World) {
    let root = world.resource::<ScriptRoot>().0.clone();
    let (now, dt) = {
        let t = world.resource::<Time>();
        (t.elapsed_secs_f64(), t.delta_secs_f64())
    };

    // Scripted entities (add instance state where missing).
    let mut q = world.query_filtered::<(Entity, &Script, Option<&ScriptInstance>), Without<EditorOnly>>();
    let scripted: Vec<(Entity, String, bool)> =
        q.iter(world).map(|(e, s, i)| (e, s.path.trim().to_string(), i.is_some())).collect();
    let script_params: HashMap<u64, editor_runtime::ScriptParams> = q
        .iter(world)
        .filter(|(_, s, _)| !s.params.0.is_empty())
        .map(|(e, s, _)| (e.to_bits(), s.params.clone()))
        .collect();
    if scripted.is_empty() {
        return;
    }
    for (e, _, has_instance) in &scripted {
        if !has_instance {
            world.entity_mut(*e).insert(ScriptInstance::default());
        }
    }

    // Snapshot the world for scripts.
    world.resource_scope::<ScriptHost, _>(|world, mut host| {
        // Compile first, so we know which physics data the scripts need.
        #[cfg(feature = "physics")]
        let needs_colliders = scripted.iter().any(|(_, path, _)| {
            !path.is_empty() && host.ast(&root, path, now).is_ok() && host.raycast_paths.contains(path)
        });
        #[cfg(feature = "physics")]
        let collisions = physics::collect_collisions(world);
        let play_time = now - *host.play_start.get_or_insert(now);
        // Breakpoints are armed while some are set and no trace is being looked at.
        {
            let bps = world.get_resource::<ScriptBreakpoints>().map(|b| b.all()).unwrap_or_default();
            let looking = world.get_resource::<ScriptDebugSession>().is_some_and(|s| s.trace.is_some());
            let mut g = debug::dlock(&host.dbg);
            g.armed = !bps.is_empty() && !looking;
            g.breakpoints = bps;
            g.recording = None;
        }
        let mut hit: Option<ScriptTrace> = None;
        {
            let mut ctx = lock(&host.ctx);
            ctx.entities.clear();
            ctx.destroy.clear();
            ctx.spawns.clear();
            ctx.next_pending = PENDING_BASE;
            ctx.time = now;
            ctx.dt = dt;
            ctx.component_ops.clear();
            ctx.messages.clear();
            ctx.play_time = play_time;
            ctx.params = script_params;
            let mut q = world.query_filtered::<
                (Entity, Option<&Name>, &Transform, Option<&GlobalTransform>, Option<&MaterialSpec>, Option<&Visibility>),
                Without<EditorOnly>,
            >();
            for (e, name, t, gt, mat, vis) in q.iter(world) {
                ctx.entities.insert(
                    e.to_bits(),
                    EntityData {
                        name: name.map(|n| n.as_str().to_string()).unwrap_or_default(),
                        transform: *t,
                        world_position: gt.map(|g| g.translation()).unwrap_or(t.translation),
                        color: mat.map(|m| m.base_color),
                        visible: vis.is_none_or(|v| *v != Visibility::Hidden),
                        ..default()
                    },
                );
            }
            let keys = world.resource::<ButtonInput<KeyCode>>();
            ctx.keys_down = keys.get_pressed().map(|k| format!("{k:?}")).collect();
            ctx.keys_just = keys.get_just_pressed().map(|k| format!("{k:?}")).collect();
            let mouse = world.resource::<ButtonInput<MouseButton>>();
            ctx.mouse_down = mouse.get_pressed().map(|b| format!("{b:?}")).collect();
            ctx.mouse_just = mouse.get_just_pressed().map(|b| format!("{b:?}")).collect();
            // Per-entity variables live in ScriptInstance.
            ctx.vars.clear();
            for (e, _, _) in &scripted {
                if let Some(inst) = world.get::<ScriptInstance>(*e) {
                    ctx.vars.insert(e.to_bits(), inst.vars.clone());
                }
            }
            #[cfg(feature = "physics")]
            physics::snapshot(world, &mut ctx, needs_colliders);
        }

        // Run scripts.
        let mut started_now: Vec<Entity> = Vec::new();
        let mut frame_errors: HashMap<Entity, String> = HashMap::new();
        let mut frame_costs: HashMap<Entity, f32> = HashMap::new();
        for (e, path, _) in &scripted {
            if path.is_empty() {
                continue;
            }
            let ast = match host.ast(&root, path, now) {
                Ok(a) => a,
                Err(msg) => {
                    frame_errors.insert(*e, msg.clone());
                    host.log_error_once(path, msg);
                    continue;
                }
            };
            let timer = std::time::Instant::now();
            let (started, loaded_path) = world
                .get::<ScriptInstance>(*e)
                .map(|i| (i.started, i.loaded_path.clone()))
                .unwrap_or_default();
            let started = started && loaded_path == *path;
            {
                let mut g = lock(&host.ctx);
                g.current_script = path.clone();
                g.current_entity = e.to_bits();
            }
            let mut this = Dynamic::from(ScriptEntity { id: e.to_bits() });
            let mut scope = Scope::new();
            // Scripts may read components through this while they run.
            lock(&host.ctx).world = Some(components::WorldPtr(&*world as *const World));
            // Messages sent to this entity last frame.
            if let Some(inbox) = host.inbox.remove(&e.to_bits())
                && has_fn(&ast, "on_message")
            {
                for (name, data, sender) in inbox {
                    let sender = Dynamic::from(ScriptEntity { id: sender });
                    let opts = CallFnOptions::new().eval_ast(false).bind_this_ptr(&mut this);
                    let args = (Dynamic::from(ImmutableString::from(name)), data, sender);
                    host.begin_call("on_message");
                    if let Err(er) = host.runner().call_fn_with_options::<Dynamic>(opts, &mut scope, &ast, "on_message", args) {
                        let msg = format!("{path}: on_message(): {er}");
                        frame_errors.insert(*e, msg.clone());
                        host.log_error_once(&format!("{path}#on_message"), msg);
                    }
                    host.end_call(&mut hit);
                }
            }
            if !started {
                started_now.push(*e);
                if has_fn(&ast, "start") {
                    let opts = CallFnOptions::new().eval_ast(false).bind_this_ptr(&mut this);
                    host.begin_call("start");
                    if let Err(er) = host.runner().call_fn_with_options::<Dynamic>(opts, &mut scope, &ast, "start", ()) {
                        let msg = format!("{path}: start(): {er}");
                        frame_errors.insert(*e, msg.clone());
                        host.log_error_once(&format!("{path}#start"), msg);
                    }
                    host.end_call(&mut hit);
                }
            }
            if has_fn(&ast, "update") {
                let opts = CallFnOptions::new().eval_ast(false).bind_this_ptr(&mut this);
                host.begin_call("update");
                if let Err(er) = host.runner().call_fn_with_options::<Dynamic>(opts, &mut scope, &ast, "update", (dt,)) {
                    let msg = format!("{path}: update(): {er}");
                    frame_errors.insert(*e, msg.clone());
                    host.log_error_once(&format!("{path}#update"), msg);
                }
                host.end_call(&mut hit);
            }
            #[cfg(feature = "physics")]
            if let Some(list) = collisions.get(e) {
                for (other, trigger) in list {
                    let f = if *trigger { "on_trigger" } else { "on_collision" };
                    if !has_fn(&ast, f) {
                        continue;
                    }
                    let other = Dynamic::from(ScriptEntity { id: other.to_bits() });
                    let opts = CallFnOptions::new().eval_ast(false).bind_this_ptr(&mut this);
                    host.begin_call(f);
                    if let Err(er) = host.runner().call_fn_with_options::<Dynamic>(opts, &mut scope, &ast, f, (other,)) {
                        let msg = format!("{path}: {f}(): {er}");
                        frame_errors.insert(*e, msg.clone());
                        host.log_error_once(&format!("{path}#{f}"), msg);
                    }
                    host.end_call(&mut hit);
                }
            }
            frame_costs.insert(*e, timer.elapsed().as_secs_f32() * 1000.0);
        }

        // Apply results.
        let ctx_arc = host.ctx.clone();
        let mut ctx = lock(&ctx_arc);
        ctx.world = None;
        // Messages are delivered next frame (u64::MAX = every scripted entity).
        host.inbox.clear();
        for (target, name, data, sender) in std::mem::take(&mut ctx.messages) {
            if target == u64::MAX {
                for (e, _, _) in &scripted {
                    host.inbox.entry(e.to_bits()).or_default().push((name.clone(), data.clone(), sender));
                }
            } else {
                host.inbox.entry(target).or_default().push((name, data, sender));
            }
        }
        for (e, path, _) in &scripted {
            if let Some(mut inst) = world.get_mut::<ScriptInstance>(*e) {
                if let Some(vars) = ctx.vars.remove(&e.to_bits()) {
                    inst.vars = vars;
                }
                if started_now.contains(e) {
                    inst.started = true;
                    inst.loaded_path = path.clone();
                }
            }
        }
        // Live script state for the Inspector.
        for (e, cost) in frame_costs {
            let avg = host.cost_ms.entry(e).or_insert(cost);
            *avg = *avg * 0.9 + cost * 0.1;
        }
        for (e, _, _) in &scripted {
            match frame_errors.remove(e) {
                Some(msg) => {
                    host.entity_errors.insert(*e, msg);
                }
                None => {
                    host.entity_errors.remove(e);
                }
            }
        }
        if now - host.state_refreshed >= 0.25 || now < host.state_refreshed {
            host.state_refreshed = now;
            for (e, _, _) in &scripted {
                let variables =
                    world.get::<ScriptInstance>(*e).map(|i| format_vars(&i.vars, &ctx.entities)).unwrap_or_default();
                let state = ScriptState {
                    variables,
                    last_error: host.entity_errors.get(e).cloned().unwrap_or_default(),
                    cpu_ms: host.cost_ms.get(e).copied().unwrap_or_default(),
                };
                if let Ok(mut ec) = world.get_entity_mut(*e) {
                    ec.insert(state);
                }
            }
        }
        let mut spawned: HashMap<u64, Entity> = HashMap::new();
        let spawns = std::mem::take(&mut ctx.spawns);
        for req in spawns {
            let data = ctx.entities.get(&req.pending_id).cloned().unwrap_or_default();
            let mut ec = world.spawn((Name::new(data.name.clone()), data.transform, Visibility::default()));
            let kind = req.kind.to_ascii_lowercase();
            if let Some(p) = MeshPrimitive::from_name(&kind) {
                ec.insert((p, MaterialSpec { base_color: data.color.unwrap_or(Color::srgb(0.8, 0.8, 0.8)), ..default() }));
            } else if kind.ends_with(".glb") || kind.ends_with(".gltf") {
                ec.insert(editor_runtime::GltfModel { path: req.kind.clone(), scene: 0 });
            }
            spawned.insert(req.pending_id, ec.id());
        }
        for (id, data) in ctx.entities.iter() {
            let entity = match spawned.get(id) {
                Some(e) => *e,
                None => match Entity::try_from_bits(*id) {
                    Some(e) => e,
                    None => continue,
                },
            };
            let Ok(mut ec) = world.get_entity_mut(entity) else { continue };
            if data.dirty_transform
                && let Some(mut t) = ec.get_mut::<Transform>()
            {
                *t = data.transform;
            }
            if data.dirty_color
                && let (Some(c), Some(mut m)) = (data.color, ec.get_mut::<MaterialSpec>())
            {
                m.base_color = c;
            }
            if data.dirty_visible
                && let Some(mut v) = ec.get_mut::<Visibility>()
            {
                *v = if data.visible { Visibility::Inherited } else { Visibility::Hidden };
            }
        }
        #[cfg(feature = "physics")]
        physics::apply(world, &mut ctx, &spawned);
        let ops: Vec<(Entity, components::ComponentOp)> = std::mem::take(&mut ctx.component_ops)
            .into_iter()
            .filter_map(|(id, op)| spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id)).map(|e| (e, op)))
            .collect();
        let destroy = std::mem::take(&mut ctx.destroy);
        let events = std::mem::take(&mut ctx.events);
        drop(ctx);
        components::apply_ops(world, ops);
        if let Some(trace) = hit {
            let at = trace.steps.first().map_or(0, |s| s.line);
            info!(target: "script", "breakpoint: {}:{at} in {}() on {} (game paused)", trace.script, trace.call, trace.entity_name);
            world.resource_mut::<ScriptDebugSession>().start(trace);
            world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Paused);
        }
        for (sender, name, data) in events {
            if let Some(entity) = Entity::try_from_bits(sender) {
                world.write_message(ScriptEvent { entity, name, data });
            }
        }
        for id in destroy {
            let entity = spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id));
            if let Some(e) = entity
                && let Ok(ec) = world.get_entity_mut(e)
            {
                ec.despawn();
            }
        }
    });
}

fn reset_scripts(
    mut commands: Commands,
    q: Query<Entity, Or<(With<ScriptInstance>, With<ScriptState>)>>,
    mut host: ResMut<ScriptHost>,
) {
    for e in &q {
        commands.entity(e).remove::<(ScriptInstance, ScriptState)>();
    }
    host.errors_logged.clear();
    host.cost_ms.clear();
    host.entity_errors.clear();
    host.state_refreshed = f64::NEG_INFINITY;
    host.inbox.clear();
    host.play_start = None;
}

/// `name = value` lines for the Inspector (sorted by name).
fn format_vars(vars: &Map, entities: &HashMap<u64, EntityData>) -> String {
    let mut lines: Vec<String> = vars.iter().map(|(k, v)| format!("{k} = {}", format_value(v, entities))).collect();
    lines.sort();
    lines.join("\n")
}

fn format_value(v: &Dynamic, entities: &HashMap<u64, EntityData>) -> String {
    if let Some(v) = v.clone().try_cast::<Vec3>() {
        return format!("vec3({:.2}, {:.2}, {:.2})", v.x, v.y, v.z);
    }
    if let Some(e) = v.clone().try_cast::<ScriptEntity>() {
        return match entities.get(&e.id) {
            Some(d) => format!("entity \"{}\"", d.name),
            None => "entity (gone)".into(),
        };
    }
    if let Ok(f) = v.as_float() {
        return format!("{f:.3}");
    }
    let mut s = v.to_string();
    if s.chars().count() > 80 {
        s = s.chars().take(77).collect::<String>() + "...";
    }
    s
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::ScriptHost;

    /// Every sample script and the editor's "New script" template must parse.
    #[test]
    fn sample_scripts_and_template_compile() {
        let host = ScriptHost::new();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = vec![root.join("crates/editor/src/templates/new_script.rhai")];
        for entry in std::fs::read_dir(root.join("sample_project/assets/scripts")).unwrap() {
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
    fn the_api_lists_what_scripts_call() {
        let api = ScriptHost::new().api();
        let find = |n: &str, k: ApiKind| api.entries.iter().find(|e| e.name == n && e.kind == k);
        assert!(find("vec3", ApiKind::Function).is_some(), "{:#?}", api.entries.iter().take(20).collect::<Vec<_>>());
        assert!(find("position", ApiKind::Property).is_some_and(|e| e.receiver == "Entity"));
        assert!(find("rotate_y", ApiKind::Method).is_some_and(|e| e.receiver == "Entity"));
        assert!(find("x", ApiKind::Property).is_some_and(|e| e.receiver == "Vec3"));
        assert!(api.entries.len() > 40, "{} entries", api.entries.len());
    }
}

