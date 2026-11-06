//! `editor.systems` and `editor.resources`.

use super::*;

pub(super) const SCHEDULE_ORDER: &[&str] = &[
    "PreStartup",
    "Startup",
    "PostStartup",
    "First",
    "PreUpdate",
    "StateTransition",
    "RunFixedMainLoop",
    "FixedFirst",
    "FixedPreUpdate",
    "FixedUpdate",
    "FixedPostUpdate",
    "FixedLast",
    "Update",
    "SpawnScene",
    "PostUpdate",
    "Last",
];

pub fn m_systems(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    if world.resource::<ScheduleInfo>().schedules.is_empty() {
        crate::ui::world_panels::capture_schedules(world);
    }
    let schedule = p_str(&params, "schedule");
    let filter = p_str(&params, "filter").map(|s| s.to_lowercase());
    let include_engine = p_bool(&params, "include_engine").unwrap_or(false);
    let info = world.resource::<ScheduleInfo>().clone();
    let mut names: Vec<&String> = info.schedules.keys().collect();
    if let Some(s) = &schedule {
        names.retain(|n| n.eq_ignore_ascii_case(s));
        if names.is_empty() {
            let available: Vec<&String> = info.schedules.keys().collect();
            return Err(format!(
                "no schedule '{s}'. Available: {}",
                available.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    names.sort_by_key(|n| SCHEDULE_ORDER.iter().position(|m| m == n).unwrap_or(usize::MAX - 1));
    let mut out = Vec::new();
    let mut hidden_engine = 0usize;
    for name in names {
        let systems = &info.schedules[name];
        let shown: Vec<&String> = systems
            .iter()
            .filter(|s| {
                let engine = is_engine_name(s);
                if engine && !include_engine {
                    hidden_engine += 1;
                }
                include_engine || !engine
            })
            .filter(|s| filter.as_ref().is_none_or(|f| s.to_lowercase().contains(f)))
            .collect();
        if shown.is_empty() && schedule.is_none() {
            continue;
        }
        out.push(json!({ "schedule": name, "total": systems.len(), "systems": shown }));
    }
    let mut result = json!({ "schedules": out });
    if !include_engine {
        result["note"] = json!(format!(
            "{hidden_engine} Bevy/editor systems hidden (include_engine=true lists them). Systems are listed in run order; game systems in Update usually run only in Play mode."
        ));
    }
    Ok(result)
}

pub(super) fn resource_is_engine(name: &str) -> bool {
    let inner = name
        .trim_start_matches("bevy_state::state::resources::State<")
        .trim_start_matches("bevy_state::state::resources::NextState<");
    is_engine_name(inner)
}

pub fn m_resources(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let filter = p_str(&params, "filter").map(|s| s.to_lowercase());
    let include_engine = p_bool(&params, "include_engine").unwrap_or(false);
    let values = p_bool(&params, "values").unwrap_or(false);
    let rows: Vec<(String, Option<TypeId>)> =
        world.iter_resources().map(|(info, _)| (info.name().to_string(), info.type_id())).collect();
    let mut hidden = 0usize;
    let mut out: Vec<(String, Value)> = Vec::new();
    for (name, type_id) in rows {
        if !include_engine && resource_is_engine(&name) {
            hidden += 1;
            continue;
        }
        if filter.as_ref().is_some_and(|f| !name.to_lowercase().contains(f)) {
            continue;
        }
        let reflected = type_id.is_some_and(|t| {
            world
                .resource::<AppTypeRegistry>()
                .read()
                .get(t)
                .is_some_and(|r| r.data::<bevy::reflect::ReflectFromPtr>().is_some())
        });
        let short = short_type_name(&name);
        let mut v = json!({ "name": short, "type_path": name, "reflected": reflected });
        if values && reflected
            && let Some(t) = type_id
        {
            v["value"] = resource_json(world, t).unwrap_or(Value::Null);
        }
        out.push((short, v));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    let mut result = json!({ "resources": out.into_iter().map(|(_, v)| v).collect::<Vec<_>>() });
    if !include_engine {
        result["note"] = json!(format!("{hidden} Bevy/editor resources hidden (include_engine=true lists them)"));
    }
    Ok(result)
}
