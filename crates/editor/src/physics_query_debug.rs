//! The Physics Debugger's Queries (Unity's Physics Debugger ▸ Queries):
//! its own ray or shape cast ([`PhysicsDebugCast`], set up in the panel, by a
//! click and drag in the Scene view or by `editor.physics_debug_query`) and
//! the switch that records the queries scripts and game code make
//! ([`PhysicsQueryLog`]). The physics crate draws both in the Scene view;
//! the casts go through `PhysicsQueryHooks`, so they work in Edit mode
//! (colliders built from `Collider3d`) as in Play.

use bevy::prelude::*;
use editor_runtime::physics_debug::{DebugCastShape, PhysicsDebugCast, PhysicsQueryLog, QueryRecord, QuerySource, RecordedHit};
use editor_runtime::physics_query::{QueryFilter, QueryHit, QueryTriggers};
use serde_json::{Value, json};

use crate::remote::{entity_ref_json, json_vec3, p, p_bool, p_f32, p_str, vec3_json};
use crate::scene_queries::{filter_param, hit_json, hooks, point_or_entity};

const NO_PHYSICS: &str = "this editor runs without the physics plugin";

/// Run the debugger's cast as set up (its shape at `origin`, along
/// `direction`), keep it as the drawn result and return what it hit,
/// nearest first (only the nearest unless `all`).
pub fn run_cast(world: &mut World) -> Result<Vec<QueryHit>, String> {
    let cast = world.get_resource::<PhysicsDebugCast>().cloned().ok_or(NO_PHYSICS)?;
    let h = hooks(world).ok_or(NO_PHYSICS)?;
    let dir = cast.direction.try_normalize().ok_or("the direction can't be [0, 0, 0]")?;
    let filter = QueryFilter::new().with_layers(cast.layers).with_triggers(cast.triggers);
    let max = cast.max_distance.max(0.0);
    let (hits, record) = match cast.query_shape(cast.origin) {
        None => {
            let hits: Vec<QueryHit> = if cast.all {
                (h.raycast_all)(world, cast.origin, dir, max, &filter)
            } else {
                (h.raycast)(world, cast.origin, dir, max, &filter).into_iter().collect()
            };
            let record = QueryRecord::ray(cast.origin, dir, max, &hits, QuerySource::Debugger);
            (hits, record)
        }
        Some(shape) => {
            let hits: Vec<QueryHit> = if cast.all {
                (h.shape_cast_all)(world, &shape, dir, max, &filter)
            } else {
                (h.shape_cast)(world, &shape, dir, max, &filter).into_iter().collect()
            };
            let record = QueryRecord::cast(&shape, dir, max, &hits, QuerySource::Debugger);
            (hits, record)
        }
    };
    world.resource_mut::<PhysicsDebugCast>().result = Some(record);
    Ok(hits)
}

/// Switch "Show script queries" on or off.
pub fn set_recording(world: &mut World, on: bool) {
    if let Some(mut log) = world.get_resource_mut::<PhysicsQueryLog>() {
        log.set_enabled(on);
    }
}

fn recorded_hit_json(world: &World, h: &RecordedHit) -> Value {
    json!({
        "entity": entity_ref_json(world, h.entity),
        "body": h.body.map(|b| entity_ref_json(world, b)),
        "point": vec3_json(h.point),
        "normal": vec3_json(h.normal),
        "distance": (h.distance as f64 * 10000.0).round() / 10000.0,
    })
}

/// A recorded query for the API.
pub fn record_json(world: &World, r: &QueryRecord) -> Value {
    json!({
        "kind": r.kind(),
        "source": r.source.label(),
        "origin": vec3_json(r.origin),
        "direction": r.direction.map(vec3_json),
        "max_distance": if r.max_distance.is_finite() { json!(r.max_distance) } else { Value::Null },
        "hit": r.hit(),
        "hits": r.hits.iter().map(|h| recorded_hit_json(world, h)).collect::<Vec<_>>(),
        "overlapped": r.overlapped.iter().map(|e| entity_ref_json(world, *e)).collect::<Vec<_>>(),
    })
}

fn settings_json(c: &PhysicsDebugCast) -> Value {
    json!({
        "shape": c.shape.key(),
        "radius": c.radius,
        "half_extents": vec3_json(c.half_extents),
        "rotation": vec3_json(c.rotation),
        "height": c.height,
        "origin": vec3_json(c.origin),
        "direction": vec3_json(c.direction),
        "max_distance": c.max_distance,
        "all": c.all,
        "triggers": c.triggers.name(),
    })
}

/// Apply the API's cast settings to the debugger's cast.
fn apply_settings(world: &mut World, params: &Option<Value>, cast: &mut PhysicsDebugCast) -> Result<(), String> {
    if let Some(s) = p_str(params, "shape") {
        cast.shape = DebugCastShape::parse(&s)?;
    }
    if let Some(r) = p_f32(params, "radius") {
        cast.radius = r.abs();
    }
    match (p(params, "half_extents"), p(params, "size")) {
        (Some(h), _) => cast.half_extents = json_vec3(h)?.abs(),
        (None, Some(s)) => cast.half_extents = json_vec3(s)?.abs() * 0.5,
        (None, None) => {}
    }
    if let Some(r) = p(params, "rotation") {
        cast.rotation = json_vec3(r)?;
    }
    if let Some(h) = p_f32(params, "height") {
        cast.height = h.max(0.0);
    }
    if let Some(o) = p(params, "origin").cloned() {
        cast.origin = point_or_entity(world, &o)?;
    }
    if let Some(d) = p(params, "direction") {
        cast.direction = json_vec3(d)?.try_normalize().ok_or("'direction' can't be [0, 0, 0]")?;
    }
    if let Some(m) = p_f32(params, "max_distance") {
        cast.max_distance = m.max(0.0);
    }
    if let Some(all) = p_bool(params, "all") {
        cast.all = all;
    }
    // Layers and triggers as editor.raycast takes them (only what the call names changes).
    let f = filter_param(world, params, cast.triggers)?;
    if p(params, "layers").is_some() {
        cast.layers = f.layers;
    }
    cast.triggers = f.triggers;
    Ok(())
}

/// `editor.physics_debug_query`.
pub fn m_physics_debug_query(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let mut cast = world.get_resource::<PhysicsDebugCast>().cloned().ok_or(NO_PHYSICS)?;
    apply_settings(world, &params, &mut cast)?;
    let clear = p_bool(&params, "clear").unwrap_or(false);
    if clear {
        cast.result = None;
    }
    *world.resource_mut::<PhysicsDebugCast>() = cast;
    // Cast when asked, or when the call says where from.
    let cast_now = p_bool(&params, "cast").unwrap_or(p(&params, "origin").is_some());
    let mut ran = None;
    if cast_now && !clear {
        let hits = run_cast(world)?;
        ran = Some(hits.iter().map(|h| hit_json(world, h, "collider")).collect::<Vec<_>>());
    }
    if let Some(on) = p_bool(&params, "record_script_queries") {
        set_recording(world, on);
    }
    if let Some(frames) = p(&params, "frames").and_then(|v| v.as_u64())
        && let Some(mut log) = world.get_resource_mut::<PhysicsQueryLog>()
    {
        log.frames = frames.clamp(1, 600) as u32;
    }
    if let Some(on) = p_bool(&params, "tool") {
        let mut ui = world.get_resource_mut::<crate::ui::EditorUiState>().ok_or("the editor UI is not running")?;
        if on {
            ui.scene_tool = crate::ui::scene_tools::SceneTool::PhysicsQuery;
            ui.open_tab(crate::ui::EditorTab::PhysicsDebugger);
        } else if ui.scene_tool == crate::ui::scene_tools::SceneTool::PhysicsQuery {
            ui.scene_tool = crate::ui::scene_tools::SceneTool::None;
        }
    }
    let tool = world
        .get_resource::<crate::ui::EditorUiState>()
        .is_some_and(|ui| ui.scene_tool == crate::ui::scene_tools::SceneTool::PhysicsQuery);
    let cast = world.resource::<PhysicsDebugCast>().clone();
    let result = cast.result.as_ref().map(|r| record_json(world, r));
    let recording = match world.get_resource::<PhysicsQueryLog>() {
        Some(log) => {
            // The newest first, at most 20.
            let recent: Vec<Value> = log
                .shown()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .take(20)
                .map(|(age, r)| {
                    let mut row = record_json(world, r);
                    row["frames_ago"] = json!(age);
                    row
                })
                .collect();
            json!({ "on": log.enabled(), "frames": log.frames, "shown": log.shown_count(), "dropped": log.dropped, "recent": recent })
        }
        None => Value::Null,
    };
    Ok(json!({
        "settings": settings_json(&cast),
        "cast": ran.is_some(),
        "hits": ran,
        "result": result,
        "tool": tool,
        "recording": recording,
    }))
}

/// The default trigger rule's name, for the panel.
pub fn triggers_label(t: QueryTriggers) -> &'static str {
    match t {
        QueryTriggers::UseGlobal => "Use Global",
        QueryTriggers::Ignore => "Ignore",
        QueryTriggers::Collide => "Collide",
    }
}
