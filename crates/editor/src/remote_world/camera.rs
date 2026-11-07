//! The editor camera: `editor.camera` and helpers for looking at points.

use super::*;

pub(super) fn camera_pose(cam: &EditorCamera, two_d: bool) -> Value {
    json!({
        "position": vec3_json(cam.position()),
        "pivot": vec3_json(cam.pivot),
        "distance": round4(cam.distance),
        "yaw": round4(cam.yaw.to_degrees()),
        "pitch": round4(cam.pitch.to_degrees()),
        "forward": vec3_json(cam.rotation() * Vec3::NEG_Z),
        "two_d": two_d,
        "ortho": cam.ortho,
        "center_2d": [round4(cam.view_2d.center.x), round4(cam.view_2d.center.y)],
        "height_2d": round4(cam.view_2d.height),
    })
}

pub fn editor_camera_json(world: &mut World) -> Option<Value> {
    let two_d = world.resource::<EditorState>().scene_2d;
    let mut q = world.query::<&EditorCamera>();
    q.iter(world).next().map(|c| camera_pose(c, two_d))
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
    let center = p(&params, "center").map(json_vec2).transpose()?;
    let height = p_f32(&params, "height");
    // 3D-only parameters mean the 3D view, unless two_d says otherwise.
    let view = p(&params, "view").and_then(Value::as_str).map(str::to_string);
    let ortho = p(&params, "ortho").and_then(Value::as_bool);
    let three_d_only = position.is_some()
        || pivot.is_some()
        || distance.is_some()
        || yaw.is_some()
        || pitch.is_some()
        || view.is_some()
        || ortho.is_some();
    match p(&params, "two_d").and_then(Value::as_bool) {
        Some(on) => world.resource_mut::<EditorState>().scene_2d = on,
        None if three_d_only => world.resource_mut::<EditorState>().scene_2d = false,
        None => {}
    }
    let two_d = world.resource::<EditorState>().scene_2d;
    let mut q = world.query::<(&mut EditorCamera, &mut Transform)>();
    let Some((mut cam, mut transform)) = q.iter_mut(world).next() else {
        return Err("the editor camera does not exist".into());
    };
    if two_d {
        if let Some(target) = look_at {
            cam.view_2d.center = target.truncate();
        }
        if let Some(c) = center {
            cam.view_2d.center = c;
        }
        if let Some(h) = height {
            cam.view_2d.height = h.clamp(0.01, 1.0e6);
        }
        let t = cam.scene_transform(true);
        if *transform != t {
            *transform = t;
        }
        return Ok(camera_pose(&cam, true));
    }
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
    // The orientation gizmo's views (at once, not eased).
    if let Some(v) = view {
        let dir = match v.as_str() {
            "top" => Vec3::Y,
            "bottom" => Vec3::NEG_Y,
            "left" => Vec3::NEG_X,
            "right" => Vec3::X,
            "front" => Vec3::Z,
            "back" => Vec3::NEG_Z,
            "free" => Vec3::new(8.0, 6.0, 10.0),
            other => return Err(format!("unknown view '{other}'; views: top, bottom, left, right, front, back, free")),
        };
        let (y, p) = crate::camera::side_angles(dir);
        cam.yaw = y;
        cam.pitch = p;
        cam.turn_to = None;
        if v == "free" {
            cam.ortho = false;
        }
    }
    if let Some(o) = ortho {
        cam.ortho = o;
    }
    let t = cam.transform();
    if *transform != t {
        *transform = t;
    }
    Ok(camera_pose(&cam, false))
}
