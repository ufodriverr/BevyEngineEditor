//! `editor.physics_debug`: the Physics Debugger for the API (its draw
//! settings, the simulation's size, one body's state).

use editor_runtime::physics_debug::{BodyInfo, PhysicsDebugQueries, PhysicsDebugSettings, PhysicsStats};

use super::*;

fn settings_json(s: &PhysicsDebugSettings) -> Value {
    json!({
        "show_colliders": s.show_colliders,
        "show_static": s.show_static,
        "show_dynamic": s.show_dynamic,
        "show_kinematic": s.show_kinematic,
        "show_triggers": s.show_triggers,
        "show_sleeping": s.show_sleeping,
        "show_contacts": s.show_contacts,
    })
}

fn stats_json(s: &PhysicsStats) -> Value {
    json!({
        "dynamic_bodies": s.dynamic_bodies,
        "kinematic_bodies": s.kinematic_bodies,
        "static_bodies": s.static_bodies,
        "sleeping_bodies": s.sleeping_bodies,
        "colliders": s.colliders,
        "triggers": s.triggers,
        "pairs": s.pairs,
        "touching_pairs": s.touching_pairs,
        "contact_points": s.contact_points,
        "joints": s.joints,
    })
}

fn body_json(world: &World, b: &BodyInfo) -> Value {
    let v = |v: Vec3| json!([v.x, v.y, v.z]);
    json!({
        "body": entity_ref_json(world, b.body),
        "kind": b.kind.label(),
        "mass": b.mass,
        "center_of_mass": v(b.center_of_mass),
        "linear_velocity": v(b.linear_velocity),
        "speed": b.linear_velocity.length(),
        "angular_velocity": v(b.angular_velocity),
        "sleeping": b.sleeping,
        "colliders": b.colliders,
        "contacts": b.contacts.iter().map(|c| json!({
            "other": entity_ref_json(world, c.other_body.unwrap_or(c.other)),
            "collider": c.other.to_bits(),
            "points": c.points,
            "impulse": c.impulse,
            "penetration": c.penetration,
        })).collect::<Vec<_>>(),
    })
}

pub fn m_physics_debug(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let q = world.get_resource::<PhysicsDebugQueries>().copied().ok_or("this editor runs without the physics plugin")?;
    if let Some(changes) = p(&params, "settings").and_then(|v| v.as_object()).cloned() {
        let mut s = world.resource::<PhysicsDebugSettings>().clone();
        for (key, value) in &changes {
            let flag = value.as_bool().ok_or_else(|| format!("settings.{key}: expected true or false"))?;
            let field = match key.as_str() {
                "show_colliders" => &mut s.show_colliders,
                "show_static" => &mut s.show_static,
                "show_dynamic" => &mut s.show_dynamic,
                "show_kinematic" => &mut s.show_kinematic,
                "show_triggers" => &mut s.show_triggers,
                "show_sleeping" => &mut s.show_sleeping,
                "show_contacts" => &mut s.show_contacts,
                other => return Err(format!("unknown setting '{other}'")),
            };
            *field = flag;
        }
        *world.resource_mut::<PhysicsDebugSettings>() = s;
    }
    let playing = *world.resource::<State<editor_runtime::SimulationState>>().get() != editor_runtime::SimulationState::Editing;
    let stats = world.run_system(q.stats).map_err(|e| e.to_string())?;
    let body = if p(&params, "entity").is_some() {
        let e = entity_param(world, &params)?;
        world.run_system_with(q.body, e).map_err(|e| e.to_string())?.map(|b| body_json(world, &b))
    } else {
        None
    };
    Ok(json!({
        "playing": playing,
        "settings": settings_json(world.resource::<PhysicsDebugSettings>()),
        "stats": stats_json(&stats),
        "body": body,
    }))
}
