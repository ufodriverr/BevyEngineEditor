//! Multi-object editing and component copy / paste for the Inspector.
//!
//! With several objects selected the Inspector edits the primary one as usual;
//! afterwards [`propagate`] compares the component with its value from before
//! the edit and copies only the fields that changed to the other objects (like
//! Unity: editing `Position.x` sets `x` on every selected object and leaves
//! their `y` and `z` alone).

use std::any::TypeId;
use std::fmt::Write as _;

use bevy::asset::{EphemeralHandleBehavior, HandleSerializeProcessor};
use bevy::prelude::*;
use bevy::reflect::serde::TypedReflectSerializer;
use bevy::reflect::{ReflectPath, ReflectRef};

/// Reflect paths (`.field`, `.0`, `[3]`) of the leaf values that differ
/// between two values of the same type. An empty path means the whole value
/// (e.g. a top-level enum that switched variant).
pub fn changed_paths(before: &dyn PartialReflect, after: &dyn PartialReflect) -> Vec<String> {
    let mut out = Vec::new();
    diff(before, after, &mut String::new(), &mut out);
    out
}

fn same_leaf(a: &dyn PartialReflect, b: &dyn PartialReflect) -> bool {
    match a.reflect_partial_eq(b) {
        Some(eq) => eq,
        // No reflected PartialEq (e.g. some handles): compare the debug text.
        None => format!("{a:?}") == format!("{b:?}"),
    }
}

fn descend(
    a: Option<&dyn PartialReflect>,
    b: Option<&dyn PartialReflect>,
    path: &mut String,
    segment: std::fmt::Arguments,
    out: &mut Vec<String>,
) {
    let len = path.len();
    let _ = path.write_fmt(segment);
    match (a, b) {
        (Some(a), Some(b)) => diff(a, b, path, out),
        _ => out.push(path.clone()),
    }
    path.truncate(len);
}

fn diff(a: &dyn PartialReflect, b: &dyn PartialReflect, path: &mut String, out: &mut Vec<String>) {
    match (a.reflect_ref(), b.reflect_ref()) {
        (ReflectRef::Struct(x), ReflectRef::Struct(y)) => {
            for i in 0..x.field_len() {
                let Some(name) = x.name_at(i) else { continue };
                descend(x.field_at(i), y.field(name), path, format_args!(".{name}"), out);
            }
        }
        (ReflectRef::TupleStruct(x), ReflectRef::TupleStruct(y)) => {
            for i in 0..x.field_len() {
                descend(x.field(i), y.field(i), path, format_args!(".{i}"), out);
            }
        }
        (ReflectRef::Tuple(x), ReflectRef::Tuple(y)) => {
            for i in 0..x.field_len() {
                descend(x.field(i), y.field(i), path, format_args!(".{i}"), out);
            }
        }
        (ReflectRef::List(x), ReflectRef::List(y)) if x.len() == y.len() => {
            for i in 0..x.len() {
                descend(x.get(i), y.get(i), path, format_args!("[{i}]"), out);
            }
        }
        (ReflectRef::Array(x), ReflectRef::Array(y)) if x.len() == y.len() => {
            for i in 0..x.len() {
                descend(x.get(i), y.get(i), path, format_args!("[{i}]"), out);
            }
        }
        (ReflectRef::Enum(x), ReflectRef::Enum(y)) if x.variant_name() == y.variant_name() => {
            for i in 0..x.field_len() {
                match x.name_at(i) {
                    Some(name) => descend(x.field_at(i), y.field(name), path, format_args!(".{name}"), out),
                    None => descend(x.field_at(i), y.field_at(i), path, format_args!(".{i}"), out),
                }
            }
        }
        _ => {
            if !same_leaf(a, b) {
                out.push(path.clone());
            }
        }
    }
}

/// Copy the values at `paths` from `source` into `target`. Returns how many applied.
pub fn apply_paths(target: &mut dyn PartialReflect, source: &dyn PartialReflect, paths: &[String]) -> usize {
    let mut applied = 0;
    for p in paths {
        let ok = if p.is_empty() {
            target.try_apply(source).is_ok()
        } else {
            match (p.as_str().reflect_element(source), p.as_str().reflect_element_mut(target)) {
                (Ok(src), Ok(dst)) => dst.try_apply(src).is_ok(),
                _ => false,
            }
        };
        applied += ok as usize;
    }
    applied
}

/// Fields of component `t` where any of `others` differs from `primary`
/// (Unity's "mixed values"): leaf reflect paths without the leading dot.
pub fn differing_paths(world: &World, primary: Entity, others: &[Entity], t: TypeId) -> Vec<String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let Some(rc) = registry.get(t).and_then(|r| r.data::<ReflectComponent>()) else { return Vec::new() };
    let Some(a) = world.get_entity(primary).ok().and_then(|er| rc.reflect(er)) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    // Capped: the Inspector calls this every frame.
    for &o in others.iter().take(64) {
        let Some(b) = world.get_entity(o).ok().and_then(|er| rc.reflect(er)) else { continue };
        for p in changed_paths(a.as_partial_reflect(), b.as_partial_reflect()) {
            let p = p.trim_start_matches('.').to_string();
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// A reflected copy of a component (for diffing or the clipboard).
pub fn clone_component(world: &World, e: Entity, t: TypeId) -> Option<Box<dyn Reflect>> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let rc = registry.get(t)?.data::<ReflectComponent>()?;
    rc.reflect(world.get_entity(e).ok()?)?.reflect_clone().ok()
}

/// After an Inspector edit of component `t` on `from`, copy the fields that
/// changed (compared with `before`) to the same component on `to`. Returns how
/// many objects were updated.
pub fn propagate(world: &mut World, from: Entity, to: &[Entity], t: TypeId, before: Option<&dyn Reflect>) -> usize {
    let Some(after) = clone_component(world, from, t) else { return 0 };
    let paths = match before {
        Some(b) => changed_paths(b.as_partial_reflect(), after.as_partial_reflect()),
        None => vec![String::new()],
    };
    if paths.is_empty() {
        return 0;
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let Some(rc) = registry.get(t).and_then(|r| r.data::<ReflectComponent>()) else { return 0 };
    let mut updated = 0;
    for &o in to {
        if o == from {
            continue;
        }
        let Ok(mut ec) = world.get_entity_mut(o) else { continue };
        let Some(mut value) = rc.reflect_mut(&mut ec) else { continue };
        if apply_paths(value.as_partial_reflect_mut(), after.as_partial_reflect(), &paths) > 0 {
            updated += 1;
        }
    }
    updated
}

/// The Inspector's component clipboard (Copy Component / Paste …).
pub struct ComponentClipboard {
    pub type_id: TypeId,
    pub short: String,
    pub value: Box<dyn Reflect>,
}

impl ComponentClipboard {
    pub fn copy(world: &World, e: Entity, t: TypeId, short: &str) -> Option<Self> {
        Some(Self { type_id: t, short: short.to_string(), value: clone_component(world, e, t)? })
    }
}

/// RON text of a reflected value (asset handles as their paths).
pub fn to_ron(world: &World, value: &dyn PartialReflect) -> Option<String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let processor = HandleSerializeProcessor { ephemeral_handle_behavior: EphemeralHandleBehavior::Silent };
    let ser = TypedReflectSerializer::with_processor(value, &registry, &processor);
    ron::ser::to_string_pretty(&ser, ron::ser::PrettyConfig::default()).ok()
}

/// Overwrite component `t` on every target that has it. Returns how many changed.
pub fn paste_values(world: &mut World, targets: &[Entity], t: TypeId, value: &dyn PartialReflect) -> usize {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let Some(rc) = registry.get(t).and_then(|r| r.data::<ReflectComponent>()) else { return 0 };
    let mut n = 0;
    for &e in targets {
        let Ok(mut ec) = world.get_entity_mut(e) else { continue };
        if let Some(mut v) = rc.reflect_mut(&mut ec)
            && v.try_apply(value).is_ok()
        {
            n += 1;
        }
    }
    n
}

/// Add component `t` with `value` to every target that does not have it yet.
pub fn paste_new(world: &mut World, targets: &[Entity], t: TypeId, value: &dyn PartialReflect) -> usize {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let Some(rc) = registry.get(t).and_then(|r| r.data::<ReflectComponent>()) else { return 0 };
    let mut n = 0;
    for &e in targets {
        let Ok(mut ec) = world.get_entity_mut(e) else { continue };
        if !rc.contains(ec.as_readonly()) {
            rc.insert(&mut ec, value, &registry);
            n += 1;
        }
    }
    n
}

/// Whether component `t` has a reflected `Default` (needed for Reset).
pub fn has_default(world: &World, t: TypeId) -> bool {
    world.resource::<AppTypeRegistry>().read().get(t).is_some_and(|r| r.data::<ReflectDefault>().is_some())
}

/// Reset component `t` to its default on every target.
pub fn reset(world: &mut World, targets: &[Entity], t: TypeId) -> usize {
    let default = {
        let registry = world.resource::<AppTypeRegistry>().read();
        let Some(d) = registry.get(t).and_then(|r| r.data::<ReflectDefault>()) else { return 0 };
        d.default()
    };
    paste_values(world, targets, t, default.as_partial_reflect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Reflect, Clone, Default, PartialEq, Debug)]
    enum Shape {
        #[default]
        Dot,
        Circle {
            radius: f32,
        },
        Pair(f32, f32),
    }

    #[derive(Reflect, Clone, Default, PartialEq, Debug)]
    struct Thing {
        pos: Vec3,
        name: String,
        tags: Vec<u32>,
        shape: Shape,
        flag: bool,
    }

    #[test]
    fn differing_paths_lists_mixed_fields() {
        let mut world = World::new();
        world.init_resource::<AppTypeRegistry>();
        world.resource::<AppTypeRegistry>().write().register::<Transform>();
        let a = world.spawn(Transform::from_xyz(1.0, 2.0, 3.0)).id();
        let b = world.spawn(Transform::from_xyz(1.0, 5.0, 3.0)).id();
        let c = world.spawn(Transform::from_xyz(1.0, 2.0, 3.0).with_scale(Vec3::splat(2.0))).id();
        let t = TypeId::of::<Transform>();
        assert!(differing_paths(&world, a, &[], t).is_empty());
        let mut d = differing_paths(&world, a, &[b, c], t);
        d.sort();
        assert_eq!(d, vec!["scale.x", "scale.y", "scale.z", "translation.y"]);
    }

    #[test]
    fn only_changed_leaves_are_reported() {
        let a = Thing { pos: Vec3::new(1.0, 2.0, 3.0), tags: vec![1, 2], shape: Shape::Circle { radius: 1.0 }, ..default() };
        let mut b = a.clone();
        b.pos.x = 5.0;
        b.tags[1] = 7;
        b.shape = Shape::Circle { radius: 2.0 };
        let paths = changed_paths(&a, &b);
        assert_eq!(paths, vec![".pos.x", ".tags[1]", ".shape.radius"]);
        assert!(changed_paths(&a, &a.clone()).is_empty());
    }

    #[test]
    fn variant_and_length_changes_replace_the_whole_field() {
        let a = Thing { tags: vec![1], shape: Shape::Dot, ..default() };
        let b = Thing { tags: vec![1, 2], shape: Shape::Pair(1.0, 2.0), ..default() };
        assert_eq!(changed_paths(&a, &b), vec![".tags", ".shape"]);
    }

    #[test]
    fn apply_copies_only_the_changed_fields() {
        let before = Thing { pos: Vec3::ZERO, name: "a".into(), ..default() };
        let mut after = before.clone();
        after.pos.y = 4.0;
        after.shape = Shape::Pair(1.0, 2.0);
        let paths = changed_paths(&before, &after);
        let mut other = Thing { pos: Vec3::new(9.0, 9.0, 9.0), name: "other".into(), flag: true, ..default() };
        assert_eq!(apply_paths(&mut other, &after, &paths), 2);
        assert_eq!(other.pos, Vec3::new(9.0, 4.0, 9.0));
        assert_eq!(other.shape, Shape::Pair(1.0, 2.0));
        assert_eq!(other.name, "other");
        assert!(other.flag);
    }

    #[test]
    fn propagate_edits_between_entities() {
        let mut world = World::new();
        world.init_resource::<AppTypeRegistry>();
        world.resource::<AppTypeRegistry>().write().register::<Transform>();
        let a = world.spawn(Transform::from_xyz(1.0, 2.0, 3.0)).id();
        let b = world.spawn(Transform::from_xyz(7.0, 8.0, 9.0).with_scale(Vec3::splat(2.0))).id();
        let before = clone_component(&world, a, TypeId::of::<Transform>()).unwrap();
        world.get_mut::<Transform>(a).unwrap().translation.y = 5.0;
        assert_eq!(propagate(&mut world, a, &[b], TypeId::of::<Transform>(), Some(before.as_ref())), 1);
        let t = world.get::<Transform>(b).unwrap();
        assert_eq!(t.translation, Vec3::new(7.0, 5.0, 9.0));
        assert_eq!(t.scale, Vec3::splat(2.0));
    }
}
