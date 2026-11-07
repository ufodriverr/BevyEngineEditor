//! Generic component access for scripts, through Bevy reflection:
//!
//! ```rhai
//! let m = this.get("MaterialSpec");      // any reflected component, as a map
//! m.metallic = 1.0;
//! this.set("MaterialSpec", m);           // merged into the current value
//! this.set("PointLight", #{ intensity: 2000000.0 });
//! if !this.has_component("Rotator") { this.add("Rotator"); }
//! this.remove("Oscillator");
//! ```
//!
//! Reads see the world as it was when the frame's scripts started, plus this
//! frame's own `set` calls; writes are applied after all scripts ran (like the
//! rest of the scripting API). Component names can be short (`PointLight`) or
//! full type paths (`bevy_light::point_light::PointLight`).

use bevy::ecs::reflect::ReflectComponent;
use bevy::prelude::*;
use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
use editor_runtime::reflect_json::{JsonDeserializeProcessor, JsonSerializeProcessor};
use bevy::reflect::{PartialReflect, TypeRegistration, TypeRegistry};
use rhai::Dynamic;
use serde::de::DeserializeSeed;
use serde_json::Value;

/// Read-only access to the world while scripts run (set by `run_scripts` for
/// the duration of the script calls, cleared right after).
#[derive(Clone, Copy)]
pub(crate) struct WorldPtr(pub *const World);
// SAFETY: only dereferenced on the thread running the exclusive `run_scripts`
// system, while it holds `&mut World` and does not mutate it.
unsafe impl Send for WorldPtr {}
unsafe impl Sync for WorldPtr {}

/// A queued component change.
#[derive(Clone, Debug)]
pub(crate) enum ComponentOp {
    /// Merge this JSON into the component (insert it, from its default, if missing).
    Set { type_path: String, patch: Value },
    /// Insert the component's default value (no-op if present).
    Add { type_path: String },
    Remove { type_path: String },
}

impl ComponentOp {
    /// `set("PointLight")` for messages.
    fn describe(&self) -> String {
        let (call, path) = match self {
            ComponentOp::Set { type_path, .. } => ("set", type_path),
            ComponentOp::Add { type_path } => ("add", type_path),
            ComponentOp::Remove { type_path } => ("remove", type_path),
        };
        let short = path.split('<').next().unwrap_or(path).rsplit("::").next().unwrap_or(path);
        format!("{call}(\"{short}\")")
    }
}

/// Script event data as JSON. Entities (`this`, `find(..)`) become
/// `{"entity": id}` so other plugins can target exactly that object; a value
/// JSON cannot hold becomes null.
pub(crate) fn event_json(d: &Dynamic) -> Value {
    script_json(d, true).unwrap_or(Value::Null)
}

/// A `set(..)` patch as JSON: entities become `{"entity": id}` (the typed
/// merge stores the id, or its text in a `String` field such as a HUD's
/// `follow`); a value JSON cannot hold is an error.
pub(crate) fn dynamic_to_json(v: &Dynamic) -> Result<Value, String> {
    script_json(v, false)
}

fn script_json(d: &Dynamic, lenient: bool) -> Result<Value, String> {
    if let Some(e) = d.clone().try_cast::<crate::ScriptEntity>() {
        return Ok(serde_json::json!({ "entity": e.id }));
    }
    if let Some(m) = d.read_lock::<rhai::Map>() {
        return m.iter().map(|(k, v)| Ok((k.to_string(), script_json(v, lenient)?))).collect::<Result<_, String>>().map(Value::Object);
    }
    if let Some(a) = d.read_lock::<rhai::Array>() {
        return a.iter().map(|v| script_json(v, lenient)).collect::<Result<_, String>>().map(Value::Array);
    }
    match rhai::serde::from_dynamic::<Value>(d) {
        Ok(v) => Ok(v),
        Err(_) if lenient => Ok(Value::Null),
        Err(e) => Err(e.to_string()),
    }
}

/// An entity a script spawned this frame has a placeholder id in event data
/// until now: give it the real one.
pub(crate) fn remap_event_entities(v: &mut Value, spawned: &bevy::platform::collections::HashMap<u64, Entity>) {
    match v {
        Value::Object(m) => {
            if let Some(id) = m.get("entity").and_then(|i| i.as_u64())
                && let Some(e) = spawned.get(&id)
            {
                m.insert("entity".into(), Value::from(e.to_bits()));
            }
            m.values_mut().for_each(|x| remap_event_entities(x, spawned));
        }
        Value::Array(a) => a.iter_mut().for_each(|x| remap_event_entities(x, spawned)),
        _ => {}
    }
}

/// Where a script call is: "scripts/player.rhai:42".
pub(crate) fn origin(script: &str, pos: rhai::Position) -> String {
    match pos.line() {
        Some(line) => format!("{script}:{line}"),
        None => script.to_string(),
    }
}

pub(crate) fn find_registration<'a>(registry: &'a TypeRegistry, name: &str) -> Result<&'a TypeRegistration, String> {
    let name = name.trim();
    let reg = registry
        .get_with_type_path(name)
        .or_else(|| registry.get_with_short_type_path(name))
        .ok_or_else(|| {
            let lower = name.to_ascii_lowercase();
            let mut close: Vec<&str> = registry
                .iter()
                .filter(|r| r.data::<ReflectComponent>().is_some())
                .map(|r| r.type_info().type_path_table().short_path())
                .filter(|s| s.to_ascii_lowercase().contains(&lower))
                .take(5)
                .collect();
            close.sort();
            if close.is_empty() {
                format!("unknown component '{name}'")
            } else {
                format!("unknown component '{name}' (did you mean {})", close.join(", "))
            }
        })?;
    if reg.data::<ReflectComponent>().is_none() {
        return Err(format!("'{name}' is not a reflected component"));
    }
    Ok(reg)
}

fn to_json(value: &dyn PartialReflect, registry: &TypeRegistry) -> Result<Value, String> {
    let processor = JsonSerializeProcessor { handles: None };
    serde_json::to_value(TypedReflectSerializer::with_processor(value, registry, &processor)).map_err(|e| e.to_string())
}

fn from_json(value: &Value, reg: &TypeRegistration, registry: &TypeRegistry) -> Result<Box<dyn PartialReflect>, String> {
    let mut processor = JsonDeserializeProcessor { handles: None };
    TypedReflectDeserializer::with_processor(reg, registry, &mut processor).deserialize(value).map_err(|e| e.to_string())
}

/// Deep-merge `patch` into `base` (objects merge key by key, everything else replaces).
/// Merge a script's partial value into a component's JSON, following its
/// type: another enum variant replaces the old one (`#{ color: rgb(..) }` on a
/// `LinearRgba` color), and `Color` fields also take "#rrggbb" / "red".
pub(crate) fn merge(base: &mut Value, patch: &Value, info: &'static bevy::reflect::TypeInfo) {
    editor_runtime::reflect_json::merge_typed(base, patch, Some(info));
}

/// The registered type info for a full type path.
pub(crate) fn type_info(world: &World, type_path: &str) -> Option<&'static bevy::reflect::TypeInfo> {
    world.resource::<AppTypeRegistry>().read().get_with_type_path(type_path).map(|r| r.type_info())
}

/// The component's current value as JSON (`None` if the entity lacks it).
pub(crate) fn read_component(world: &World, entity: Entity, name: &str) -> Result<Option<(String, Value)>, String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let reg = find_registration(&registry, name)?;
    let type_path = reg.type_info().type_path().to_string();
    let Ok(er) = world.get_entity(entity) else { return Err("entity no longer exists".into()) };
    let reflect = reg.data::<ReflectComponent>().expect("checked");
    match reflect.reflect(er) {
        Some(v) => Ok(Some((type_path, to_json(v.as_partial_reflect(), &registry)?))),
        None => Ok(None),
    }
}

/// Default value of a component as JSON (for `set` on a missing component).
fn default_json(registry: &TypeRegistry, reg: &TypeRegistration) -> Result<Value, String> {
    let default = reg
        .data::<ReflectDefault>()
        .ok_or_else(|| format!("{} has no Default, add it with all fields", reg.type_info().type_path()))?
        .default();
    to_json(default.as_partial_reflect(), registry)
}

pub(crate) fn json_to_dynamic(v: &Value) -> Dynamic {
    rhai::serde::to_dynamic(v).unwrap_or(Dynamic::UNIT)
}

/// Type path of a component name (for queuing ops).
pub(crate) fn type_path_of(world: &World, name: &str) -> Result<String, String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    Ok(find_registration(&registry, name)?.type_info().type_path().to_string())
}

/// Apply queued component ops after the scripts ran.
pub(crate) fn apply_ops(world: &mut World, ops: Vec<(Entity, ComponentOp, String)>) {
    if ops.is_empty() {
        return;
    }
    let registry_arc = world.resource::<AppTypeRegistry>().clone();
    let registry = registry_arc.read();
    for (entity, op, origin) in ops {
        if world.get_entity(entity).is_err() {
            continue;
        }
        let result = match &op {
            ComponentOp::Set { type_path, patch } => (|| -> Result<(), String> {
                let reg = find_registration(&registry, type_path)?;
                let reflect = reg.data::<ReflectComponent>().expect("checked");
                let current = reflect.reflect(world.entity(entity)).map(|v| to_json(v.as_partial_reflect(), &registry));
                let (mut value, present) = match current {
                    Some(v) => (v?, true),
                    None => (default_json(&registry, reg)?, false),
                };
                merge(&mut value, patch, reg.type_info());
                let new_value = from_json(&value, reg, &registry)
                    .map_err(|e| editor_runtime::reflect_json::explain(e, reg.type_info()))?;
                let mut ec = world.entity_mut(entity);
                if present {
                    reflect.apply(&mut ec, new_value.as_ref());
                } else {
                    reflect.insert(&mut ec, new_value.as_ref(), &registry);
                }
                Ok(())
            })(),
            ComponentOp::Add { type_path } => (|| -> Result<(), String> {
                let reg = find_registration(&registry, type_path)?;
                let reflect = reg.data::<ReflectComponent>().expect("checked");
                if reflect.contains(world.entity(entity)) {
                    return Ok(());
                }
                let default = reg
                    .data::<ReflectDefault>()
                    .ok_or_else(|| format!("{type_path} has no Default; use set() with all fields"))?
                    .default();
                reflect.insert(&mut world.entity_mut(entity), default.as_partial_reflect(), &registry);
                Ok(())
            })(),
            ComponentOp::Remove { type_path } => (|| -> Result<(), String> {
                let reg = find_registration(&registry, type_path)?;
                reg.data::<ReflectComponent>().expect("checked").remove(&mut world.entity_mut(entity));
                Ok(())
            })(),
        };
        if let Err(e) = result {
            let who = world.get::<Name>(entity).map_or_else(|| entity.to_string(), |n| format!("'{n}' ({entity})"));
            warn!(target: "script", "{origin}: {} on {who} failed: {e}", op.describe());
        }
    }
}
