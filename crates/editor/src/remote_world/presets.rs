//! `editor.save_preset` / `editor.apply_preset` (Unity's Presets; see `crate::presets`).

use super::*;

pub fn m_save_preset(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let name = p_str(&params, "component").ok_or("missing 'component' (short name like 'UiButton' or a type path)")?;
    let (t, path) = resolve_component(world, &name)?;
    if !world.get_entity(e).is_ok_and(|er| er.contains_type_id(t)) {
        return Err(format!("{} has no {name}", ops::entity_label(world, e)));
    }
    let rel = crate::presets::save_preset(world, e, t, p_str(&params, "path").as_deref())?;
    Ok(json!({ "path": rel, "component": path }))
}

pub fn m_apply_preset(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = p_str(&params, "path").ok_or("missing 'path' (a .preset.ron file relative to assets/)")?;
    let targets = entities_param(world, &params)?;
    let (applied, short) = crate::presets::apply_preset(world, &targets, &rel)?;
    Ok(json!({ "applied": applied, "component": short }))
}
