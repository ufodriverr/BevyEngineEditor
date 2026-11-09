//! Script functions for ProBuilder meshes (`editor_runtime::pro_mesh`): make
//! a shape, read its counts, run operations on faces by index or by the way
//! they point, give faces material slots, so a script can build a level
//! piece:
//!
//! ```rhai
//! let block = promesh_create("cube", #{ size: vec3(4.0, 1.0, 4.0) }, vec3(0.0, 0.5, 0.0));
//! let inner = block.promesh_op("inset", "top", 0.4);   // the inner face
//! block.promesh_op("extrude", inner, -0.8);            // a basin
//! block.promesh_set_material("top", 1, "materials/grass.material.ron");
//! print(`${block.promesh_face_count()} faces`);
//! ```
//!
//! The mesh a script edits is kept for the frame (so counts and faces read
//! back at once, even for a shape made this frame) and written to the
//! object after the scripts ran ([`apply`]). Editing a mesh bakes its shape
//! (the ProShape goes, as in the editor).

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use editor_runtime::MaterialSpec;
use editor_runtime::material_asset::SharedMaterial;
use editor_runtime::pro_mesh::{ProMesh, ProShape, ops as mesh_ops};
use rhai::{Array, Dynamic, Engine, EvalAltResult, Map};

use crate::{EntityData, ScriptEntity, Shared, SpawnRequest, err, lock};

pub(crate) const DOCS: &[(&str, &str)] = &[
    ("promesh_create", "Make a ProBuilder shape object (cube, plane, cylinder, cone, sphere, torus, stairs, curved_stairs, arch, pipe, prism, door) at a position, optionally with parameters by name, e.g. promesh_create(\"stairs\", #{ steps: 8 }, vec3(0.0, 0.0, 5.0)); returns the object."),
    ("promesh_face_count", "How many faces a ProBuilder mesh has, e.g. find(\"Floor\").promesh_face_count()."),
    ("promesh_vertex_count", "How many vertices (positions) a ProBuilder mesh has."),
    ("promesh_faces", "The indices of a ProBuilder mesh's faces that point a way in its own space: \"top\", \"bottom\", \"left\", \"right\", \"forward\" (-Z), \"back\" (+Z) or a vec3, e.g. block.promesh_faces(\"top\")."),
    ("promesh_face_center", "The center of a ProBuilder mesh's face in the object's own space, e.g. block.promesh_face_center(0)."),
    ("promesh_op", "Run a ProBuilder operation on faces (an array of indices, one index, or a direction such as \"top\"): extrude, extrude_individual, inset, bevel, subdivide, triangulate, merge_faces, flip or delete, with an optional amount; returns the faces selected afterwards, e.g. block.promesh_op(\"extrude\", \"top\", 2.0)."),
    ("promesh_set_material", "Give faces (indices or a direction) a material slot, optionally naming the slot's material file, e.g. block.promesh_set_material(\"top\", 1, \"materials/grass.material.ron\")."),
];

pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[
    ("promesh_create", &["shape", "position"]),
    ("promesh_create", &["shape", "params", "position"]),
    ("promesh_faces", &["direction"]),
    ("promesh_face_center", &["face"]),
    ("promesh_op", &["op", "faces"]),
    ("promesh_op", &["op", "faces", "amount"]),
    ("promesh_set_material", &["faces", "slot"]),
    ("promesh_set_material", &["faces", "slot", "material_file"]),
];

/// A mesh scripts made or edited this frame.
#[derive(Clone, Debug)]
pub(crate) struct ScriptMesh {
    pub mesh: ProMesh,
    /// The shape it was made from, while no operation has edited it.
    pub shape: Option<ProShape>,
}

/// The meshes scripts touched this frame (written to the objects after they ran).
#[derive(Default)]
pub(crate) struct ProMeshCtx {
    /// Object id -> its mesh as the scripts left it.
    pub meshes: HashMap<u64, ScriptMesh>,
}

type R<T> = Result<T, Box<EvalAltResult>>;

fn name_of(g: &crate::Ctx, id: u64) -> String {
    g.entities.get(&id).map_or_else(|| format!("entity {id}"), |d| format!("'{}'", d.name))
}

/// The object's mesh as the world has it (while scripts run).
fn world_mesh(g: &crate::Ctx, id: u64, what: &str) -> R<ProMesh> {
    let name = name_of(g, id);
    let ptr = g.world.ok_or_else(|| err(format!("{what}() only works while scripts run")))?;
    // SAFETY: see components::WorldPtr.
    let world = unsafe { &*ptr.0 };
    let e = Entity::try_from_bits(id)
        .filter(|e| world.get_entity(*e).is_ok())
        .ok_or_else(|| err(format!("{what}(): {name} was made this frame (or is gone); try next frame")))?;
    world
        .get::<ProMesh>(e)
        .cloned()
        .ok_or_else(|| err(format!("{what}(): {name} is not a ProBuilder mesh (promesh_create one, or ProBuilderize it in the editor)")))
}

/// Read the object's mesh (this frame's edits included).
fn read<T>(c: &Shared, id: u64, what: &str, f: impl FnOnce(&ProMesh) -> T) -> R<T> {
    let g = lock(c);
    if let Some(m) = g.promesh.meshes.get(&id) {
        return Ok(f(&m.mesh));
    }
    Ok(f(&world_mesh(&g, id, what)?))
}

/// Edit the object's mesh (kept for the frame; its shape is baked).
fn edit<T>(c: &Shared, id: u64, what: &str, f: impl FnOnce(&mut ProMesh) -> R<T>) -> R<T> {
    let mut g = lock(c);
    if !g.promesh.meshes.contains_key(&id) {
        let mesh = world_mesh(&g, id, what)?;
        g.promesh.meshes.insert(id, ScriptMesh { mesh, shape: None });
    }
    let entry = g.promesh.meshes.get_mut(&id).ok_or_else(|| err(format!("{what}(): no mesh")))?;
    entry.shape = None;
    f(&mut entry.mesh)
}

/// A script value as JSON for shape parameters (vec3 -> [x, y, z]).
fn param_json(d: &Dynamic) -> serde_json::Value {
    use serde_json::Value;
    if let Some(v) = d.clone().try_cast::<Vec3>() {
        return serde_json::json!([v.x, v.y, v.z]);
    }
    if let Some(m) = d.read_lock::<Map>() {
        return Value::Object(m.iter().map(|(k, v)| (k.to_string(), param_json(v))).collect());
    }
    if let Some(a) = d.read_lock::<Array>() {
        return Value::Array(a.iter().map(param_json).collect());
    }
    if let Ok(i) = d.as_int() {
        return serde_json::json!(i);
    }
    if let Ok(f) = d.as_float() {
        return serde_json::json!(f);
    }
    if let Ok(b) = d.as_bool() {
        return serde_json::json!(b);
    }
    d.clone().into_string().map_or(Value::Null, Value::String)
}

/// `promesh_create`: a new object (made after the scripts ran) whose mesh scripts can use at once.
fn create(c: &Shared, shape: &str, params: Option<Map>, position: Vec3) -> R<ScriptEntity> {
    let json = params.map(|m| param_json(&Dynamic::from_map(m)));
    let shape = ProShape::from_name_and_params(shape, json.as_ref()).map_err(|e| err(format!("promesh_create(): {e}")))?;
    let mut g = lock(c);
    let id = g.next_pending;
    g.next_pending += 1;
    g.entities.insert(
        id,
        EntityData {
            name: shape.kind_name().to_string(),
            transform: Transform::from_translation(position),
            visible: true,
            dirty_transform: true,
            ..default()
        },
    );
    // An empty object; [`apply`] gives it the shape and its mesh.
    g.spawns.push(SpawnRequest { pending_id: id, kind: "empty".into(), pool: None });
    g.promesh.meshes.insert(id, ScriptMesh { mesh: shape.to_pro_mesh(), shape: Some(shape) });
    Ok(ScriptEntity { id })
}

/// A direction by name ("top", "left"...) or a vec3.
fn direction(d: &Dynamic) -> Option<Vec3> {
    if let Some(v) = d.clone().try_cast::<Vec3>() {
        return v.try_normalize();
    }
    let s = d.clone().into_string().ok()?;
    Some(match s.trim().to_ascii_lowercase().as_str() {
        "top" | "up" => Vec3::Y,
        "bottom" | "down" => Vec3::NEG_Y,
        "left" => Vec3::NEG_X,
        "right" => Vec3::X,
        "forward" | "front" => Vec3::NEG_Z,
        "back" | "backward" => Vec3::Z,
        _ => return None,
    })
}

/// The faces pointing within about 25 degrees of `dir`.
fn faces_toward(m: &ProMesh, dir: Vec3) -> Vec<usize> {
    (0..m.faces.len()).filter(|&f| m.face_is_valid(f) && m.face_normal(f).dot(dir) > 0.9).collect()
}

/// Faces from a script value: an array of indices, one index, or a direction.
fn faces_of(m: &ProMesh, d: &Dynamic, what: &str) -> R<Vec<usize>> {
    if let Some(a) = d.read_lock::<Array>() {
        return a
            .iter()
            .map(|x| x.as_int().ok().filter(|i| *i >= 0).map(|i| i as usize).ok_or_else(|| err(format!("{what}(): face indices are whole numbers 0 or more"))))
            .collect();
    }
    if let Ok(i) = d.as_int() {
        return Ok(vec![i.max(0) as usize]);
    }
    direction(d)
        .map(|dir| faces_toward(m, dir))
        .ok_or_else(|| err(format!("{what}(): faces are an array of indices, an index, or a direction (\"top\", \"bottom\", \"left\", \"right\", \"forward\", \"back\" or a vec3)")))
}

fn number(d: &Dynamic) -> Option<f32> {
    d.as_float().map(|f| f as f32).ok().or_else(|| d.as_int().ok().map(|i| i as f32))
}

fn indices(list: Vec<usize>) -> Array {
    list.into_iter().map(|f| Dynamic::from(f as i64)).collect()
}

/// `promesh_op(op, faces, amount)`.
fn run_op(c: &Shared, id: u64, op: &str, faces: &Dynamic, amount: Option<f32>) -> R<Array> {
    let op = op.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    edit(c, id, "promesh_op", |m| {
        let sel = mesh_ops::valid_faces(m, &faces_of(m, faces, "promesh_op")?);
        if sel.is_empty() {
            return Err(err(format!("promesh_op(\"{op}\"): no faces (check the indices or the direction)")));
        }
        let out = match op.as_str() {
            "extrude" => mesh_ops::extrude_faces_by(m, &sel, amount.unwrap_or(0.5), mesh_ops::ExtrudeMethod::VertexNormal),
            "extrude_individual" => mesh_ops::extrude_faces_by(m, &sel, amount.unwrap_or(0.5), mesh_ops::ExtrudeMethod::Individual),
            "inset" => mesh_ops::inset_faces(m, &sel, amount.unwrap_or(0.1)),
            "bevel" => mesh_ops::bevel_faces(m, &sel, amount.unwrap_or(0.1).abs()),
            "subdivide" => mesh_ops::subdivide_faces(m, &sel),
            "triangulate" => mesh_ops::triangulate_faces(m, &sel),
            "merge_faces" | "merge" => mesh_ops::merge_faces(m, &sel),
            "flip" => {
                mesh_ops::flip_faces(m, &sel);
                sel
            }
            "delete" => {
                mesh_ops::delete_faces(m, &sel);
                Vec::new()
            }
            other => {
                return Err(err(format!(
                    "promesh_op(): unknown op '{other}' (extrude, extrude_individual, inset, bevel, subdivide, triangulate, merge_faces, flip, delete)"
                )));
            }
        };
        Ok(indices(out))
    })
}

fn set_material(c: &Shared, id: u64, faces: &Dynamic, slot: i64, file: Option<&str>) -> R<()> {
    edit(c, id, "promesh_set_material", |m| {
        let sel = mesh_ops::valid_faces(m, &faces_of(m, faces, "promesh_set_material")?);
        let slot = slot.clamp(0, 255) as u32;
        mesh_ops::set_material(m, &sel, slot);
        if let Some(file) = file {
            if m.materials.len() <= slot as usize {
                m.materials.resize(slot as usize + 1, String::new());
            }
            m.materials[slot as usize] = file.trim().replace('\\', "/");
        }
        Ok(())
    })
}

pub(crate) fn register(engine: &mut Engine, ctx: &Shared) {
    let c = ctx.clone();
    engine.register_fn("promesh_create", move |shape: &str, position: Vec3| create(&c, shape, None, position));
    let c = ctx.clone();
    engine.register_fn("promesh_create", move |shape: &str, params: Map, position: Vec3| create(&c, shape, Some(params), position));

    let c = ctx.clone();
    engine.register_fn("promesh_face_count", move |e: &mut ScriptEntity| read(&c, e.id, "promesh_face_count", |m| m.faces.len() as i64));
    let c = ctx.clone();
    engine.register_fn("promesh_vertex_count", move |e: &mut ScriptEntity| read(&c, e.id, "promesh_vertex_count", |m| m.positions.len() as i64));

    let c = ctx.clone();
    engine.register_fn("promesh_faces", move |e: &mut ScriptEntity, direction: Dynamic| -> R<Array> {
        let id = e.id;
        let dir = self::direction(&direction)
            .ok_or_else(|| err("promesh_faces(): a direction is \"top\", \"bottom\", \"left\", \"right\", \"forward\", \"back\" or a vec3"))?;
        read(&c, id, "promesh_faces", |m| indices(faces_toward(m, dir)))
    });
    let c = ctx.clone();
    engine.register_fn("promesh_face_center", move |e: &mut ScriptEntity, face: i64| -> R<Vec3> {
        read(&c, e.id, "promesh_face_center", |m| (face >= 0 && (face as usize) < m.faces.len()).then(|| m.face_center(face as usize)))?
            .ok_or_else(|| err(format!("promesh_face_center(): there is no face {face}")))
    });

    let c = ctx.clone();
    engine.register_fn("promesh_op", move |e: &mut ScriptEntity, op: &str, faces: Dynamic| run_op(&c, e.id, op, &faces, None));
    let c = ctx.clone();
    engine.register_fn("promesh_op", move |e: &mut ScriptEntity, op: &str, faces: Dynamic, amount: Dynamic| -> R<Array> {
        let amount = number(&amount).ok_or_else(|| err("promesh_op(): the amount is a number"))?;
        run_op(&c, e.id, op, &faces, Some(amount))
    });

    let c = ctx.clone();
    engine.register_fn("promesh_set_material", move |e: &mut ScriptEntity, faces: Dynamic, slot: i64| set_material(&c, e.id, &faces, slot, None));
    let c = ctx.clone();
    engine.register_fn("promesh_set_material", move |e: &mut ScriptEntity, faces: Dynamic, slot: i64, material_file: &str| {
        set_material(&c, e.id, &faces, slot, Some(material_file))
    });
}

/// After the scripts ran (and their `instantiate` calls made the objects):
/// the meshes they made or edited go to their objects. A mesh still from its
/// shape keeps the shape; an edited one loses it (baked).
pub(crate) fn apply(world: &mut World, meshes: HashMap<u64, ScriptMesh>, spawned: &HashMap<u64, Entity>) {
    for (id, m) in meshes {
        let Some(e) = spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id)) else { continue };
        let Ok(mut ec) = world.get_entity_mut(e) else { continue };
        match m.shape {
            Some(shape) => {
                ec.insert(shape);
            }
            None => {
                ec.remove::<ProShape>();
            }
        }
        if ec.get::<ProMesh>() != Some(&m.mesh) {
            ec.insert(m.mesh);
        }
        if !ec.contains::<MaterialSpec>() && !ec.contains::<SharedMaterial>() {
            ec.insert(MaterialSpec::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScriptHost;
    use crate::components::WorldPtr;

    #[test]
    fn scripts_build_and_edit_meshes() {
        let mut world = World::new();
        let block = world.spawn((Name::new("Block"), ProShape::Cube { size: Vec3::ONE }, ProShape::Cube { size: Vec3::ONE }.to_pro_mesh())).id();
        let host = ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            g.entities.insert(block.to_bits(), EntityData { name: "Block".into(), ..default() });
            g.world = Some(WorldPtr(&world as *const World));
        }
        let mut scope = rhai::Scope::new();
        scope.push("block", ScriptEntity { id: block.to_bits() });
        let eval = |scope: &mut rhai::Scope, code: &str| host.engine.eval_with_scope::<Dynamic>(scope, code).map(|d| d.to_string());
        assert_eq!(eval(&mut scope, "block.promesh_face_count()").unwrap(), "6");
        assert_eq!(eval(&mut scope, "block.promesh_faces(\"top\").len()").unwrap(), "1");
        assert_eq!(eval(&mut scope, "block.promesh_face_center(block.promesh_faces(\"top\")[0]).y").unwrap(), "0.5");
        // Extrude the top: 10 faces at once, the shape is baked.
        assert_eq!(eval(&mut scope, "block.promesh_op(\"extrude\", \"top\", 1.0).len()").unwrap(), "1");
        assert_eq!(eval(&mut scope, "block.promesh_face_count()").unwrap(), "10");
        eval(&mut scope, "block.promesh_set_material([0, 1], 2, \"materials/stone.material.ron\")").unwrap();
        // A new shape: usable in the frame it was made.
        assert_eq!(eval(&mut scope, "let s = promesh_create(\"stairs\", #{ steps: 3, size: vec3(1.0, 1.0, 2.0) }, vec3(5.0, 0.0, 0.0)); s.promesh_face_count()").unwrap(), "10");
        assert!(eval(&mut scope, "block.promesh_op(\"explode\", \"top\")").unwrap_err().to_string().contains("unknown op"));
        assert!(eval(&mut scope, "promesh_create(\"teapot\", vec3(0.0, 0.0, 0.0))").unwrap_err().to_string().contains("unknown shape"));
        let (meshes, pending) = {
            let mut g = lock(&host.ctx);
            g.world = None;
            let pending = g.spawns.iter().map(|s| s.pending_id).collect::<Vec<_>>();
            (std::mem::take(&mut g.promesh.meshes), pending)
        };
        assert_eq!(pending.len(), 1);
        let made = world.spawn(Name::new("Stairs")).id();
        let spawned: HashMap<u64, Entity> = HashMap::from_iter([(pending[0], made)]);
        apply(&mut world, meshes, &spawned);
        let pm = world.get::<ProMesh>(block).unwrap();
        assert_eq!(pm.faces.len(), 10);
        assert_eq!(pm.materials[2], "materials/stone.material.ron");
        assert!(world.get::<ProShape>(block).is_none(), "edited: the shape is baked");
        assert!(matches!(world.get::<ProShape>(made), Some(ProShape::Stairs { steps: 3, .. })), "made: it keeps its shape");
        assert!(world.get::<ProMesh>(made).is_some_and(|m| m.is_closed()) && world.get::<MaterialSpec>(made).is_some());
    }
}
