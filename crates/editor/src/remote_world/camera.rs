//! The editor camera: `editor.camera` and helpers for looking at points.

use super::*;

pub(super) fn camera_pose(cam: &EditorCamera) -> Value {
    json!({
        "position": vec3_json(cam.position()),
        "pivot": vec3_json(cam.pivot),
        "distance": round4(cam.distance),
        "yaw": round4(cam.yaw.to_degrees()),
        "pitch": round4(cam.pitch.to_degrees()),
        "forward": vec3_json(cam.rotation() * Vec3::NEG_Z),
    })
}

pub fn editor_camera_json(world: &mut World) -> Option<Value> {
    let mut q = world.query::<&EditorCamera>();
    q.iter(world).next().map(camera_pose)
}

/// A world point for a `[x, y, z]` or an entity reference (center of its bounds).
pub fn point_or_entity(world: &mut World, v: &Value) -> Result<Vec3, String> {
    if v.is_array() {
        return json_vec3(v);
    }
    let e = resolve_entity(world, v)?;
    Ok(ops::world_bounds(world, e)
        .map(|(c, _)| c)
        .unwrap_or_else(|| ops::compute_global_transform(world, e).translation()))
}

pub fn m_camera(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let position = p(&params, "position").map(json_vec3).transpose()?;
    let look_at = match p(&params, "look_at").cloned() {
        Some(v) => Some(point_or_entity(world, &v)?),
        None => None,
    };
    let pivot = p(&params, "pivot").map(json_vec3).transpose()?;
    let distance = p_f32(&params, "distance");
    let yaw = p_f32(&params, "yaw");
    let pitch = p_f32(&params, "pitch");
    let mut q = world.query::<(&mut EditorCamera, &mut Transform)>();
    let Some((mut cam, mut transform)) = q.iter_mut(world).next() else {
        return Err("the editor camera does not exist".into());
    };
    match (position, look_at) {
        (Some(pos), Some(target)) => {
            if (target - pos).length_squared() < 1e-8 {
                return Err("position and look_at are the same point".into());
            }
            cam.look_from(pos, target);
        }
        (None, Some(target)) => {
            let pos = cam.position();
            if (target - pos).length_squared() < 1e-8 {
                return Err("the camera is already at the look_at point; also pass 'position'".into());
            }
            cam.look_from(pos, target);
        }
        (Some(pos), None) => {
            // Keep the orientation and distance, move the camera.
            let fwd = cam.rotation() * Vec3::NEG_Z;
            cam.pivot = pos + fwd * cam.distance;
        }
        (None, None) => {}
    }
    if let Some(p) = pivot {
        cam.pivot = p;
    }
    if let Some(d) = distance {
        cam.distance = d.clamp(0.05, 10000.0);
    }
    if let Some(y) = yaw {
        cam.yaw = y.to_radians();
    }
    if let Some(p) = pitch {
        cam.pitch = p.clamp(-89.0, 89.0).to_radians();
    }
    let t = cam.transform();
    if *transform != t {
        *transform = t;
    }
    Ok(camera_pose(&cam))
}
