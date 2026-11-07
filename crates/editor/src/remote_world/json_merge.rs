//! Component JSON helpers for the API: defaults, inserting a component from
//! JSON. The reflect-aware merge itself (enum variants, `Option`s, colors by
//! name) is `editor_runtime::reflect_json`, shared with scripts.

use super::*;

pub use editor_runtime::reflect_json::{merge_typed, normalize};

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
        let err = match type_info_of(world, type_id) {
            Some(info) => editor_runtime::reflect_json::explain(&err, info),
            None => err.to_string(),
        };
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
