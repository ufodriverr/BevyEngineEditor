//! Binding a clip's tracks to the fields they animate, through reflection.
//!
//! A track names an object (a path of names below the animated root), a
//! component type and a field. [`RootBindings::build`] resolves each track
//! once: the entity, the component's `ReflectComponent`, the parsed reflect
//! path to the *property* (a number, or a vector / rotation / colour whose
//! channel the track animates) and the property's kind. Playing then only
//! samples the curves and writes through those accessors: no name lookups or
//! path parsing per frame. A root's bindings are made again on explicit
//! events only (its clips changed, names or parents changed below it; see
//! `player.rs`).
//!
//! Several tracks of one property share one binding, so a rotation animated
//! on x, y and z is written once per frame from all three Euler angles.

use std::any::TypeId;

use bevy::prelude::*;
use bevy::reflect::enums::{DynamicEnum, DynamicVariant, VariantInfo};
use bevy::reflect::{ParsedPath, PartialReflect, ReflectPath, ReflectRef, TypeInfo, TypeRegistry};

use super::clip::{ClipTrack, PropertyClip};

/// A number-like value a track writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScalarKind {
    F32,
    F64,
    I8,
    I16,
    I32,
    I64,
    Isize,
    U8,
    U16,
    U32,
    U64,
    Usize,
    Bool,
    /// An enum whose variants carry no data (the variant's index).
    Enum,
}

/// What kind of property a binding writes, and so what its channels are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyKind {
    /// One number, bool or plain enum.
    Scalar(ScalarKind),
    /// `Vec2` / `Vec3` / `Vec3A` / `Vec4`: x, y, z, w.
    Vector(usize),
    /// A `Quat`, animated as Euler angles in degrees (x, y, z; Unity's
    /// localEulerAngles: the rotation is Y * X * Z).
    Euler,
    /// A Bevy `Color`: r, g, b, a in sRGB (0..1).
    Color,
}

impl PropertyKind {
    /// The channel names (a scalar has one, named "").
    pub fn channels(self) -> &'static [&'static str] {
        match self {
            PropertyKind::Scalar(_) => &[""],
            PropertyKind::Vector(2) => &["x", "y"],
            PropertyKind::Vector(3) | PropertyKind::Euler => &["x", "y", "z"],
            PropertyKind::Vector(_) => &["x", "y", "z", "w"],
            PropertyKind::Color => &["r", "g", "b", "a"],
        }
    }

    /// Whether its values jump from key to key (bools, whole numbers, enums).
    pub fn stepped(self) -> bool {
        matches!(self, PropertyKind::Scalar(k) if !matches!(k, ScalarKind::F32 | ScalarKind::F64))
    }

    /// "float", "int", "bool", "enum", "vector", "rotation", "color".
    pub fn name(self) -> &'static str {
        match self {
            PropertyKind::Scalar(ScalarKind::F32 | ScalarKind::F64) => "float",
            PropertyKind::Scalar(ScalarKind::Bool) => "bool",
            PropertyKind::Scalar(ScalarKind::Enum) => "enum",
            PropertyKind::Scalar(_) => "int",
            PropertyKind::Vector(_) => "vector",
            PropertyKind::Euler => "rotation",
            PropertyKind::Color => "color",
        }
    }
}

/// A track's field, resolved on a component's value: the property's path
/// (in the component), its kind and the channel the track animates.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedField {
    pub property: String,
    pub kind: PropertyKind,
    pub channel: usize,
}

/// The value at `path` in `root` ("" is `root` itself).
pub fn element<'a>(root: &'a dyn PartialReflect, path: &str) -> Option<&'a dyn PartialReflect> {
    if path.is_empty() {
        return Some(root);
    }
    let parsed = ParsedPath::parse(path).ok()?;
    (&parsed).reflect_element(root).ok()
}

fn is_unit_enum(v: &dyn PartialReflect) -> bool {
    match v.get_represented_type_info() {
        Some(TypeInfo::Enum(info)) => info.variant_len() > 0 && info.iter().all(|x| matches!(x, VariantInfo::Unit(_))),
        _ => false,
    }
}

/// The kind of a value a single track can animate.
pub fn scalar_kind(v: &dyn PartialReflect) -> Option<ScalarKind> {
    macro_rules! is {
        ($t:ty) => {
            v.try_downcast_ref::<$t>().is_some()
        };
    }
    Some(if is!(f32) {
        ScalarKind::F32
    } else if is!(f64) {
        ScalarKind::F64
    } else if is!(i8) {
        ScalarKind::I8
    } else if is!(i16) {
        ScalarKind::I16
    } else if is!(i32) {
        ScalarKind::I32
    } else if is!(i64) {
        ScalarKind::I64
    } else if is!(isize) {
        ScalarKind::Isize
    } else if is!(u8) {
        ScalarKind::U8
    } else if is!(u16) {
        ScalarKind::U16
    } else if is!(u32) {
        ScalarKind::U32
    } else if is!(u64) {
        ScalarKind::U64
    } else if is!(usize) {
        ScalarKind::Usize
    } else if is!(bool) {
        ScalarKind::Bool
    } else if is_unit_enum(v) {
        ScalarKind::Enum
    } else {
        return None;
    })
}

/// The kind of a value whose channels tracks animate.
pub fn compound_kind(v: &dyn PartialReflect) -> Option<PropertyKind> {
    if v.try_downcast_ref::<Vec2>().is_some() {
        Some(PropertyKind::Vector(2))
    } else if v.try_downcast_ref::<Vec3>().is_some() || v.try_downcast_ref::<Vec3A>().is_some() {
        Some(PropertyKind::Vector(3))
    } else if v.try_downcast_ref::<Vec4>().is_some() {
        Some(PropertyKind::Vector(4))
    } else if v.try_downcast_ref::<Quat>().is_some() {
        Some(PropertyKind::Euler)
    } else if v.try_downcast_ref::<Color>().is_some() {
        Some(PropertyKind::Color)
    } else {
        None
    }
}

/// The kind of any value a property can be (scalar or compound).
pub fn property_kind(v: &dyn PartialReflect) -> Option<PropertyKind> {
    compound_kind(v).or_else(|| scalar_kind(v).map(PropertyKind::Scalar))
}

/// Resolve a track's `field` on a component's value: a channel of a
/// vector, rotation or colour ("translation.y", "rotation.x", "color.a"),
/// or a number / bool / plain enum ("intensity", "" for an enum component).
pub fn resolve_field(component: &dyn PartialReflect, field: &str) -> Result<ResolvedField, String> {
    let field = field.trim().trim_start_matches('.');
    if let Some((parent, last)) = field.rsplit_once('.')
        && let Some(kind) = element(component, parent).and_then(compound_kind)
    {
        let names = kind.channels();
        return match names.iter().position(|n| *n == last) {
            Some(channel) => Ok(ResolvedField { property: parent.to_string(), kind, channel }),
            None => Err(format!("'{last}' is not a channel of {parent} ({}: {})", kind.name(), names.join(", "))),
        };
    }
    let v = element(component, field).ok_or_else(|| format!("no field '{field}'"))?;
    if let Some(kind) = compound_kind(v) {
        let options: Vec<String> = kind.channels().iter().map(|c| format!("{field}.{c}")).collect();
        return Err(format!("'{field}' is a {}: animate its channels ({})", kind.name(), options.join(", ")));
    }
    match scalar_kind(v) {
        Some(k) => Ok(ResolvedField { property: field.to_string(), kind: PropertyKind::Scalar(k), channel: 0 }),
        None => Err(format!("'{field}' is not a number, bool, enum, vector, rotation or colour")),
    }
}

/// A rotation's Euler angles in degrees, [x, y, z] (Unity's order).
pub fn euler_degrees(q: Quat) -> [f32; 3] {
    let (y, x, z) = q.to_euler(EulerRot::YXZ);
    [x.to_degrees(), y.to_degrees(), z.to_degrees()]
}

/// The rotation of Euler angles in degrees [x, y, z].
pub fn quat_from_euler_degrees(e: [f32; 3]) -> Quat {
    Quat::from_euler(EulerRot::YXZ, e[1].to_radians(), e[0].to_radians(), e[2].to_radians())
}

/// Channel `ch` of a property's value.
pub fn read_channel(kind: PropertyKind, v: &dyn PartialReflect, ch: usize) -> Option<f32> {
    match kind {
        PropertyKind::Scalar(k) => read_scalar(k, v),
        PropertyKind::Vector(_) => {
            let arr: [f32; 4] = if let Some(x) = v.try_downcast_ref::<Vec2>() {
                [x.x, x.y, 0.0, 0.0]
            } else if let Some(x) = v.try_downcast_ref::<Vec3>() {
                [x.x, x.y, x.z, 0.0]
            } else if let Some(x) = v.try_downcast_ref::<Vec3A>() {
                [x.x, x.y, x.z, 0.0]
            } else {
                v.try_downcast_ref::<Vec4>()?.to_array()
            };
            arr.get(ch).copied()
        }
        PropertyKind::Euler => euler_degrees(*v.try_downcast_ref::<Quat>()?).get(ch).copied(),
        PropertyKind::Color => {
            let s = v.try_downcast_ref::<Color>()?.to_srgba();
            [s.red, s.green, s.blue, s.alpha].get(ch).copied()
        }
    }
}

fn read_scalar(k: ScalarKind, v: &dyn PartialReflect) -> Option<f32> {
    macro_rules! num {
        ($t:ty) => {
            v.try_downcast_ref::<$t>().map(|x| *x as f32)
        };
    }
    match k {
        ScalarKind::F32 => num!(f32),
        ScalarKind::F64 => num!(f64),
        ScalarKind::I8 => num!(i8),
        ScalarKind::I16 => num!(i16),
        ScalarKind::I32 => num!(i32),
        ScalarKind::I64 => num!(i64),
        ScalarKind::Isize => num!(isize),
        ScalarKind::U8 => num!(u8),
        ScalarKind::U16 => num!(u16),
        ScalarKind::U32 => num!(u32),
        ScalarKind::U64 => num!(u64),
        ScalarKind::Usize => num!(usize),
        ScalarKind::Bool => v.try_downcast_ref::<bool>().map(|b| if *b { 1.0 } else { 0.0 }),
        ScalarKind::Enum => match v.reflect_ref() {
            ReflectRef::Enum(e) => Some(e.variant_index() as f32),
            _ => None,
        },
    }
}

/// Write the channels that have a value into a property; returns whether
/// it changed (unchanged values are left alone, so nothing is marked
/// changed when a held key keeps the value).
pub fn write_channels(kind: PropertyKind, v: &mut dyn PartialReflect, vals: &[Option<f32>; 4]) -> bool {
    match kind {
        PropertyKind::Scalar(k) => match vals[0] {
            Some(x) => write_scalar(k, v, x),
            None => false,
        },
        PropertyKind::Vector(_) => {
            fn put(dst: &mut [f32], vals: &[Option<f32>; 4]) -> bool {
                let mut changed = false;
                for (d, s) in dst.iter_mut().zip(vals) {
                    if let Some(s) = s
                        && *d != *s
                    {
                        *d = *s;
                        changed = true;
                    }
                }
                changed
            }
            if let Some(x) = v.try_downcast_mut::<Vec2>() {
                let mut a = x.to_array();
                let c = put(&mut a, vals);
                *x = Vec2::from_array(a);
                c
            } else if let Some(x) = v.try_downcast_mut::<Vec3>() {
                let mut a = x.to_array();
                let c = put(&mut a, vals);
                *x = Vec3::from_array(a);
                c
            } else if let Some(x) = v.try_downcast_mut::<Vec3A>() {
                let mut a = x.to_array();
                let c = put(&mut a, vals);
                *x = Vec3A::from_array(a);
                c
            } else if let Some(x) = v.try_downcast_mut::<Vec4>() {
                let mut a = x.to_array();
                let c = put(&mut a, vals);
                *x = Vec4::from_array(a);
                c
            } else {
                false
            }
        }
        PropertyKind::Euler => {
            let Some(q) = v.try_downcast_mut::<Quat>() else { return false };
            // Channels without a value keep the rotation's own angles.
            let now = if vals[..3].iter().all(Option::is_some) { [0.0; 3] } else { euler_degrees(*q) };
            let e = [vals[0].unwrap_or(now[0]), vals[1].unwrap_or(now[1]), vals[2].unwrap_or(now[2])];
            let new = quat_from_euler_degrees(e);
            if q.abs_diff_eq(new, 1e-7) || q.abs_diff_eq(-new, 1e-7) {
                return false;
            }
            *q = new;
            true
        }
        PropertyKind::Color => {
            let Some(c) = v.try_downcast_mut::<Color>() else { return false };
            let s = c.to_srgba();
            let mut a = [s.red, s.green, s.blue, s.alpha];
            let mut changed = false;
            for (d, x) in a.iter_mut().zip(vals) {
                if let Some(x) = x
                    && *d != *x
                {
                    *d = *x;
                    changed = true;
                }
            }
            if changed {
                let s = Srgba::new(a[0], a[1], a[2], a[3]);
                // The colour keeps its space when it is linear.
                *c = match c {
                    Color::LinearRgba(_) => Color::LinearRgba(LinearRgba::from(s)),
                    _ => Color::Srgba(s),
                };
            }
            changed
        }
    }
}

fn write_scalar(k: ScalarKind, v: &mut dyn PartialReflect, x: f32) -> bool {
    macro_rules! num {
        ($t:ty, $conv:expr) => {{
            let Some(dst) = v.try_downcast_mut::<$t>() else { return false };
            let new: $t = $conv;
            if *dst == new {
                return false;
            }
            *dst = new;
            true
        }};
    }
    let r = x.round();
    match k {
        ScalarKind::F32 => num!(f32, x),
        ScalarKind::F64 => num!(f64, x as f64),
        ScalarKind::I8 => num!(i8, r as i8),
        ScalarKind::I16 => num!(i16, r as i16),
        ScalarKind::I32 => num!(i32, r as i32),
        ScalarKind::I64 => num!(i64, r as i64),
        ScalarKind::Isize => num!(isize, r as isize),
        ScalarKind::U8 => num!(u8, r.max(0.0) as u8),
        ScalarKind::U16 => num!(u16, r.max(0.0) as u16),
        ScalarKind::U32 => num!(u32, r.max(0.0) as u32),
        ScalarKind::U64 => num!(u64, r.max(0.0) as u64),
        ScalarKind::Usize => num!(usize, r.max(0.0) as usize),
        ScalarKind::Bool => num!(bool, x >= 0.5),
        ScalarKind::Enum => {
            let Some(TypeInfo::Enum(info)) = v.get_represented_type_info() else { return false };
            let index = r.max(0.0) as usize;
            let Some(variant) = info.variant_at(index.min(info.variant_len().saturating_sub(1))) else { return false };
            let ReflectRef::Enum(e) = v.reflect_ref() else { return false };
            if e.variant_name() == variant.name() {
                return false;
            }
            v.try_apply(&DynamicEnum::new(variant.name(), DynamicVariant::Unit)).is_ok()
        }
    }
}

/// The object `path` names below `root` ("" is the root; "Lid/Light" a
/// child named Lid and its child named Light; the first of equal names).
pub fn find_by_path(world: &World, root: Entity, path: &str) -> Result<Entity, String> {
    let mut at = root;
    for name in path.split('/').map(str::trim).filter(|s| !s.is_empty()) {
        let children: Vec<Entity> = world.get::<Children>(at).map(|c| c.to_vec()).unwrap_or_default();
        at = children
            .into_iter()
            .find(|c| world.get::<Name>(*c).is_some_and(|n| n.as_str() == name))
            .ok_or_else(|| format!("no object '{path}' (no child '{name}')"))?;
    }
    Ok(at)
}

/// The path of names from `root` down to `e` ("" for the root itself;
/// None when `e` is not below it).
pub fn path_from(world: &World, root: Entity, e: Entity) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut at = e;
    while at != root {
        parts.push(world.get::<Name>(at).map(|n| n.as_str().to_string()).unwrap_or_default());
        at = world.get::<ChildOf>(at)?.parent();
    }
    parts.reverse();
    Some(parts.join("/"))
}

/// A component type by its short name or full type path (one that is a component).
pub fn component_type<'r>(registry: &'r TypeRegistry, name: &str) -> Option<&'r bevy::reflect::TypeRegistration> {
    let name = name.trim();
    registry
        .get_with_type_path(name)
        .or_else(|| registry.get_with_short_type_path(name))
        .or_else(|| registry.iter().find(|r| r.type_info().type_path_table().short_path().eq_ignore_ascii_case(name)))
        .filter(|r| r.data::<ReflectComponent>().is_some())
}

/// One property the clips of a root animate.
#[derive(Clone)]
pub struct Binding {
    pub target: Entity,
    pub component: ReflectComponent,
    pub type_id: TypeId,
    /// The property's path in the component (None: the component itself).
    pub property: Option<ParsedPath>,
    /// The same, as text ("rotation", "" for the component).
    pub property_text: String,
    pub kind: PropertyKind,
}

impl Binding {
    /// The property's current value, channel `ch`.
    pub fn read(&self, world: &World, ch: usize) -> Option<f32> {
        let er = world.get_entity(self.target).ok()?;
        let value = self.component.reflect(er)?;
        let prop = match &self.property {
            Some(p) => p.reflect_element(value.as_partial_reflect()).ok()?,
            None => value.as_partial_reflect(),
        };
        read_channel(self.kind, prop, ch)
    }

    /// A copy of the property's value (to put back after a preview).
    pub fn snapshot(&self, world: &World) -> Option<Box<dyn PartialReflect>> {
        let er = world.get_entity(self.target).ok()?;
        let value = self.component.reflect(er)?;
        let prop = match &self.property {
            Some(p) => p.reflect_element(value.as_partial_reflect()).ok()?,
            None => value.as_partial_reflect(),
        };
        // A real copy keeps the type (compared and applied exactly); else a dynamic one.
        Some(prop.reflect_clone().map(|b| b.into_partial_reflect()).unwrap_or_else(|_| prop.to_dynamic()))
    }

    /// Put a copy taken with [`Self::snapshot`] back (marks the component
    /// changed only when the value differs).
    pub fn restore(&self, world: &mut World, saved: &dyn PartialReflect) -> bool {
        let Ok(mut ec) = world.get_entity_mut(self.target) else { return false };
        let Some(mut comp) = self.component.reflect_mut(&mut ec) else { return false };
        let differs = {
            let root = comp.bypass_change_detection().as_partial_reflect_mut();
            let prop = match &self.property {
                Some(p) => match p.reflect_element_mut(root) {
                    Ok(x) => x,
                    Err(_) => return false,
                },
                None => root,
            };
            let differs = prop.reflect_partial_eq(saved) != Some(true);
            if differs && prop.try_apply(saved).is_err() {
                return false;
            }
            differs
        };
        if differs {
            comp.set_changed();
        }
        differs
    }

    /// Write channel values (None: keep that channel).
    pub fn write(&self, world: &mut World, vals: &[Option<f32>; 4]) -> bool {
        let Ok(mut ec) = world.get_entity_mut(self.target) else { return false };
        let Some(mut comp) = self.component.reflect_mut(&mut ec) else { return false };
        let changed = {
            let root = comp.bypass_change_detection().as_partial_reflect_mut();
            let prop = match &self.property {
                Some(p) => match p.reflect_element_mut(root) {
                    Ok(x) => x,
                    Err(_) => return false,
                },
                None => root,
            };
            write_channels(self.kind, prop, vals)
        };
        if changed {
            comp.set_changed();
        }
        changed
    }
}

/// One track of a clip, bound: its index in the clip, the binding it
/// writes and the channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoundTrack {
    pub track: usize,
    pub binding: usize,
    pub channel: usize,
}

/// A clip playing on a root this frame: where (seconds into the clip,
/// already wrapped), how much (crossfade / blend tree share) and on which
/// Animator layer (0 for the Animation component).
#[derive(Clone, Copy, Debug)]
pub struct PoseRef<'a> {
    pub clip: &'a PropertyClip,
    pub tracks: &'a [BoundTrack],
    pub time: f32,
    pub weight: f32,
    pub layer: usize,
}

/// Everything the clips of one animated root write, resolved.
#[derive(Clone, Default)]
pub struct RootBindings {
    pub bindings: Vec<Binding>,
    /// Per clip (its key, the file path): its tracks that resolved.
    pub clips: Vec<(String, Vec<BoundTrack>)>,
    /// Tracks that could not be bound: "door_open.anim.ron: Lid: PointLight.intensity: no object 'Lid'".
    pub problems: Vec<String>,
}

impl RootBindings {
    /// Bind every clip's tracks on `root`.
    pub fn build(world: &World, root: Entity, clips: &[(&str, &PropertyClip)]) -> Self {
        let mut b = RootBindings::default();
        for (key, clip) in clips {
            b.add_clip(world, root, key, clip);
        }
        b
    }

    /// Bind one more clip (replacing its earlier binding, if any).
    pub fn add_clip(&mut self, world: &World, root: Entity, key: &str, clip: &PropertyClip) {
        let registry = world.resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        let mut tracks = Vec::new();
        for (i, t) in clip.tracks.iter().enumerate() {
            match self.bind_track(world, &registry, root, t) {
                Ok((binding, channel)) => tracks.push(BoundTrack { track: i, binding, channel }),
                Err(e) => self.problems.push(format!("{key}: {}: {e}", t.label())),
            }
        }
        self.clips.retain(|(k, _)| k != key);
        self.clips.push((key.to_string(), tracks));
    }

    pub fn clip(&self, key: &str) -> Option<&[BoundTrack]> {
        self.clips.iter().find(|(k, _)| k == key).map(|(_, t)| t.as_slice())
    }

    /// Resolve one track to a binding (shared with the other channels of
    /// the same property) and its channel.
    pub fn bind_track(&mut self, world: &World, registry: &TypeRegistry, root: Entity, t: &ClipTrack) -> Result<(usize, usize), String> {
        let target = find_by_path(world, root, &t.path)?;
        let reg = component_type(registry, &t.component).ok_or_else(|| format!("no component type '{}'", t.component))?;
        let rc = reg.data::<ReflectComponent>().ok_or_else(|| format!("'{}' is not a component", t.component))?.clone();
        let type_id = reg.type_id();
        let er = world.get_entity(target).map_err(|e| e.to_string())?;
        let value = rc.reflect(er).ok_or_else(|| format!("the object has no {}", t.component))?;
        let field = resolve_field(value.as_partial_reflect(), &t.field)?;
        if let Some(i) = self.bindings.iter().position(|b| b.target == target && b.type_id == type_id && b.property_text == field.property) {
            return Ok((i, field.channel));
        }
        let property = if field.property.is_empty() {
            None
        } else {
            Some(ParsedPath::parse(&field.property).map_err(|e| e.to_string())?)
        };
        self.bindings.push(Binding { target, component: rc, type_id, property, property_text: field.property, kind: field.kind });
        Ok((self.bindings.len() - 1, field.channel))
    }

    /// The value of every binding's channels for these poses (None: no
    /// pose animates that channel). The rule: the highest layer that
    /// animates a channel writes it; within one layer the clips blend by
    /// weight (stepped values: the largest weight's value).
    pub fn evaluate(&self, poses: &[PoseRef]) -> Vec<[Option<f32>; 4]> {
        #[derive(Clone, Copy)]
        struct Acc {
            layer: usize,
            sum: f32,
            weight: f32,
            best_weight: f32,
            best: f32,
        }
        let mut acc: Vec<[Option<Acc>; 4]> = vec![[None; 4]; self.bindings.len()];
        for pose in poses.iter().filter(|p| p.weight > 0.0) {
            for bt in pose.tracks {
                let (Some(track), Some(binding)) = (pose.clip.tracks.get(bt.track), self.bindings.get(bt.binding)) else { continue };
                let Some(v) = track.sample_as(pose.time, track.stepped || binding.kind.stepped()) else { continue };
                let Some(slot) = acc[bt.binding].get_mut(bt.channel) else { continue };
                let fresh = Acc { layer: pose.layer, sum: v * pose.weight, weight: pose.weight, best_weight: pose.weight, best: v };
                let replace = slot.as_ref().is_none_or(|a| pose.layer > a.layer);
                if replace {
                    *slot = Some(fresh);
                } else if let Some(a) = slot.as_mut()
                    && a.layer == pose.layer
                {
                    a.sum += v * pose.weight;
                    a.weight += pose.weight;
                    if pose.weight > a.best_weight {
                        a.best_weight = pose.weight;
                        a.best = v;
                    }
                }
            }
        }
        acc.iter()
            .zip(&self.bindings)
            .map(|(chs, b)| {
                let mut out = [None; 4];
                for (o, a) in out.iter_mut().zip(chs) {
                    *o = a.map(|a| if b.kind.stepped() { a.best } else { a.sum / a.weight });
                }
                out
            })
            .collect()
    }

    /// Write evaluated values; returns how many properties changed.
    pub fn write(&self, world: &mut World, values: &[[Option<f32>; 4]]) -> usize {
        let mut changed = 0;
        for (b, vals) in self.bindings.iter().zip(values) {
            if vals.iter().any(Option::is_some) && b.write(world, vals) {
                changed += 1;
            }
        }
        changed
    }

    /// Sample one clip at `time` (seconds, wrapped) onto the world: what
    /// the editor's preview and a script's `anim_clip_sample` do.
    pub fn sample(&self, world: &mut World, key: &str, clip: &PropertyClip, time: f32) -> usize {
        let Some(tracks) = self.clip(key) else { return 0 };
        let values = self.evaluate(&[PoseRef { clip, tracks, time, weight: 1.0, layer: 0 }]);
        self.write(world, &values)
    }

    /// The entities its bindings write (to watch for renames below them).
    pub fn targets(&self) -> impl Iterator<Item = Entity> + '_ {
        self.bindings.iter().map(|b| b.target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::property_clip::clip::PropertyClip;

    fn world() -> World {
        let mut w = World::new();
        let registry = AppTypeRegistry::default();
        {
            let mut r = registry.write();
            r.register::<Transform>();
            r.register::<PointLight>();
            r.register::<Visibility>();
            r.register::<Name>();
        }
        w.insert_resource(registry);
        w
    }

    fn door(w: &mut World) -> (Entity, Entity) {
        let root = w.spawn((Name::new("Door"), Transform::default())).id();
        let lamp = w.spawn((Name::new("Lamp"), Transform::default(), PointLight { intensity: 10.0, ..default() }, ChildOf(root))).id();
        (root, lamp)
    }

    #[test]
    fn fields_resolve_to_properties_and_channels() {
        let t = Transform::default();
        let r = resolve_field(t.as_partial_reflect(), "translation.y").unwrap();
        assert_eq!((r.property.as_str(), r.kind, r.channel), ("translation", PropertyKind::Vector(3), 1));
        let r = resolve_field(t.as_partial_reflect(), "rotation.z").unwrap();
        assert_eq!((r.property.as_str(), r.kind, r.channel), ("rotation", PropertyKind::Euler, 2));
        assert!(resolve_field(t.as_partial_reflect(), "rotation.w").unwrap_err().contains("not a channel"));
        assert!(resolve_field(t.as_partial_reflect(), "translation").unwrap_err().contains("translation.x"));
        assert!(resolve_field(t.as_partial_reflect(), "nope").unwrap_err().contains("no field"));
        let l = PointLight::default();
        let r = resolve_field(l.as_partial_reflect(), "intensity").unwrap();
        assert_eq!(r.kind, PropertyKind::Scalar(ScalarKind::F32));
        let r = resolve_field(l.as_partial_reflect(), "color.g").unwrap();
        assert_eq!((r.kind, r.channel), (PropertyKind::Color, 1));
        let r = resolve_field(l.as_partial_reflect(), "shadow_maps_enabled").unwrap();
        assert!(r.kind.stepped());
        let v = Visibility::Hidden;
        assert_eq!(resolve_field(v.as_partial_reflect(), "").unwrap().kind, PropertyKind::Scalar(ScalarKind::Enum));
    }

    #[test]
    fn channels_read_and_write() {
        let mut q = Quat::IDENTITY;
        assert!(write_channels(PropertyKind::Euler, q.as_partial_reflect_mut(), &[None, Some(90.0), None, None]));
        assert!((read_channel(PropertyKind::Euler, q.as_partial_reflect(), 1).unwrap() - 90.0).abs() < 1e-3);
        assert!(!write_channels(PropertyKind::Euler, q.as_partial_reflect_mut(), &[Some(0.0), Some(90.0), Some(0.0), None]), "same rotation");
        let mut c = Color::WHITE;
        assert!(write_channels(PropertyKind::Color, c.as_partial_reflect_mut(), &[Some(0.0), None, None, Some(0.5)]));
        let s = c.to_srgba();
        assert!(Vec4::new(s.red, s.green, s.blue, s.alpha).abs_diff_eq(Vec4::new(0.0, 1.0, 1.0, 0.5), 1e-5), "{s:?}");
        let mut v = Visibility::Inherited;
        assert!(write_channels(PropertyKind::Scalar(ScalarKind::Enum), v.as_partial_reflect_mut(), &[Some(1.0), None, None, None]));
        assert_eq!(read_channel(PropertyKind::Scalar(ScalarKind::Enum), v.as_partial_reflect(), 0), Some(1.0));
        let mut b = false;
        assert!(write_channels(PropertyKind::Scalar(ScalarKind::Bool), b.as_partial_reflect_mut(), &[Some(0.7), None, None, None]));
        assert!(b);
    }

    #[test]
    fn tracks_bind_by_path_and_missing_ones_are_skipped() {
        let mut w = world();
        let (root, lamp) = door(&mut w);
        let mut clip = PropertyClip::new("door", 1.0, 30.0);
        let ry = clip.add_track("", "Transform", "rotation.y", false);
        clip.set_key(ry, 0.0, 0.0);
        clip.set_key(ry, 1.0, 90.0);
        let li = clip.add_track("Lamp", "PointLight", "intensity", false);
        clip.set_key(li, 0.0, 0.0);
        clip.set_key(li, 1.0, 100.0);
        clip.add_track("Missing", "Transform", "translation.x", false);
        clip.add_track("", "PointLight", "intensity", false);
        clip.add_track("", "Transform", "nope.x", false);
        let rx = clip.add_track("", "Transform", "rotation.x", false);
        clip.set_key(rx, 0.0, 0.0);
        let b = RootBindings::build(&w, root, &[("door.anim.ron", &clip)]);
        assert_eq!(b.problems.len(), 3, "{:?}", b.problems);
        assert!(b.problems.iter().any(|p| p.contains("no object 'Missing'")));
        assert!(b.problems.iter().any(|p| p.contains("has no PointLight")));
        // rotation.x and rotation.y share one binding.
        assert_eq!(b.bindings.len(), 2);
        assert_eq!(b.sample(&mut w, "door.anim.ron", &clip, 1.0), 2);
        let rot = w.get::<Transform>(root).unwrap().rotation;
        assert!((euler_degrees(rot)[1] - 90.0).abs() < 1e-3);
        assert!((w.get::<PointLight>(lamp).unwrap().intensity - 100.0).abs() < 1e-3);
        // Sampling the same time again changes nothing.
        assert_eq!(b.sample(&mut w, "door.anim.ron", &clip, 1.0), 0);
        // A snapshot puts the value back exactly.
        let saved = b.bindings[1].snapshot(&w).unwrap();
        b.sample(&mut w, "door.anim.ron", &clip, 0.5);
        assert!(b.bindings[1].restore(&mut w, saved.as_ref()));
        assert_eq!(w.get::<PointLight>(lamp).unwrap().intensity, 100.0);
        assert_eq!(path_from(&w, root, lamp).as_deref(), Some("Lamp"));
    }

    #[test]
    fn layers_override_and_crossfades_blend() {
        let mut w = world();
        let (root, lamp) = door(&mut w);
        let mk = |v: f32| {
            let mut c = PropertyClip::new("c", 1.0, 30.0);
            let t = c.add_track("Lamp", "PointLight", "intensity", false);
            c.set_key(t, 0.0, v);
            c
        };
        let (a, b2, top) = (mk(0.0), mk(100.0), mk(7.0));
        let rb = RootBindings::build(&w, root, &[("a", &a), ("b", &b2), ("top", &top)]);
        let pose = |clip, key: &str, weight, layer| PoseRef { clip, tracks: rb.clip(key).unwrap(), time: 0.0, weight, layer };
        let v = rb.evaluate(&[pose(&a, "a", 0.25, 0), pose(&b2, "b", 0.75, 0)]);
        assert!((v[0][0].unwrap() - 75.0).abs() < 1e-3, "crossfade blends by weight");
        let v = rb.evaluate(&[pose(&a, "a", 1.0, 0), pose(&top, "top", 0.3, 1)]);
        assert_eq!(v[0][0], Some(7.0), "the higher layer writes");
        let v = rb.evaluate(&[pose(&a, "a", 0.0, 0)]);
        assert_eq!(v[0][0], None, "weight 0 writes nothing");
        rb.write(&mut w, &rb.evaluate(&[pose(&b2, "b", 1.0, 0)]));
        assert_eq!(w.get::<PointLight>(lamp).unwrap().intensity, 100.0);
    }
}
