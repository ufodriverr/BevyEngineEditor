//! Reflect-aware JSON merge: patch a component's JSON with a partial value
//! (colors by name, enum variants, `Option`s) and insert it back.

use super::*;

pub(super) const COLOR_PATH: &str = "bevy_color::color::Color";

/// '#ff0000', 'red', [1, 0, 0] or {r, g, b} for a `Color` field → reflect JSON.
pub(super) fn color_shorthand(patch: &Value) -> Option<Value> {
    let short = patch.is_string()
        || patch.is_array()
        || patch.as_object().is_some_and(|o| o.contains_key("r") && o.contains_key("g") && o.contains_key("b"));
    if !short {
        return None;
    }
    json_color(patch).ok().map(color_value)
}

pub(super) fn option_inner(info: &TypeInfo) -> Option<Option<&'static TypeInfo>> {
    let TypeInfo::Enum(en) = info else { return None };
    if !info.type_path().starts_with("core::option::Option<") {
        return None;
    }
    Some(en.variant("Some").and_then(|v| match v {
        VariantInfo::Tuple(t) => t.field_at(0).and_then(|f| f.type_info()),
        _ => None,
    }))
}

/// Convert friendly shorthands (colors) inside a full value.
pub(super) fn normalize(patch: &Value, info: Option<&'static TypeInfo>) -> Value {
    let Some(info) = info else { return patch.clone() };
    if info.type_path() == COLOR_PATH
        && let Some(c) = color_shorthand(patch)
    {
        return c;
    }
    if let Some(inner) = option_inner(info) {
        return if patch.is_null() { Value::Null } else { normalize(patch, inner) };
    }
    match (info, patch) {
        (TypeInfo::Struct(s), Value::Object(p)) => Value::Object(
            p.iter().map(|(k, v)| (k.clone(), normalize(v, s.field(k).and_then(|f| f.type_info())))).collect(),
        ),
        (TypeInfo::TupleStruct(ts), _) if ts.field_len() == 1 => normalize(patch, ts.field_at(0).and_then(|f| f.type_info())),
        (TypeInfo::Enum(en), Value::Object(p)) if p.len() == 1 => {
            let (k, v) = p.iter().next().unwrap();
            let payload = match en.variant(k) {
                Some(VariantInfo::Struct(sv)) => match v {
                    Value::Object(fields) => Value::Object(
                        fields
                            .iter()
                            .map(|(fk, fv)| (fk.clone(), normalize(fv, sv.field(fk).and_then(|f| f.type_info()))))
                            .collect(),
                    ),
                    other => other.clone(),
                },
                Some(VariantInfo::Tuple(tv)) if tv.field_len() == 1 => normalize(v, tv.field_at(0).and_then(|f| f.type_info())),
                _ => v.clone(),
            };
            let mut m = Map::new();
            m.insert(k.clone(), payload);
            Value::Object(m)
        }
        _ => patch.clone(),
    }
}

pub(super) fn merge_variant(base: &mut Value, patch: &Value, variant: Option<&VariantInfo>) {
    match variant {
        Some(VariantInfo::Struct(sv)) => match (&mut *base, patch) {
            (Value::Object(b), Value::Object(p)) => {
                for (k, v) in p {
                    let finfo = sv.field(k).and_then(|f| f.type_info());
                    match b.get_mut(k) {
                        Some(existing) => merge_typed(existing, v, finfo),
                        None => {
                            b.insert(k.clone(), normalize(v, finfo));
                        }
                    }
                }
            }
            (b, p) => *b = p.clone(),
        },
        Some(VariantInfo::Tuple(tv)) if tv.field_len() == 1 => {
            merge_typed(base, patch, tv.field_at(0).and_then(|f| f.type_info()))
        }
        _ => merge_json(base, patch),
    }
}

/// Deep-merge `patch` into `base` following the reflected type, so that
/// structs merge field by field, enums merge the payload of the same variant
/// (or switch variant), `Option`s accept `null`, and `Color` fields accept
/// '#rrggbb' / CSS names / [r, g, b(, a)].
pub fn merge_typed(base: &mut Value, patch: &Value, info: Option<&'static TypeInfo>) {
    let Some(info) = info else {
        merge_json(base, patch);
        return;
    };
    if base.is_null() {
        *base = normalize(patch, Some(info));
        return;
    }
    if info.type_path() == COLOR_PATH
        && let Some(c) = color_shorthand(patch)
    {
        *base = c;
        return;
    }
    if let Some(inner) = option_inner(info) {
        if patch.is_null() {
            *base = Value::Null;
        } else {
            merge_typed(base, patch, inner);
        }
        return;
    }
    match info {
        TypeInfo::Struct(s) => match (&mut *base, patch) {
            (Value::Object(b), Value::Object(p)) => {
                for (k, v) in p {
                    let finfo = s.field(k).and_then(|f| f.type_info());
                    match b.get_mut(k) {
                        Some(existing) => merge_typed(existing, v, finfo),
                        None => {
                            b.insert(k.clone(), normalize(v, finfo));
                        }
                    }
                }
            }
            (b, p) => *b = normalize(p, Some(info)),
        },
        TypeInfo::TupleStruct(ts) if ts.field_len() == 1 => {
            merge_typed(base, patch, ts.field_at(0).and_then(|f| f.type_info()))
        }
        TypeInfo::Enum(en) => {
            let base_variant = base.as_object().filter(|o| o.len() == 1).and_then(|o| o.keys().next().cloned());
            match (base_variant, patch.as_object()) {
                // Same variant: merge its payload.
                (Some(bv), Some(po)) if po.len() == 1 && po.contains_key(&bv) => {
                    let v = en.variant(&bv);
                    let b = base.get_mut(&bv).unwrap();
                    merge_variant(b, &po[&bv], v);
                }
                // Only fields of the current variant were given, e.g. {"radius": 2} for {"Sphere": {...}}.
                (Some(bv), Some(po)) if !po.keys().any(|k| en.variant(k).is_some()) => {
                    let v = en.variant(&bv);
                    let b = base.get_mut(&bv).unwrap();
                    merge_variant(b, patch, v);
                }
                _ => *base = normalize(patch, Some(info)),
            }
        }
        _ => *base = normalize(patch, Some(info)),
    }
}

/// Default value of a reflected type as JSON, if it has `ReflectDefault`.
pub fn default_json(world: &World, type_id: TypeId) -> Option<Value> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let default = registry.get(type_id)?.data::<ReflectDefault>()?.default();
    reflect_to_json(default.as_partial_reflect(), &registry).ok()
}

pub(super) fn type_info_of(world: &World, type_id: TypeId) -> Option<&'static TypeInfo> {
    world.resource::<AppTypeRegistry>().read().get_type_info(type_id)
}

/// Insert (replacing) a component from reflect JSON. Errors include the expected format.
pub(super) fn insert_component_json(world: &mut World, e: Entity, type_id: TypeId, path: &str, value: &Value) -> Result<(), String> {
    let reflected = json_to_reflect_world(world, type_id, value).map_err(|err| {
        let template = default_json(world, type_id)
            .map(|d| {
                let s = d.to_string();
                if s.len() > 600 { format!("{}...", &s[..600]) } else { s }
            })
            .map(|s| format!(" Expected format (the default value): {s}"))
            .unwrap_or_default();
        format!("invalid value for {path}: {err}.{template}")
    })?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let reg = registry.get(type_id).ok_or("type is not registered")?;
    let rc = reg
        .data::<ReflectComponent>()
        .ok_or_else(|| format!("{path} is not a reflected component (it lacks #[reflect(Component)])"))?;
    let mut ec = world.get_entity_mut(e).map_err(|_| format!("entity {e} does not exist"))?;
    rc.insert(&mut ec, reflected.as_partial_reflect(), &registry);
    Ok(())
}

pub(super) fn has_component(world: &World, e: Entity, type_id: TypeId) -> bool {
    world.get_entity(e).is_ok_and(|er| er.contains_type_id(type_id))
}
