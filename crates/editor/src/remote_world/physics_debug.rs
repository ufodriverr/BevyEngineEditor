//! `editor.physics_debug`: the Physics Debugger for the API (its draw
//! settings, the simulation's size, one body's state).

use editor_runtime::physics_debug::{BodyInfo, BodyPush, ForceMode, PhysicsDebugQueries, PhysicsDebugSettings, PhysicsStats};

use super::*;

/// A rotation as Euler degrees [pitch, yaw, roll] (YXZ, as the API's rotations).
fn rotation_degrees(q: Quat) -> Vec3 {
    let (y, x, z) = q.to_euler(EulerRot::YXZ);
    Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
}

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
        "world_center_of_mass": v(b.world_center_of_mass),
        "inertia_tensor": v(b.inertia),
        "inertia_tensor_rotation": v(rotation_degrees(b.inertia_rotation)),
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

/// One body's simulated state as JSON (or why there is none).
fn body_info_json(world: &mut World, q: PhysicsDebugQueries, e: Entity) -> Result<Value, String> {
    match world.run_system_with(q.body, e).map_err(|e| e.to_string())? {
        Some(b) => Ok(body_json(world, &b)),
        None => Err(format!(
            "{} has no simulated body (bodies exist only while playing, on objects with a RigidBody3d or a Collider3d)",
            ops::entity_label(world, e)
        )),
    }
}

/// `editor.body_info`: the Rigidbody Info foldout (Unity's) for the API.
pub fn m_body_info(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let q = world.get_resource::<PhysicsDebugQueries>().copied().ok_or("this editor runs without the physics plugin")?;
    let e = entity_param(world, &params)?;
    body_info_json(world, q, e)
}

/// How long `editor.physics_apply`'s force / acceleration acts without a
/// `duration` (the Inspector's Apply row starts at the same).
const DEFAULT_PUSH_SECONDS: f32 = 1.0;

/// The pushes an `editor.physics_apply` call asks for.
fn pushes_param(params: &Option<Value>) -> Result<Vec<BodyPush>, String> {
    let mode = match p_str(params, "mode") {
        Some(m) => ForceMode::parse(&m)?,
        None => ForceMode::Force,
    };
    let relative = p_bool(params, "relative").unwrap_or(false);
    let at_point = p(params, "at_point").map(json_vec3).transpose()?;
    // Force / acceleration act this long (the Inspector's Duration; 0: one step).
    let seconds = p_f32(params, "duration").unwrap_or(DEFAULT_PUSH_SECONDS).max(0.0);
    let mut out = Vec::new();
    if let Some(f) = p(params, "force") {
        let vector = json_vec3(f)?;
        out.push(match at_point {
            // A force at a point acts for one step (no constant force at a point).
            Some(_) => BodyPush::Force { vector, mode, relative, at_point },
            None => BodyPush::Held { vector, torque: false, mode, relative, seconds },
        });
    }
    if let Some(t) = p(params, "torque") {
        out.push(BodyPush::Held { vector: json_vec3(t)?, torque: true, mode, relative, seconds });
    }
    if let Some(x) = p(params, "explosion") {
        let x = Some(x.clone());
        out.push(BodyPush::Explosion {
            force: p_f32(&x, "force").ok_or("explosion needs 'force'")?,
            center: json_vec3(p(&x, "center").ok_or("explosion needs 'center' [x, y, z]")?)?,
            radius: p_f32(&x, "radius").unwrap_or(0.0).max(0.0),
            upwards_modifier: p_f32(&x, "upwards_modifier").unwrap_or(0.0),
            mode,
        });
    }
    if out.is_empty() {
        return Err("nothing to apply: give 'force', 'torque' or 'explosion'".into());
    }
    Ok(out)
}

/// `editor.physics_apply`: the Inspector's Apply row (Unity's AddForce /
/// AddTorque / AddForceAtPosition / AddExplosionForce with a ForceMode) while playing.
pub fn m_physics_apply(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let q = world.get_resource::<PhysicsDebugQueries>().copied().ok_or("this editor runs without the physics plugin")?;
    let e = entity_param(world, &params)?;
    let pushes = pushes_param(&params)?;
    for push in &pushes {
        (q.push)(world, e, push)?;
    }
    Ok(json!({
        "applied": pushes.len(),
        "mode": p_str(&params, "mode").unwrap_or_else(|| "force".into()),
        "note": "force and acceleration act for 'duration' seconds (default 1; 0: the next physics step; at_point: one step); impulse and velocity_change at once",
        "body": body_info_json(world, q, e)?,
    }))
}
