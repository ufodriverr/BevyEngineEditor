//! Per-property overrides (Unity's): an instance's change to one field of a
//! component is stored as that field alone (its reflect path, ".translation",
//! and its value as RON), so the prefab's later changes to the component's
//! other fields still reach the instance, and one field can be reverted or
//! applied by itself.
//!
//! What counts as one property: a value serialized as one piece (a vector, a
//! quaternion, a color, a name, an asset handle: its parts never mix between
//! the prefab and the instance) or anything that is not a struct or tuple
//! (an enum, a list, a number, text). Structs and tuples are split into
//! their fields. A component that is a single value (Name) or switches
//! variant is stored whole, as before.

use bevy::asset::{EphemeralHandleBehavior, HandleDeserializeProcessor, HandleSerializeProcessor};
use bevy::prelude::*;
use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
use bevy::reflect::{ReflectFromReflect, ReflectPath, ReflectRef, ReflectSerialize, TypeRegistration, TypeRegistry};
use serde::de::DeserializeSeed;

/// A value of the registered type `reg` read from RON (asset handles load by
/// their paths when there is an asset server), as the concrete type when it
/// can be made one (it then serializes exactly as the component does).
pub(super) fn read(world: &World, registry: &TypeRegistry, reg: &TypeRegistration, text: &str) -> Option<Box<dyn PartialReflect>> {
    let mut de = ron::de::Deserializer::from_str(text).ok()?;
    let value = match world.get_resource::<AssetServer>().cloned() {
        Some(mut server) => {
            let mut processor = HandleDeserializeProcessor { load_from_path: &mut server };
            TypedReflectDeserializer::with_processor(reg, registry, &mut processor).deserialize(&mut de)
        }
        None => TypedReflectDeserializer::new(reg, registry).deserialize(&mut de),
    }
    .ok()?;
    match reg.data::<ReflectFromReflect>().and_then(|f| f.from_reflect(value.as_partial_reflect())) {
        Some(concrete) => Some(concrete.into_partial_reflect()),
        None => Some(value),
    }
}

/// A value as RON, as the overrides machinery writes components (asset
/// handles as their paths).
pub(super) fn write(registry: &TypeRegistry, value: &dyn PartialReflect) -> Option<String> {
    let processor = HandleSerializeProcessor { ephemeral_handle_behavior: EphemeralHandleBehavior::Silent };
    let ser = TypedReflectSerializer::with_processor(value, registry, &processor);
    ron::to_string(&ser).ok()
}

/// Whether `v` is one property (see the module docs).
fn is_property(registry: &TypeRegistry, v: &dyn PartialReflect) -> bool {
    let serialized_whole = v
        .get_represented_type_info()
        .and_then(|t| registry.get(t.type_id()))
        .is_some_and(|r| r.data::<ReflectSerialize>().is_some());
    serialized_whole || !matches!(v.reflect_ref(), ReflectRef::Struct(_) | ReflectRef::TupleStruct(_) | ReflectRef::Tuple(_))
}

fn same(a: &dyn PartialReflect, b: &dyn PartialReflect) -> bool {
    match a.reflect_partial_eq(b) {
        Some(eq) => eq,
        // No reflected PartialEq (e.g. some handles): compare the debug text.
        None => format!("{a:?}") == format!("{b:?}"),
    }
}

/// The fields of `a` and `b` (a struct or tuple of the same type) that
/// differ, one level down and further into fields that aren't properties.
fn fields(registry: &TypeRegistry, a: &dyn PartialReflect, b: &dyn PartialReflect, path: &mut String, out: &mut Vec<String>) {
    match (a.reflect_ref(), b.reflect_ref()) {
        (ReflectRef::Struct(x), ReflectRef::Struct(y)) => {
            for i in 0..x.field_len() {
                let Some(name) = x.name_at(i) else { continue };
                visit(registry, x.field_at(i), y.field(name), &format!(".{name}"), &mut *path, &mut *out);
            }
        }
        (ReflectRef::TupleStruct(x), ReflectRef::TupleStruct(y)) => {
            for i in 0..x.field_len() {
                visit(registry, x.field(i), y.field(i), &format!(".{i}"), &mut *path, &mut *out);
            }
        }
        (ReflectRef::Tuple(x), ReflectRef::Tuple(y)) => {
            for i in 0..x.field_len() {
                visit(registry, x.field(i), y.field(i), &format!(".{i}"), &mut *path, &mut *out);
            }
        }
        _ => {
            if !same(a, b) {
                out.push(path.clone());
            }
        }
    }
}

/// One field: compare it further, or (missing on one side) it differs.
fn visit(
    registry: &TypeRegistry,
    fa: Option<&dyn PartialReflect>,
    fb: Option<&dyn PartialReflect>,
    segment: &str,
    path: &mut String,
    out: &mut Vec<String>,
) {
    let len = path.len();
    path.push_str(segment);
    match (fa, fb) {
        (Some(fa), Some(fb)) => diff(registry, fa, fb, path, out),
        _ => out.push(path.clone()),
    }
    path.truncate(len);
}

fn diff(registry: &TypeRegistry, a: &dyn PartialReflect, b: &dyn PartialReflect, path: &mut String, out: &mut Vec<String>) {
    if is_property(registry, a) {
        if !same(a, b) {
            out.push(path.clone());
        }
        return;
    }
    fields(registry, a, b, path, out);
}

/// Whether a component value has several fields to override one by one.
fn splittable(v: &dyn PartialReflect) -> bool {
    match v.reflect_ref() {
        ReflectRef::Struct(x) => x.field_len() > 1,
        ReflectRef::TupleStruct(x) => x.field_len() > 1,
        _ => false,
    }
}

/// The properties of `component` (a type path) that differ between two of
/// its values (RON), as reflect paths (".translation"). None when the
/// component is one value (Name), a value can't be read, or nothing differs
/// as values (only the text): then it is overridden whole.
pub(super) fn changed(world: &World, registry: &TypeRegistry, component: &str, base: &str, now: &str) -> Option<Vec<String>> {
    let reg = registry.get_with_type_path(component)?;
    let a = read(world, registry, reg, base)?;
    let b = read(world, registry, reg, now)?;
    if !splittable(a.as_ref()) || a.reflect_ref().kind() != b.reflect_ref().kind() {
        return None;
    }
    let mut out = Vec::new();
    // (The component itself is split even when it serializes as one piece: Transform.)
    fields(registry, a.as_ref(), b.as_ref(), &mut String::new(), &mut out);
    (!out.is_empty() && !out.iter().any(String::is_empty)).then_some(out)
}

/// The value (RON) of property `field` of `component`'s value `text`.
pub(super) fn property(world: &World, registry: &TypeRegistry, component: &str, text: &str, field: &str) -> Option<String> {
    let reg = registry.get_with_type_path(component)?;
    let value = read(world, registry, reg, text)?;
    let element = field.reflect_element(value.as_ref()).ok()?;
    write(registry, element)
}

/// `component`'s value `text` with the given properties (path, RON) set.
/// A property the type doesn't have (any more) is skipped. None when the
/// value can't be read or written.
pub(super) fn patch(world: &World, registry: &TypeRegistry, component: &str, text: &str, props: &[(&str, &str)]) -> Option<String> {
    let reg = registry.get_with_type_path(component)?;
    let mut value = read(world, registry, reg, text)?;
    for (field, ron_value) in props {
        let Ok(target) = field.reflect_element_mut(value.as_mut()) else {
            debug!("prefab override: {component} has no property {field}");
            continue;
        };
        let Some(field_reg) = target.get_represented_type_info().and_then(|t| registry.get(t.type_id())) else { continue };
        let Some(new) = read(world, registry, field_reg, ron_value) else {
            warn!("prefab override: {component}{field}: can't read {ron_value}");
            continue;
        };
        if let Err(e) = target.try_apply(new.as_ref()) {
            warn!("prefab override: {component}{field}: {e}");
        }
    }
    match reg.data::<ReflectFromReflect>().and_then(|f| f.from_reflect(value.as_ref())) {
        Some(concrete) => write(registry, concrete.as_partial_reflect()),
        None => write(registry, value.as_ref()),
    }
}

/// `field` as stored: a reflect path with its leading dot ("translation"
/// and ".translation" are the same property; "" = the whole component).
pub fn normalize_field(field: &str) -> String {
    let f = field.trim();
    if f.is_empty() || f.starts_with('.') || f.starts_with('[') { f.to_string() } else { format!(".{f}") }
}

/// Whether property `inner` is `outer` or inside it (".translation" covers
/// ".translation" and ".translation.x"; "" covers everything).
pub fn covers(outer: &str, inner: &str) -> bool {
    outer.is_empty()
        || inner == outer
        || inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Reflect, Clone, Default, PartialEq, Debug)]
    #[reflect(Default, PartialEq, Debug)]
    struct Settings {
        radius: f32,
        label: String,
    }

    #[derive(Component, Reflect, Clone, Default, PartialEq, Debug)]
    #[reflect(Component, Default, PartialEq, Debug)]
    struct Lamp {
        power: f32,
        color: Vec3,
        settings: Settings,
    }

    fn world() -> World {
        let mut world = World::new();
        let registry = AppTypeRegistry::default();
        {
            let mut r = registry.write();
            r.register::<Lamp>();
            r.register::<Settings>();
            r.register::<Transform>();
            r.register::<Name>();
        }
        world.insert_resource(registry);
        world
    }

    fn ron_of(world: &World, v: &dyn PartialReflect) -> String {
        write(&world.resource::<AppTypeRegistry>().read(), v).unwrap()
    }

    #[test]
    fn changed_properties_are_leaf_fields_but_vectors_stay_whole() {
        let world = world();
        let path = <Lamp as bevy::reflect::TypePath>::type_path();
        let base = Lamp { power: 1.0, color: Vec3::ONE, settings: Settings { radius: 2.0, label: "a".into() } };
        let mut now = base.clone();
        now.power = 3.0;
        now.color.y = 0.5;
        now.settings.radius = 4.0;
        let mut want = base.clone();
        want.settings.radius = 4.0;
        let (b, n, w) = (ron_of(&world, &base), ron_of(&world, &now), ron_of(&world, &want));
        let registry = world.resource::<AppTypeRegistry>().read();
        let props = changed(&world, &registry, path, &b, &n).unwrap();
        assert_eq!(props, vec![".power".to_string(), ".color".to_string(), ".settings.radius".to_string()]);
        // Patch the base with the instance's radius only: the rest stays the base's.
        let radius = property(&world, &registry, path, &n, ".settings.radius").unwrap();
        let patched = patch(&world, &registry, path, &b, &[(".settings.radius", radius.as_str())]).unwrap();
        assert_eq!(patched, w);
        // Unknown properties are skipped, not fatal.
        assert_eq!(patch(&world, &registry, path, &b, &[(".nope", "1.0")]).unwrap(), b);
    }

    #[test]
    fn transform_is_split_and_a_name_is_whole() {
        let world = world();
        let t = <Transform as bevy::reflect::TypePath>::type_path();
        let (b, n) = (ron_of(&world, &Transform::IDENTITY), ron_of(&world, &Transform::from_xyz(0.0, 3.0, 0.0)));
        let name = <Name as bevy::reflect::TypePath>::type_path();
        let (nb, nn) = (ron_of(&world, &Name::new("A")), ron_of(&world, &Name::new("B")));
        let registry = world.resource::<AppTypeRegistry>().read();
        assert_eq!(changed(&world, &registry, t, &b, &n), Some(vec![".translation".to_string()]));
        assert_eq!(changed(&world, &registry, name, &nb, &nn), None, "a name is one value");
    }

    #[test]
    fn fields_are_normalized_and_cover_their_parts() {
        assert_eq!(normalize_field("translation"), ".translation");
        assert_eq!(normalize_field(".translation"), ".translation");
        assert_eq!(normalize_field(""), "");
        assert!(covers(".translation", ".translation.x"));
        assert!(covers(".translation", ".translation"));
        assert!(!covers(".translation", ".translationx"));
        assert!(covers("", ".scale"));
        assert!(!covers(".scale", ""));
    }
}
