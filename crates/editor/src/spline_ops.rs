//! Splines in the editor: making one (GameObject > Spline, `editor.spawn`
//! kind spline, `editor.spline_create`), the `editor.spline_*` methods, the
//! Scene view's drawing of every spline (faint, brighter when selected or
//! edited, like Unity's) and SplineAnimate's edit-mode preview.
//!
//! The Scene view tool and the Inspector cards are in
//! `ui::scene_tools::spline`; the curve math and the components in
//! `editor_runtime::spline`.

use bevy::prelude::*;
use editor_runtime::spline::{self as sp, Spline, SplineAnimate, SplineCache, SplineCopy, SplineKnot, SplineLut, TangentMode};
use editor_runtime::{EditorOnly, GltfModel, MaterialSpec, MeshAsset, MeshPrimitive, Prefab, SharedMaterial, SimulationState};
use serde_json::{Value, json};

use crate::helpers::EditorGizmos;
use crate::ops::{self, SpawnKind};
use crate::remote::*;
use crate::state::{EditorState, Selection};
use crate::ui::EditorUiState;
use crate::ui::scene_tools::SceneTool;

/// What a new spline starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplineStart {
    /// GameObject > Spline: three Auto knots.
    Curve,
    /// GameObject > Draw Spline: no knots (the draw tool adds them).
    Empty,
}

/// A new object with a Spline (named uniquely; not selected, no undo step).
pub fn create_spline(world: &mut World, start: SplineStart, name: Option<String>, transform: Option<Transform>, parent: Option<Entity>) -> Entity {
    let e = ops::spawn_object(world, SpawnKind::Empty, Some(name.unwrap_or_else(|| "Spline".into())), transform, parent);
    let spline = match start {
        SplineStart::Curve => Spline::default_curve(),
        SplineStart::Empty => Spline::default(),
    };
    world.entity_mut(e).insert(spline);
    e
}

// ---------------------------------------------------------------------------
// The API
// ---------------------------------------------------------------------------

/// Whether vectors in a call are in world space or the spline object's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Space {
    World,
    Local,
}

fn space_param(params: &Option<Value>) -> Result<Space, String> {
    match p_str(params, "space").as_deref() {
        None | Some("world") => Ok(Space::World),
        Some("local") => Ok(Space::Local),
        Some(other) => Err(format!("space '{other}': use 'world' (default) or 'local'")),
    }
}

/// World <-> the spline object's local space (from the Transforms, right after edits too).
struct Frame {
    world: GlobalTransform,
    space: Space,
}

impl Frame {
    fn of(world: &World, e: Entity, space: Space) -> Self {
        Frame { world: ops::compute_global_transform(world, e), space }
    }

    fn point_in(&self, p: Vec3) -> Vec3 {
        match self.space {
            Space::World => self.world.affine().inverse().transform_point3(p),
            Space::Local => p,
        }
    }

    fn vector_in(&self, v: Vec3) -> Vec3 {
        match self.space {
            Space::World => self.world.affine().inverse().transform_vector3(v),
            Space::Local => v,
        }
    }

    fn point_out(&self, p: Vec3) -> Vec3 {
        match self.space {
            Space::World => self.world.transform_point(p),
            Space::Local => p,
        }
    }

    fn vector_out(&self, v: Vec3) -> Vec3 {
        match self.space {
            Space::World => self.world.affine().transform_vector3(v),
            Space::Local => v,
        }
    }
}

fn euler_degrees_to_quat(deg: Vec3) -> Quat {
    Quat::from_euler(EulerRot::YXZ, deg.y.to_radians(), deg.x.to_radians(), deg.z.to_radians())
}

fn mode_param(v: Option<&Value>) -> Result<Option<TangentMode>, String> {
    match v.and_then(|m| m.as_str()) {
        None => Ok(None),
        Some(m) => TangentMode::from_name(m)
            .map(Some)
            .ok_or_else(|| format!("unknown tangent mode '{m}': auto, linear, mirrored, continuous or broken")),
    }
}

/// A knot from the API: `[x, y, z]` or `{position, tangent_in?, tangent_out?,
/// mode?, rotation?}`. Without a mode: Auto without tangents, Mirrored with
/// one, Broken with both.
fn knot_from_json(v: &Value, frame: &Frame, default_mode: Option<TangentMode>) -> Result<SplineKnot, String> {
    if v.is_array() {
        let mut k = SplineKnot::new(frame.point_in(json_vec3(v)?));
        if let Some(m) = default_mode {
            k.mode = m;
        }
        return Ok(k);
    }
    let o = v.as_object().ok_or("each knot is [x, y, z] or {position, tangent_in?, tangent_out?, mode?, rotation?}")?;
    let position = frame.point_in(json_vec3(o.get("position").ok_or("a knot needs 'position'")?)?);
    let vec = |key: &str| -> Result<Option<Vec3>, String> {
        o.get(key).filter(|v| !v.is_null()).map(json_vec3).transpose().map(|v| v.map(|v| frame.vector_in(v)))
    };
    let (tin, tout) = (vec("tangent_in")?, vec("tangent_out")?);
    let mode = match mode_param(o.get("mode"))? {
        Some(m) => m,
        None => match (tin, tout) {
            (None, None) => default_mode.unwrap_or(TangentMode::Auto),
            (Some(_), Some(_)) => TangentMode::Broken,
            _ => TangentMode::Mirrored,
        },
    };
    let (mut tangent_in, tangent_out) = match (tin, tout) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, -a),
        (None, Some(b)) => (-b, b),
        (None, None) => (Vec3::ZERO, Vec3::ZERO),
    };
    match mode {
        TangentMode::Mirrored => tangent_in = -tangent_out,
        TangentMode::Continuous => {
            if let Some(d) = tangent_out.try_normalize() {
                tangent_in = -d * tangent_in.length();
            }
        }
        _ => {}
    }
    let rotation = o.get("rotation").filter(|v| !v.is_null()).map(json_vec3).transpose()?.map(euler_degrees_to_quat).unwrap_or(Quat::IDENTITY);
    let mut k = SplineKnot { position, tangent_in, tangent_out, rotation, mode };
    // Auto / Linear knots without tangents of their own: the curve's, for reading back.
    if !mode.is_bezier() {
        k.tangent_in = Vec3::ZERO;
        k.tangent_out = Vec3::ZERO;
    }
    Ok(k)
}

/// A spline's summary: knots (with the tangents the curve uses) and length,
/// in `frame`'s space.
fn spline_json(spline: &Spline, frame: &Frame) -> Value {
    let lut = SplineLut::new(spline);
    let knots: Vec<Value> = (0..spline.knots.len())
        .map(|i| {
            let k = &spline.knots[i];
            let (tin, tout) = spline.effective_tangents(i);
            json!({
                "index": i,
                "position": vec3_json(frame.point_out(k.position)),
                "tangent_in": vec3_json(frame.vector_out(tin)),
                "tangent_out": vec3_json(frame.vector_out(tout)),
                "mode": k.mode.label().to_ascii_lowercase(),
            })
        })
        .collect();
    let length = match frame.space {
        Space::World => sp::world_length(&lut, &frame.world),
        Space::Local => lut.length(),
    };
    json!({ "knots": knots, "count": spline.knots.len(), "closed": spline.closed, "length": (length as f64 * 10000.0).round() / 10000.0 })
}

fn transform_params(params: &Option<Value>) -> Result<Option<Transform>, String> {
    let mut t: Option<Transform> = None;
    if let Some(v) = p(params, "position") {
        t.get_or_insert_with(Transform::default).translation = json_vec3(v)?;
    }
    if let Some(v) = p(params, "rotation") {
        t.get_or_insert_with(Transform::default).rotation = euler_degrees_to_quat(json_vec3(v)?);
    }
    if let Some(v) = p(params, "scale") {
        t.get_or_insert_with(Transform::default).scale = json_vec3(v)?;
    }
    Ok(t)
}

fn parent_param(world: &mut World, params: &Option<Value>) -> Result<Option<Entity>, String> {
    match p(params, "parent") {
        Some(v) => Ok(Some(resolve_entity(world, &v.clone())?)),
        None => Ok(None),
    }
}

/// `editor.spawn` with kind "spline": the default three-knot curve.
pub fn spawn_from_params(world: &mut World, params: &Option<Value>) -> Result<Value, String> {
    let parent = parent_param(world, params)?;
    let e = create_spline(world, SplineStart::Curve, p_str(params, "name"), transform_params(params)?, parent);
    if p_bool(params, "select").unwrap_or(true) {
        world.resource_mut::<Selection>().set(e);
    }
    Ok(entity_ref_json(world, e))
}

/// `editor.spline_create`.
pub fn m_spline_create(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let space = space_param(&params)?;
    let parent = parent_param(world, &params)?;
    let points: Option<Vec<Value>> = p(&params, "points").map(|v| v.as_array().cloned().ok_or("'points' is a list of [x, y, z]")).transpose()?;
    let mode = mode_param(p(&params, "mode"))?;
    let mut transform = transform_params(&params)?;
    // Without a position, a world-space spline's object goes to its first point.
    if transform.is_none()
        && parent.is_none()
        && space == Space::World
        && let Some(first) = points.as_ref().and_then(|ps| ps.first())
    {
        let at = match first.get("position") {
            Some(pos) => json_vec3(pos)?,
            None => json_vec3(first)?,
        };
        transform = Some(Transform::from_translation(at));
    }
    let start = if points.is_some() { SplineStart::Empty } else { SplineStart::Curve };
    let e = create_spline(world, start, p_str(&params, "name"), transform, parent);
    let frame = Frame::of(world, e, space);
    if let Some(points) = points {
        let knots = points.iter().map(|v| knot_from_json(v, &frame, mode)).collect::<Result<Vec<_>, _>>();
        let knots = match knots {
            Ok(k) => k,
            Err(err) => {
                world.entity_mut(e).despawn();
                return Err(err);
            }
        };
        let closed = p_bool(&params, "closed").unwrap_or(false);
        world.entity_mut(e).insert(Spline::new(knots, closed));
    } else if let Some(closed) = p_bool(&params, "closed")
        && let Some(mut s) = world.get_mut::<Spline>(e)
    {
        s.closed = closed;
    }
    if p_bool(&params, "select").unwrap_or(true) {
        world.resource_mut::<Selection>().set(e);
    }
    if p_bool(&params, "draw").unwrap_or(false) {
        world.resource_mut::<EditorUiState>().scene_tool = SceneTool::Spline(e);
    }
    let spline = world.get::<Spline>(e).cloned().unwrap_or_default();
    let mut out = spline_json(&spline, &frame);
    out["id"] = json!(e.to_bits());
    out["name"] = json!(ops::entity_label(world, e));
    Ok(out)
}

/// `editor.spline_set`.
pub fn m_spline_set(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let frame = Frame::of(world, e, space_param(&params)?);
    let mode = mode_param(p(&params, "mode"))?;
    let list = p(&params, "knots").and_then(|v| v.as_array()).ok_or("missing 'knots' (a list of [x, y, z] or {position, tangent_in?, tangent_out?, mode?})")?;
    let knots = list.iter().map(|v| knot_from_json(v, &frame, mode)).collect::<Result<Vec<_>, _>>()?;
    let closed = match p_bool(&params, "closed") {
        Some(c) => c,
        None => world.get::<Spline>(e).is_some_and(|s| s.closed),
    };
    let spline = Spline::new(knots, closed);
    let out = spline_json(&spline, &frame);
    world.entity_mut(e).insert(spline);
    Ok(out)
}

/// `editor.spline_add_knot`.
pub fn m_spline_add_knot(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let frame = Frame::of(world, e, space_param(&params)?);
    let mut spline = world.get::<Spline>(e).cloned().ok_or("the object has no Spline (editor.spline_create makes one)")?;
    let mut knot_json = json!({ "position": p(&params, "position").ok_or("missing 'position' [x, y, z]")?.clone() });
    for key in ["tangent_in", "tangent_out", "mode", "rotation"] {
        if let Some(v) = p(&params, key) {
            knot_json[key] = v.clone();
        }
    }
    let mut knot = knot_from_json(&knot_json, &frame, None)?;
    // A new knot keeps its neighbour's roll unless given one.
    if p(&params, "rotation").is_none()
        && let Some(last) = spline.knots.last()
    {
        knot.rotation = last.rotation;
    }
    let index = match p(&params, "index").and_then(|v| v.as_u64()) {
        Some(i) => (i as usize).min(spline.knots.len()),
        None => spline.knots.len(),
    };
    spline.knots.insert(index, knot);
    let mut out = spline_json(&spline, &frame);
    out["index"] = json!(index);
    world.entity_mut(e).insert(spline);
    Ok(out)
}

/// `editor.spline_sample`.
pub fn m_spline_sample(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let space = space_param(&params)?;
    let frame = Frame::of(world, e, space);
    let spline = world.get::<Spline>(e).cloned().ok_or("the object has no Spline")?;
    let lut = SplineLut::new(&spline);
    let ts: Vec<f32> = match p(&params, "t") {
        Some(Value::Array(list)) => list.iter().map(|v| v.as_f64().map(|x| x as f32).ok_or("t: numbers 0..1")).collect::<Result<_, _>>()?,
        Some(v) => vec![v.as_f64().ok_or("t: a number 0..1 or a list of them")? as f32],
        None => {
            let count = p(&params, "count").and_then(|v| v.as_u64()).unwrap_or(16).clamp(1, 10_000) as usize;
            if count == 1 { vec![0.0] } else { (0..count).map(|i| i as f32 / (count - 1) as f32).collect() }
        }
    };
    let world_gt = frame.world;
    let local = GlobalTransform::IDENTITY;
    let gt = if space == Space::World { &world_gt } else { &local };
    let points: Vec<Value> = ts
        .iter()
        .map(|t| {
            let (pos, dir, up) = sp::world_frame(&spline, &lut, gt, *t);
            json!({ "t": t, "position": vec3_json(pos), "tangent": vec3_json(dir), "up": vec3_json(up) })
        })
        .collect();
    let mut out = spline_json(&spline, &frame);
    out["points"] = Value::Array(points);
    Ok(out)
}

// ---------------------------------------------------------------------------
// Scene view drawing
// ---------------------------------------------------------------------------

/// Every spline's curve in the Scene view: faint, brighter when selected,
/// brightest while its knots are edited (the tool draws those). A selected
/// spline also shows its knots.
#[allow(clippy::type_complexity)]
pub fn draw_splines(
    mut gizmos: Gizmos<EditorGizmos>,
    mut overlay: Gizmos<crate::helpers::EditorOverlayGizmos>,
    state: Res<EditorState>,
    selection: Res<Selection>,
    ui: Option<Res<EditorUiState>>,
    q: Query<(Entity, &Spline, &SplineCache, &GlobalTransform), Without<EditorOnly>>,
) {
    if !state.show_helpers || state.hidden {
        return;
    }
    let editing = ui.and_then(|u| match u.scene_tool {
        SceneTool::Spline(e) => Some(e),
        _ => None,
    });
    for (e, spline, cache, gt) in &q {
        let a = gt.affine();
        let selected = selection.contains(e);
        let color = if editing == Some(e) {
            Color::srgb(0.4, 0.9, 1.0)
        } else if selected {
            Color::srgb(0.3, 0.75, 1.0)
        } else {
            Color::srgba(0.55, 0.75, 0.95, 0.35)
        };
        gizmos.linestrip(cache.lut.points.iter().map(|p| a.transform_point3(*p)), color);
        // Selected or edited: its parts behind terrain and walls show faint.
        if selected || editing == Some(e) {
            overlay.linestrip(cache.lut.points.iter().map(|p| a.transform_point3(*p)), color.with_alpha(0.3));
        }
        if selected && editing != Some(e) {
            for k in &spline.knots {
                gizmos.sphere(Isometry3d::from_translation(a.transform_point3(k.position)), 0.06, color);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// SplineAnimate preview
// ---------------------------------------------------------------------------

/// SplineAnimate's edit-mode preview (the Inspector's ▶): a stand-in copy of
/// the object (an `EditorOnly` ghost, never saved) runs along the spline, so
/// the object itself and the undo history stay as they are. It stops when the
/// object is no longer the selected one, when Play starts, or from the card.
#[derive(Resource, Default)]
pub struct SplinePreview {
    pub run: Option<PreviewRun>,
}

pub struct PreviewRun {
    pub entity: Entity,
    ghost: Entity,
    pub elapsed: f32,
    pub playing: bool,
    /// Where along the path it is (0..1).
    pub progress: f32,
}

/// The spline object a SplineAnimate on `e` follows (as the runtime finds it).
pub fn animate_target(world: &mut World, e: Entity) -> Option<Entity> {
    let wanted = world.get::<SplineAnimate>(e)?.spline.trim().to_string();
    if wanted.is_empty() {
        let mut cur = world.get::<ChildOf>(e).map(|c| c.parent());
        while let Some(a) = cur {
            if world.get::<Spline>(a).is_some() {
                return Some(a);
            }
            cur = world.get::<ChildOf>(a).map(|c| c.parent());
        }
        return None;
    }
    let mut q = world.query_filtered::<(Entity, &Name), (With<Spline>, Without<EditorOnly>)>();
    q.iter(world).find(|(o, n)| *o != e && n.as_str() == wanted).map(|(o, _)| o)
}

/// Start (or resume) the preview of the SplineAnimate on `e`.
pub fn preview_play(world: &mut World, e: Entity) {
    world.init_resource::<SplinePreview>();
    let same = world.resource::<SplinePreview>().run.as_ref().is_some_and(|r| r.entity == e);
    if !same {
        preview_stop(world);
        let ghost = spawn_ghost(world, e);
        world.resource_mut::<SplinePreview>().run = Some(PreviewRun { entity: e, ghost, elapsed: 0.0, playing: true, progress: 0.0 });
    }
    if let Some(r) = world.resource_mut::<SplinePreview>().run.as_mut() {
        r.playing = true;
    }
}

pub fn preview_pause(world: &mut World) {
    if let Some(r) = world.get_resource_mut::<SplinePreview>().and_then(|p| p.into_inner().run.as_mut()) {
        r.playing = false;
    }
}

/// Put the preview at `progress` (0..1) along the path, paused.
pub fn preview_seek(world: &mut World, e: Entity, progress: f32) {
    preview_play(world, e);
    let Some(anim) = world.get::<SplineAnimate>(e).cloned() else { return };
    let length = animate_target(world, e)
        .and_then(|s| Some(sp::world_length(&world.get::<SplineCache>(s)?.lut, &ops::compute_global_transform(world, s))))
        .unwrap_or(0.0);
    let duration = anim.duration_for(length);
    if let Some(r) = world.resource_mut::<SplinePreview>().run.as_mut() {
        r.playing = false;
        r.elapsed = anim.elapsed_for(progress, duration);
        r.progress = progress.clamp(0.0, 1.0);
    }
}

/// End the preview: the stand-in goes away.
pub fn preview_stop(world: &mut World) {
    let Some(run) = world.get_resource_mut::<SplinePreview>().and_then(|mut p| p.run.take()) else { return };
    if let Ok(ec) = world.get_entity_mut(run.ghost) {
        ec.despawn();
    }
}

/// The stand-in: the object's look (mesh, material, model or prefab), or a
/// small sphere for an object without one.
fn spawn_ghost(world: &mut World, e: Entity) -> Entity {
    let world_t = ops::compute_global_transform(world, e).compute_transform();
    let name = format!("{} (preview)", ops::entity_label(world, e));
    let ghost = world
        .spawn((Name::new(name), EditorOnly, SplineCopy { owner: e }, world_t, Visibility::default()))
        .id();
    let prim = world.get::<MeshPrimitive>(e).cloned();
    let material = world.get::<MaterialSpec>(e).cloned();
    let shared = world.get::<SharedMaterial>(e).cloned();
    let model = world.get::<GltfModel>(e).cloned();
    let prefab = world.get::<Prefab>(e).cloned();
    let mesh = world.get::<MeshAsset>(e).cloned();
    let mut ec = world.entity_mut(ghost);
    let mut has_look = false;
    if let Some(p) = prim {
        ec.insert(p);
        has_look = true;
    }
    if let Some(m) = mesh {
        ec.insert(m);
        has_look = true;
    }
    if let Some(m) = material {
        ec.insert(m);
    }
    if let Some(m) = shared {
        ec.insert(m);
    }
    if let Some(m) = model {
        ec.insert(m);
        has_look = true;
    }
    if let Some(p) = prefab {
        ec.insert(p);
        has_look = true;
    }
    if !has_look {
        ec.insert((MeshPrimitive::Sphere { radius: 0.2 }, MaterialSpec::with_color(Color::srgb(0.4, 0.9, 1.0))));
    }
    ghost
}

/// EditorUpdate: move the preview's stand-in. Only while a preview runs
/// (started from the Inspector); it ends when its object is no longer the
/// selected one or the game plays.
pub fn advance_spline_preview(world: &mut World) {
    let Some((e, playing)) = world.get_resource::<SplinePreview>().and_then(|p| p.run.as_ref().map(|r| (r.entity, r.playing))) else { return };
    let editing = *world.resource::<State<SimulationState>>().get() == SimulationState::Editing;
    let selected = world.resource::<Selection>().primary() == Some(e);
    let Some(anim) = world.get::<SplineAnimate>(e).cloned() else {
        preview_stop(world);
        return;
    };
    if !editing || !selected {
        preview_stop(world);
        return;
    }
    let Some(target) = animate_target(world, e) else { return };
    let Some(spline) = world.get::<Spline>(target).cloned() else { return };
    let lut = match world.get::<SplineCache>(target) {
        Some(c) => c.lut.clone(),
        None => SplineLut::new(&spline),
    };
    let spline_gt = ops::compute_global_transform(world, target);
    let duration = anim.duration_for(sp::world_length(&lut, &spline_gt));
    let dt = world.resource::<Time<Real>>().delta_secs();
    let own = ops::compute_global_transform(world, e).compute_transform();
    let Some(run) = world.resource_mut::<SplinePreview>().into_inner().run.as_mut().map(|r| {
        if playing {
            r.elapsed += dt;
        }
        let (progress, finished) = anim.progress(r.elapsed, duration);
        r.progress = progress;
        if finished {
            r.playing = false;
        }
        (r.ghost, progress)
    }) else {
        return;
    };
    let (ghost, progress) = run;
    let (pos, rot) = anim.pose(&spline, &lut, &spline_gt, progress);
    let t = Transform { translation: pos, rotation: rot.unwrap_or(own.rotation), scale: own.scale };
    if let Some(mut gt) = world.get_mut::<Transform>(ghost)
        && *gt != t
    {
        *gt = t;
    }
}
