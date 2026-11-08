//! Animation Rigging in the editor (`editor_runtime::ik`): the Auto setups
//! the Inspector's buttons and `editor.ik_add` share, the Scene-view gizmos
//! of the selected rig, and the `editor.ik_add` / `editor.ik_info` methods.

use bevy::color::palettes::css;
use bevy::prelude::*;
use editor_runtime::ik::{
    self, AimBone, ChainIk, ChainSolver, FootPlacement, FootPlacementState, IkBinding, IkKind, IkLeg, JointLimit, LookAtIk,
    TwoBoneIk, bones,
};
use serde_json::{Value, json};

use crate::helpers::EditorGizmos;
use crate::remote::{entity_param, p, p_bool, p_f32, p_str, resolve_entity, vec3_json};
use crate::state::{EditorState, Selection};

// ---------------------------------------------------------------------------
// Auto setup
// ---------------------------------------------------------------------------

/// The model of an IK component on `e` and its bone paths, or why not.
pub fn model_bones(world: &World, e: Entity) -> Result<(Entity, Vec<(String, Entity)>), String> {
    let model = bones::model_of(world, e).ok_or("not on a model object (or an object under one)")?;
    let paths = bones::bone_paths(world, model);
    if paths.is_empty() {
        return Err("the model is still loading (its parts have not spawned): try again".into());
    }
    Ok((model, paths))
}

/// The path `levels` above `path`, which must be a bone of the model.
fn ancestor(paths: &[(String, Entity)], path: &str, levels: usize) -> Result<String, String> {
    bones::ancestor_path(path, levels)
        .filter(|p| paths.iter().any(|(x, _)| x == p))
        .ok_or_else(|| format!("'{path}' has no bone {levels} level(s) above it"))
}

/// Two Bone IK: mid and root from the tip's parent and grandparent.
pub fn auto_two_bone(world: &mut World, e: Entity) -> Result<(), String> {
    let tip = world.get::<TwoBoneIk>(e).ok_or("no Two Bone IK on it")?.tip.clone();
    let (_, paths) = model_bones(world, e)?;
    let (tip, _) = bones::find_bone(&paths, world, &tip).map_err(|err| format!("set the tip first: {err}"))?;
    let mid = ancestor(&paths, &tip, 1)?;
    let root = ancestor(&paths, &tip, 2)?;
    let mut c = world.get_mut::<TwoBoneIk>(e).ok_or("no Two Bone IK on it")?;
    c.tip = tip;
    c.mid = mid;
    c.root = root;
    Ok(())
}

/// Chain IK: the root `length` bones above the tip.
pub fn auto_chain_root(world: &mut World, e: Entity, length: usize) -> Result<(), String> {
    let tip = world.get::<ChainIk>(e).ok_or("no Chain IK on it")?.tip.clone();
    let (_, paths) = model_bones(world, e)?;
    let (tip, _) = bones::find_bone(&paths, world, &tip).map_err(|err| format!("set the tip first: {err}"))?;
    let root = ancestor(&paths, &tip, length.max(1))?;
    let mut c = world.get_mut::<ChainIk>(e).ok_or("no Chain IK on it")?;
    c.tip = tip;
    c.root = root;
    Ok(())
}

/// The shares of an aim chain of `n` bones, root first: 0.3, 0.5, 0.7… and 1 for the last.
fn aim_weights(n: usize) -> Vec<f32> {
    (0..n).map(|i| if i + 1 == n { 1.0 } else { (0.3 + 0.2 * i as f32).min(0.9) }).collect()
}

/// The aim chain of `n` bones ending at `head` (spine, neck, head).
fn aim_chain(paths: &[(String, Entity)], head: &str, n: usize) -> Vec<AimBone> {
    let mut list: Vec<String> = (0..n.max(1)).rev().filter_map(|up| ancestor(paths, head, up).ok()).collect();
    if list.is_empty() {
        list.push(head.to_string());
    }
    let weights = aim_weights(list.len());
    list.into_iter().zip(weights).map(|(bone, weight)| AimBone { bone, weight, ..default() }).collect()
}

/// A bone named like a head ("Head", "mixamorig:Head", not "HeadTop_End").
fn find_head(paths: &[(String, Entity)]) -> Option<String> {
    paths
        .iter()
        .map(|(p, _)| p)
        .filter(|p| {
            let n = bones::bone_name(p).to_ascii_lowercase();
            n.contains("head") && !n.contains("top") && !n.contains("end")
        })
        .min_by_key(|p| p.matches('/').count())
        .cloned()
}

/// Look At: spine, neck and head (`n` bones) up from the last bone listed,
/// or from a bone named like a head.
pub fn auto_look_at(world: &mut World, e: Entity, n: usize) -> Result<(), String> {
    let listed = world.get::<LookAtIk>(e).ok_or("no Look At IK on it")?.bones.last().map(|b| b.bone.clone());
    let (_, paths) = model_bones(world, e)?;
    let head = match listed.filter(|b| !b.trim().is_empty()) {
        Some(b) => bones::find_bone(&paths, world, &b)?.0,
        None => find_head(&paths).ok_or("no bone named like a head: list the head bone first")?,
    };
    let chain = aim_chain(&paths, &head, n);
    world.get_mut::<LookAtIk>(e).ok_or("no Look At IK on it")?.bones = chain;
    Ok(())
}

/// A direction in a bone's space, snapped to an axis when it is within a
/// few degrees of one (so measured axes read as (0, 0, 1)).
fn snap_axis(v: Vec3) -> Vec3 {
    let v = v.normalize_or_zero();
    for axis in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Y, Vec3::NEG_Z] {
        if v.dot(axis) > 0.995 {
            return axis;
        }
    }
    let r = |x: f32| (x * 1000.0).round() / 1000.0;
    Vec3::new(r(v.x), r(v.y), r(v.z))
}

/// Look At: the last bone's axis that points at the target now (in the
/// animated pose), and its axis closest to the world up.
pub fn aim_axis_from_target(world: &mut World, e: Entity) -> Result<(), String> {
    let c = world.get::<LookAtIk>(e).ok_or("no Look At IK on it")?.clone();
    let (problem, head, bound) = {
        let state = world.get::<ik::LookAtIkState>(e).ok_or("not set up yet")?;
        (state.binding.problem.clone(), state.binding.chain.last().copied(), state.binding.target)
    };
    if let Some(p) = problem {
        return Err(p);
    }
    let head = head.ok_or("no bones")?;
    let target = match bound {
        Some(t) => Some(t),
        None => ik::find_object(world, &c.target, None),
    };
    let target = target.ok_or("set the target first")?;
    // Local transforms are the animated pose here (the IK's are put back after propagation).
    let head_g = ik::global_transform(world, head);
    let dir = ik::global_transform(world, target).translation() - head_g.translation();
    if dir.length_squared() < 1e-10 {
        return Err("the target is on the head bone".into());
    }
    let inverse = head_g.rotation().inverse();
    let mut c2 = world.get_mut::<LookAtIk>(e).ok_or("no Look At IK on it")?;
    c2.aim_axis = snap_axis(inverse * dir);
    c2.up_axis = snap_axis(inverse * Vec3::Y);
    Ok(())
}

/// Foot Placement: one leg per bone named like a foot or paw (thigh and
/// knee its grandparent and parent), the pelvis their common parent.
pub fn detect_legs(world: &mut World, e: Entity) -> Result<usize, String> {
    world.get::<FootPlacement>(e).ok_or("no Foot Placement on it")?;
    let (_, paths) = model_bones(world, e)?;
    let feet = bones::detect_feet(&paths);
    if feet.is_empty() {
        return Err("no bone named like a foot, paw or hoof: add the legs by hand".into());
    }
    let legs = legs_from_feet(&paths, &feet)?;
    let pelvis = bones::common_parent(&legs.iter().map(|l| l.thigh.clone()).collect::<Vec<_>>()).unwrap_or_default();
    let mut c = world.get_mut::<FootPlacement>(e).ok_or("no Foot Placement on it")?;
    let n = legs.len();
    c.legs = legs;
    c.pelvis = pelvis;
    Ok(n)
}

fn legs_from_feet(paths: &[(String, Entity)], feet: &[String]) -> Result<Vec<IkLeg>, String> {
    feet.iter()
        .map(|foot| Ok(IkLeg { foot: foot.clone(), knee: ancestor(paths, foot, 1)?, thigh: ancestor(paths, foot, 2)? }))
        .collect()
}

/// An "IK Target" at the constraint's tip, set as its target (GameObject >
/// Animation Rigging > IK Target with the constraint as context).
pub fn create_target(world: &mut World, e: Entity) -> Option<Entity> {
    let item = world.get_resource::<editor_runtime::create_menu::CreateMenuItems>()?.by_kind("ik_target")?;
    Some((item.spawn)(world, Some(e)))
}

// ---------------------------------------------------------------------------
// Scene-view gizmos
// ---------------------------------------------------------------------------

/// Whether a selected object is `e` or above it, or is `also`.
fn shown(selection: &Selection, parents: &Query<&ChildOf>, e: Entity, also: &[Option<Entity>]) -> bool {
    selection.entities.iter().any(|s| {
        if also.contains(&Some(*s)) {
            return true;
        }
        let mut cur = e;
        for _ in 0..256 {
            if cur == *s {
                return true;
            }
            match parents.get(cur) {
                Ok(p) => cur = p.parent(),
                Err(_) => return false,
            }
        }
        false
    })
}

struct IkDrawer<'a, 'w, 's, P: Fn(Entity) -> Option<Vec3>> {
    gizmos: &'a mut Gizmos<'w, 's, EditorGizmos>,
    /// An object's world position.
    position: P,
}

impl<P: Fn(Entity) -> Option<Vec3>> IkDrawer<'_, '_, '_, P> {
    fn pos(&self, e: Entity) -> Option<Vec3> {
        (self.position)(e)
    }

    fn cross(&mut self, p: Vec3, r: f32, color: Srgba) {
        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            self.gizmos.line(p - axis * r, p + axis * r, color);
        }
    }

    /// Lines along the chain, a dot per joint; returns its length.
    fn chain(&mut self, chain: &[Entity], color: Srgba) -> f32 {
        let points: Vec<Vec3> = chain.iter().filter_map(|e| self.pos(*e)).collect();
        let length: f32 = points.windows(2).map(|w| (w[1] - w[0]).length()).sum();
        let r = (length * 0.03).max(1e-3);
        for w in points.windows(2) {
            self.gizmos.line(w[0], w[1], color);
        }
        for p in &points {
            self.gizmos.sphere(Isometry3d::from_translation(*p), r, color);
        }
        length
    }

    /// The chain, its target (a cross, a line from the tip) and its hint.
    fn binding(&mut self, b: &IkBinding, mid: Option<usize>) {
        let length = self.chain(&b.chain, css::DEEP_SKY_BLUE);
        let r = (length * 0.06).max(2e-3);
        let tip = b.chain.last().and_then(|e| self.pos(*e));
        if let Some(t) = b.target.and_then(|t| self.pos(t)) {
            self.cross(t, r, css::YELLOW);
            if let Some(tip) = tip {
                self.gizmos.line(tip, t, css::YELLOW.with_alpha(0.4));
            }
        }
        if let (Some(h), Some(m)) = (b.hint.and_then(|h| self.pos(h)), mid.and_then(|i| b.chain.get(i)).and_then(|e| self.pos(*e))) {
            self.gizmos.sphere(Isometry3d::from_translation(h), r * 0.6, css::MAGENTA);
            self.gizmos.line(m, h, css::MAGENTA.with_alpha(0.5));
        }
    }

    fn feet(&mut self, s: &FootPlacementState) {
        for leg in &s.legs {
            let length = self.chain(&leg.chain, css::DEEP_SKY_BLUE);
            let r = (length * 0.12).max(2e-3);
            if let Some(ray) = leg.ray {
                let end = ray.origin + ray.direction * ray.max_distance;
                self.gizmos.line(ray.origin, end, css::LIGHT_GRAY.with_alpha(0.6));
            }
            if let Some(hit) = leg.hit {
                let color = if leg.planted { css::LIME } else { css::ORANGE };
                let facing = Quat::from_rotation_arc(Vec3::Z, hit.normal.try_normalize().unwrap_or(Vec3::Y));
                self.gizmos.circle(Isometry3d::new(hit.point, facing), r, color);
                self.gizmos.line(hit.point, hit.point + hit.normal.normalize_or_zero() * r * 2.0, color);
            }
            if let Some(t) = leg.target {
                self.cross(t, r * 0.5, css::YELLOW);
            }
        }
        if let Some(p) = s.pelvis.and_then(|e| self.pos(e)) {
            let length: f32 = s.legs.iter().filter_map(|l| Some((self.pos(*l.chain.first()?)? - self.pos(*l.chain.last()?)?).length())).sum();
            self.gizmos.sphere(Isometry3d::from_translation(p), (length * 0.06).max(2e-3), css::ORANGE);
        }
    }
}

/// While a rig is selected (the model, a constraint object, or a target):
/// lines along its chains, the targets and hints, the feet's rays and where
/// they hit (green when planted).
#[allow(clippy::too_many_arguments)]
pub fn draw_ik_gizmos(
    mut gizmos: Gizmos<EditorGizmos>,
    state: Res<EditorState>,
    selection: Res<Selection>,
    parents: Query<&ChildOf>,
    globals: Query<&GlobalTransform>,
    two: Query<(Entity, &ik::TwoBoneIkState)>,
    chains: Query<(Entity, &ik::ChainIkState)>,
    looks: Query<(Entity, &LookAtIk, &ik::LookAtIkState)>,
    feet: Query<(Entity, &FootPlacementState)>,
) {
    if !state.show_helpers || state.hidden || selection.entities.is_empty() {
        return;
    }
    let mut d = IkDrawer { gizmos: &mut gizmos, position: |e: Entity| globals.get(e).ok().map(|g| g.translation()) };
    for (e, s) in &two {
        if shown(&selection, &parents, e, &[s.binding.target, s.binding.model]) {
            d.binding(&s.binding, Some(s.mid_index));
        }
    }
    for (e, s) in &chains {
        if shown(&selection, &parents, e, &[s.binding.target, s.binding.model]) {
            d.binding(&s.binding, None);
        }
    }
    for (e, c, s) in &looks {
        if shown(&selection, &parents, e, &[s.binding.target, s.binding.model]) {
            d.binding(&s.binding, None);
            // The aim axis of the last bone.
            if let (Some(head), Some(target)) = (s.binding.chain.last().and_then(|h| globals.get(*h).ok()), s.binding.target.and_then(|t| d.pos(t))) {
                let reach = (target - head.translation()).length();
                d.gizmos.line(head.translation(), head.translation() + head.rotation() * c.aim_axis.normalize_or_zero() * reach, css::AQUA);
            }
        }
    }
    for (e, s) in &feet {
        if shown(&selection, &parents, e, &[s.model]) {
            d.feet(s);
        }
    }
}

// ---------------------------------------------------------------------------
// editor.ik_add / editor.ik_info
// ---------------------------------------------------------------------------

fn bone_param(world: &World, paths: &[(String, Entity)], params: &Option<Value>, key: &str) -> Result<Option<String>, String> {
    match p_str(params, key).filter(|s| !s.trim().is_empty()) {
        Some(s) => bones::find_bone(paths, world, &s).map(|(p, _)| Some(p)).map_err(|e| format!("{key}: {e}")),
        None => Ok(None),
    }
}

/// An object parameter as the name a component stores.
fn object_param(world: &mut World, params: &Option<Value>, key: &str) -> Result<String, String> {
    let Some(v) = p(params, key).cloned() else { return Ok(String::new()) };
    let e = resolve_entity(world, &v).map_err(|e| format!("{key}: {e}"))?;
    world.get::<Name>(e).map(|n| n.as_str().to_string()).ok_or_else(|| format!("{key}: the object has no name to refer to it by"))
}

fn limit_param(params: &Option<Value>) -> Result<JointLimit, String> {
    if let Some(deg) = p_f32(params, "cone_limit") {
        return Ok(JointLimit::Cone { max_angle: deg });
    }
    if let Some(h) = p(params, "hinge") {
        let axis = h.get("axis").map(crate::remote::json_vec3).transpose()?.unwrap_or(Vec3::X);
        let f = |k: &str, d: f32| h.get(k).and_then(|v| v.as_f64()).map_or(d, |v| v as f32);
        return Ok(JointLimit::Hinge { axis, min: f("min", -90.0), max: f("max", 90.0) });
    }
    Ok(JointLimit::Free)
}

/// `editor.ik_add`: an IK constraint on a model, set up from a tip bone.
pub fn m_ik_add(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let kind_text = p_str(&params, "kind").ok_or("missing 'kind' (two_bone, chain, look_at or foot_placement)")?;
    let kind = IkKind::parse(&kind_text).ok_or_else(|| format!("unknown kind '{kind_text}' (two_bone, chain, look_at or foot_placement)"))?;
    let (_, paths) = model_bones(world, e)?;
    let weight = p_f32(&params, "weight").unwrap_or(1.0).clamp(0.0, 1.0);
    let target = object_param(world, &params, "target")?;
    let length = p(&params, "length").and_then(|v| v.as_u64()).map(|n| n as usize);
    // Build the component first (nothing changes when a bone is wrong).
    enum Built {
        Two(TwoBoneIk),
        Chain(ChainIk),
        Look(LookAtIk),
        Feet(FootPlacement),
    }
    let built = match kind {
        IkKind::TwoBone => {
            let tip = bone_param(world, &paths, &params, "tip")?.ok_or("two_bone needs 'tip' (the hand or foot bone)")?;
            let mid = match bone_param(world, &paths, &params, "mid")? {
                Some(m) => m,
                None => ancestor(&paths, &tip, 1)?,
            };
            let root = match bone_param(world, &paths, &params, "root")? {
                Some(r) => r,
                None => ancestor(&paths, &mid, 1)?,
            };
            let hint = object_param(world, &params, "hint")?;
            Built::Two(TwoBoneIk {
                weight,
                tip,
                mid,
                root,
                target,
                hint,
                maintain_target_rotation: p_bool(&params, "maintain_target_rotation").unwrap_or(false),
                ..default()
            })
        }
        IkKind::Chain => {
            let tip = bone_param(world, &paths, &params, "tip")?.ok_or("chain needs 'tip' (the chain's last bone)")?;
            let root = match bone_param(world, &paths, &params, "root")? {
                Some(r) => r,
                None => ancestor(&paths, &tip, length.unwrap_or(3).max(1))?,
            };
            let solver = match p_str(&params, "solver").map(|s| s.to_ascii_lowercase()) {
                Some(s) if s == "ccd" => ChainSolver::Ccd,
                Some(s) if s == "fabrik" => ChainSolver::Fabrik,
                Some(s) => return Err(format!("solver '{s}': fabrik or ccd")),
                None => ChainSolver::Fabrik,
            };
            let mut c = ChainIk { weight, root, tip, target, solver, limit: limit_param(&params)?, ..default() };
            if let Some(n) = p(&params, "iterations").and_then(|v| v.as_u64()) {
                c.iterations = n.clamp(1, 1000) as u32;
            }
            if let Some(t) = p_f32(&params, "tolerance") {
                c.tolerance = t.max(0.0);
            }
            Built::Chain(c)
        }
        IkKind::LookAt => {
            let bones_list = match p(&params, "bones").and_then(|v| v.as_array()).cloned() {
                Some(list) => {
                    let mut names = Vec::new();
                    for v in &list {
                        let s = v.as_str().ok_or("bones: a list of bone names or paths")?;
                        names.push(bones::find_bone(&paths, world, s).map_err(|e| format!("bones: {e}"))?.0);
                    }
                    let weights = aim_weights(names.len());
                    names.into_iter().zip(weights).map(|(bone, weight)| AimBone { bone, weight, ..default() }).collect()
                }
                None => {
                    let head = match bone_param(world, &paths, &params, "tip")? {
                        Some(h) => h,
                        None => find_head(&paths).ok_or("look_at needs 'tip' (the head) or 'bones'")?,
                    };
                    aim_chain(&paths, &head, length.unwrap_or(3))
                }
            };
            let mut c = LookAtIk { weight, bones: bones_list, target, ..default() };
            if let Some(v) = p(&params, "aim_axis") {
                c.aim_axis = crate::remote::json_vec3(v)?;
            }
            if let Some(b) = p_bool(&params, "keep_upright") {
                c.keep_upright = b;
            }
            Built::Look(c)
        }
        IkKind::FootPlacement => {
            let feet: Vec<String> = match p(&params, "feet").and_then(|v| v.as_array()).cloned() {
                Some(list) => {
                    let mut out = Vec::new();
                    for v in &list {
                        let s = v.as_str().ok_or("feet: a list of foot bone names or paths")?;
                        out.push(bones::find_bone(&paths, world, s).map_err(|e| format!("feet: {e}"))?.0);
                    }
                    out
                }
                None => bones::detect_feet(&paths),
            };
            if feet.is_empty() {
                return Err("no foot bones found: pass 'feet' (the foot / paw bone of each leg)".into());
            }
            let legs = legs_from_feet(&paths, &feet)?;
            let pelvis = match bone_param(world, &paths, &params, "pelvis")? {
                Some(p) => p,
                None => bones::common_parent(&legs.iter().map(|l| l.thigh.clone()).collect::<Vec<_>>()).unwrap_or_default(),
            };
            let mut c = FootPlacement { weight, legs, pelvis, ..default() };
            if let Some(v) = p_f32(&params, "max_step_down") {
                c.max_step_down = v.max(0.0);
            }
            if let Some(v) = p_f32(&params, "max_step_up") {
                c.max_step_up = v.max(0.0);
            }
            if let Some(v) = p_f32(&params, "foot_height_offset") {
                c.foot_height_offset = v;
            }
            if let Some(list) = p(&params, "layers").and_then(|v| v.as_array()) {
                c.layers = list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
            }
            Built::Feet(c)
        }
    };
    // Where it goes: the object, or a new object under it named `name`.
    let holder = match p_str(&params, "name").filter(|n| !n.trim().is_empty()) {
        Some(name) => {
            let parent = editor_runtime::prefab_overrides::content_root(world, e);
            world.spawn((Name::new(name.trim().to_string()), Transform::default(), Visibility::default(), ChildOf(parent))).id()
        }
        None => {
            if kind.on(world, e) {
                return Err(format!("it already has a {}: pass 'name' to put another on a new object under it", kind.label()));
            }
            e
        }
    };
    {
        let mut holder_mut = world.entity_mut(holder);
        match built {
            Built::Two(c) => holder_mut.insert(c),
            Built::Chain(c) => holder_mut.insert(c),
            Built::Look(c) => holder_mut.insert(c),
            Built::Feet(c) => holder_mut.insert(c),
        };
    }
    ik::resolve(world, holder, kind);
    if p_bool(&params, "create_target").unwrap_or(false) && kind != IkKind::FootPlacement {
        create_target(world, holder).ok_or("could not create the target")?;
        ik::resolve(world, holder, kind);
    }
    Ok(constraint_json(world, holder, kind))
}

fn pos_json(world: &World, e: Entity) -> Value {
    world.get::<GlobalTransform>(e).map_or(Value::Null, |g| vec3_json(g.translation()))
}

fn object_json(world: &World, name: &str, e: Option<Entity>) -> Value {
    if name.trim().is_empty() && e.is_none() {
        return Value::Null;
    }
    json!({
        "name": name,
        "entity": e.map(|e| e.to_bits()),
        "position": e.map_or(Value::Null, |e| pos_json(world, e)),
    })
}

fn binding_json(world: &World, b: &IkBinding, out: &mut serde_json::Map<String, Value>) {
    out.insert("model".into(), json!(b.model.map(|m| m.to_bits())));
    out.insert("problem".into(), json!(b.problem));
    let bones: Vec<Value> = b.chain.iter().zip(&b.paths).map(|(e, p)| json!({ "path": p, "position": pos_json(world, *e) })).collect();
    out.insert("bones".into(), Value::Array(bones));
    out.insert("target".into(), object_json(world, &b.target_name, b.target));
    let tip = b.chain.last().and_then(|e| world.get::<GlobalTransform>(*e)).map(|g| g.translation());
    out.insert("tip_position".into(), tip.map_or(Value::Null, vec3_json));
    let target = b.target.and_then(|t| world.get::<GlobalTransform>(t)).map(|g| g.translation());
    let measured = match (tip, target) {
        (Some(a), Some(b)) => json!((a - b).length()),
        _ => Value::Null,
    };
    out.insert("reach_error".into(), measured);
    out.insert("solver_error".into(), json!(b.reach_error()));
}

/// One constraint as `editor.ik_add` / `editor.ik_info` return it.
pub fn constraint_json(world: &World, e: Entity, kind: IkKind) -> Value {
    let mut out = serde_json::Map::new();
    out.insert("entity".into(), json!(e.to_bits()));
    out.insert("name".into(), json!(crate::ops::entity_label(world, e)));
    out.insert("kind".into(), json!(kind.label()));
    out.insert("weight".into(), json!(kind.weight(world, e)));
    let resolved = match kind {
        IkKind::TwoBone => world.get::<ik::TwoBoneIkState>(e).map(|s| {
            binding_json(world, &s.binding, &mut out);
            out.insert("hint".into(), object_json(world, &s.binding.hint_name, s.binding.hint));
        }),
        IkKind::Chain => world.get::<ik::ChainIkState>(e).map(|s| binding_json(world, &s.binding, &mut out)),
        IkKind::LookAt => world.get::<ik::LookAtIkState>(e).map(|s| {
            binding_json(world, &s.binding, &mut out);
            // How far the last bone's aim axis is off the target, in degrees.
            let aim = world.get::<LookAtIk>(e).map(|c| c.aim_axis).unwrap_or(Vec3::Z);
            let head = s.binding.chain.last().and_then(|h| world.get::<GlobalTransform>(*h));
            let target = s.binding.target.and_then(|t| world.get::<GlobalTransform>(t));
            let angle = match (head, target) {
                (Some(h), Some(t)) => {
                    let dir = t.translation() - h.translation();
                    Some((h.rotation() * aim.normalize_or_zero()).angle_between(dir).to_degrees())
                }
                _ => None,
            };
            out.insert("aim_error_degrees".into(), json!(angle));
        }),
        IkKind::FootPlacement => world.get::<FootPlacementState>(e).map(|s| {
            out.insert("model".into(), json!(s.model.map(|m| m.to_bits())));
            out.insert("problem".into(), json!(s.problem));
            out.insert("pelvis".into(), json!({ "path": s.pelvis_path, "offset": s.pelvis_offset }));
            let legs: Vec<Value> = s
                .legs
                .iter()
                .map(|l| {
                    json!({
                        "foot": l.paths.last(),
                        "knee": l.paths.get(l.knee_index),
                        "thigh": l.paths.first(),
                        "planted": l.planted,
                        "ground": l.hit.map(|h| vec3_json(h.point)),
                        "normal": l.hit.map(|h| vec3_json(h.normal)),
                        "offset": l.offset,
                        "target": l.target.map(vec3_json),
                        "foot_position": l.chain.last().map_or(Value::Null, |f| pos_json(world, *f)),
                    })
                })
                .collect();
            out.insert("legs".into(), Value::Array(legs));
        }),
    };
    if resolved.is_none() {
        out.insert("problem".into(), json!("not set up yet (it is resolved in the next frame)"));
    }
    Value::Object(out)
}

/// `editor.ik_info`: the constraints on an object and below it, and those
/// working on it as their model.
pub fn m_ik_info(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let mut found: Vec<(Entity, IkKind)> = Vec::new();
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        for k in ik::kinds_on(world, cur) {
            found.push((cur, k));
        }
        if let Some(children) = world.get::<Children>(cur) {
            stack.extend(children.iter());
        }
    }
    // Constraints elsewhere that work on this model.
    let mut elsewhere: Vec<(Entity, IkKind)> = Vec::new();
    for kind in IkKind::ALL {
        let models: Vec<(Entity, Option<Entity>)> = match kind {
            IkKind::TwoBone => world.query::<(Entity, &ik::TwoBoneIkState)>().iter(world).map(|(x, s)| (x, s.binding.model)).collect(),
            IkKind::Chain => world.query::<(Entity, &ik::ChainIkState)>().iter(world).map(|(x, s)| (x, s.binding.model)).collect(),
            IkKind::LookAt => world.query::<(Entity, &ik::LookAtIkState)>().iter(world).map(|(x, s)| (x, s.binding.model)).collect(),
            IkKind::FootPlacement => world.query::<(Entity, &FootPlacementState)>().iter(world).map(|(x, s)| (x, s.model)).collect(),
        };
        elsewhere.extend(models.into_iter().filter(|(x, m)| *m == Some(e) && !found.contains(&(*x, kind))).map(|(x, _)| (x, kind)));
    }
    found.extend(elsewhere);
    found.sort_by_key(|(x, k)| (x.index(), IkKind::ALL.iter().position(|a| a == k)));
    let list: Vec<Value> = found.iter().map(|(x, k)| constraint_json(world, *x, *k)).collect();
    Ok(json!({ "entity": e.to_bits(), "constraints": list }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aim_weights_end_with_the_whole_turn() {
        assert_eq!(aim_weights(1), vec![1.0]);
        assert_eq!(aim_weights(3), vec![0.3, 0.5, 1.0]);
        assert!(aim_weights(8).iter().all(|w| *w <= 1.0));
    }

    #[test]
    fn measured_axes_snap_to_the_nearest_axis() {
        assert_eq!(snap_axis(Vec3::new(0.01, 0.0, 0.99)), Vec3::Z);
        assert_eq!(snap_axis(Vec3::new(0.0, -2.0, 0.0)), Vec3::NEG_Y);
        let odd = snap_axis(Vec3::new(1.0, 1.0, 0.0));
        assert!((odd.length() - 1.0).abs() < 1e-2 && odd.x > 0.7);
    }

    #[test]
    fn heads_are_found_by_name() {
        let paths: Vec<(String, Entity)> = ["Rig/Hips/Spine/Neck/mixamorig:Head", "Rig/Hips/Spine/Neck/mixamorig:Head/mixamorig:HeadTop_End"]
            .iter()
            .map(|p| (p.to_string(), Entity::PLACEHOLDER))
            .collect();
        assert_eq!(find_head(&paths).as_deref(), Some("Rig/Hips/Spine/Neck/mixamorig:Head"));
        let chain = aim_chain(&paths, "Rig/Hips/Spine/Neck/mixamorig:Head", 3);
        // Only bones that exist: the Head's two parents are not listed in `paths`, so just the head.
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].weight, 1.0);
    }
}
