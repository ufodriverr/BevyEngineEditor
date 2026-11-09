//! Hitboxes and ragdolls in the editor (`editor_runtime::hitbox`, Unity's
//! Ragdoll Wizard): the model card's "Hitboxes & Ragdoll" section (the bones
//! to use, Create Hitboxes, Create Ragdoll, ragdoll on / off while playing),
//! `editor.create_hitboxes`, `editor.create_ragdoll`, `editor.ragdoll`, and
//! what `editor.raycast` reports about a hit hitbox. Hitboxes are colliders:
//! the Scene view draws them with the other colliders (in their own color),
//! following the bones.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::SimulationState;
use editor_runtime::hitbox::{
    self, BoneChoice, CreatedHitboxes, DEFAULT_TOTAL_MASS, HITBOX_LAYER, HitboxHooks, Ragdoll, RagdollCommand, RagdollJoint, RagdollRequest,
    RagdollState,
};
use editor_runtime::ik::{self, bones};
use editor_runtime::project::PhysicsSettings;
use serde_json::{Value, json};

use crate::remote::{entity_param, entity_ref_json, json_vec3, p, p_bool, p_f32, p_str, vec3_json};
use crate::state::set_status;
use crate::ui::EditorUiState;

fn playing(world: &World) -> bool {
    world.get_resource::<State<SimulationState>>().is_some_and(|s| *s.get() != SimulationState::Editing)
}

fn physics_present(world: &World) -> bool {
    world.get_resource::<HitboxHooks>().and_then(|h| h.physics).is_some()
}

/// The project gets the layer `name` (Project Settings > Physics > Layers)
/// when it lacks it. Returns whether it was added (false without a project).
pub fn ensure_layer(world: &mut World, name: &str) -> Result<bool, String> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(false);
    }
    let Ok((_, mut config)) = crate::project_settings::current(world) else { return Ok(false) };
    if config.physics.is_layer(name) {
        return Ok(false);
    }
    if config.physics.layers.len() >= PhysicsSettings::MAX_LAYERS {
        return Err(format!("the project has {} layers already: free one for '{name}' (Project Settings > Physics)", PhysicsSettings::MAX_LAYERS));
    }
    config.physics.layers.push(name.to_string());
    crate::project_settings::apply(world, config)?;
    Ok(true)
}

/// Create Hitboxes (Edit mode): hitboxes on the model's bones on `layer`,
/// the layer added to the project when missing. Returns what was made and
/// whether the layer was added.
pub fn create(world: &mut World, e: Entity, bones_wanted: Option<&[BoneChoice]>, layer: &str) -> Result<(CreatedHitboxes, bool), String> {
    if playing(world) {
        return Err("stop Play first: hitboxes are made in Edit mode (what Play changes goes on Stop)".into());
    }
    let made = hitbox::create_hitboxes(world, e, bones_wanted, layer)?;
    let added = ensure_layer(world, layer)?;
    Ok((made, added))
}

/// Remove the model's hitboxes (and its ragdoll, which needs them).
pub fn remove(world: &mut World, e: Entity) -> Result<usize, String> {
    let model = hitbox::model_for(world, e).ok_or("not a model object")?;
    let old = hitbox::hitboxes_of(world, model);
    for h in &old {
        if let Ok(ec) = world.get_entity_mut(*h) {
            ec.despawn();
        }
    }
    world.entity_mut(model).remove::<Ragdoll>();
    Ok(old.len())
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

/// What a query hit when the collider is a hitbox: {name, damage_multiplier,
/// bone {id, name}, bone_path, character {id, name}}; null otherwise.
pub fn hitbox_json(world: &World, collider: Entity) -> Value {
    let Some(fns) = world.get_resource::<HitboxHooks>().and_then(|h| h.physics) else { return Value::Null };
    let Some(h) = (fns.hit)(world, collider) else { return Value::Null };
    let bone_path = h.bone.and_then(|b| {
        let model = bones::model_of(world, b)?;
        bones::path_of(&bones::bone_paths(world, model), b)
    });
    json!({
        "name": h.name,
        "damage_multiplier": h.damage_multiplier,
        "bone": h.bone.map(|b| entity_ref_json(world, b)),
        "bone_path": bone_path,
        "character": entity_ref_json(world, h.character),
    })
}

fn joint_json(j: &RagdollJoint) -> Value {
    match *j {
        RagdollJoint::None => json!({ "kind": "none" }),
        RagdollJoint::Ball { swing, twist } => json!({ "kind": "ball", "swing": swing, "twist": twist }),
        RagdollJoint::Hinge { max_bend } => json!({ "kind": "hinge", "max_bend": max_bend }),
    }
}

fn ragdoll_json(world: &World, model: Entity, r: &Ragdoll) -> Value {
    json!({
        "model": entity_ref_json(world, model),
        "total_mass": r.total_mass,
        "parts": r.parts.iter().map(|p| json!({
            "bone": p.bone,
            "parent": if p.parent.is_empty() { Value::Null } else { Value::String(p.parent.clone()) },
            "mass": (p.mass as f64 * 1000.0).round() / 1000.0,
            "joint": joint_json(&p.joint),
        })).collect::<Vec<_>>(),
    })
}

fn state_name(s: Option<RagdollState>) -> Value {
    match s {
        Some(RagdollState::Animated) => json!("Animated"),
        Some(RagdollState::Ragdoll) => json!("Ragdoll"),
        None => Value::Null,
    }
}

/// `bones`: names or paths, or {bone, name, multiplier} objects.
fn bone_choices(params: &Option<Value>) -> Result<Option<Vec<BoneChoice>>, String> {
    let Some(list) = p(params, "bones") else { return Ok(None) };
    let list = list.as_array().ok_or("'bones' is a list of bone names or paths (or {bone, name, multiplier} objects)")?;
    let mut out = Vec::with_capacity(list.len());
    for v in list {
        match v {
            Value::String(s) => out.push(BoneChoice { bone: s.clone(), ..default() }),
            Value::Object(o) => out.push(BoneChoice {
                bone: o.get("bone").and_then(|b| b.as_str()).ok_or("a bone object needs 'bone' (its name or path)")?.to_string(),
                name: o.get("name").and_then(|n| n.as_str()).map(str::to_string),
                damage_multiplier: o.get("multiplier").or_else(|| o.get("damage_multiplier")).and_then(|m| m.as_f64()).map(|m| m as f32),
            }),
            other => return Err(format!("'bones' entries are bone names or {{bone, name, multiplier}}, not {other}")),
        }
    }
    Ok(Some(out))
}

// ---------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------

/// `editor.create_hitboxes {entity, bones?, layer?}`.
pub fn m_create_hitboxes(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let choices = bone_choices(&params)?;
    let layer = p_str(&params, "layer").filter(|l| !l.trim().is_empty()).unwrap_or_else(|| HITBOX_LAYER.to_string());
    let (made, layer_added) = create(world, e, choices.as_deref(), &layer)?;
    let list: Vec<Value> = made
        .hitboxes
        .iter()
        .map(|(h, bone)| {
            let hb = world.get::<hitbox::Hitbox>(*h).cloned().unwrap_or_default();
            json!({
                "entity": entity_ref_json(world, *h),
                "bone": bone,
                "name": hb.name,
                "damage_multiplier": hb.damage_multiplier,
                "position": vec3_json(ik::global_transform(world, *h).translation()),
            })
        })
        .collect();
    Ok(json!({
        "model": entity_ref_json(world, made.model),
        "humanoid": made.humanoid,
        "replaced": made.replaced,
        "layer": layer,
        "layer_added": layer_added,
        "count": list.len(),
        "hitboxes": list,
    }))
}

/// `editor.create_ragdoll {entity, total_mass?}`.
pub fn m_create_ragdoll(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    if playing(world) {
        return Err("stop Play first: a ragdoll is set up in Edit mode".into());
    }
    if !physics_present(world) {
        return Err("ragdolls need the physics plugin".into());
    }
    let mass = p_f32(&params, "total_mass").unwrap_or(DEFAULT_TOTAL_MASS);
    if !(mass.is_finite() && mass > 0.0) {
        return Err(format!("total_mass must be above 0 (kg), not {mass}"));
    }
    let (model, ragdoll) = hitbox::create_ragdoll(world, e, mass)?;
    Ok(ragdoll_json(world, model, &ragdoll))
}

/// The object with the `Ragdoll` for `e`: itself or its model.
fn ragdoll_owner(world: &World, e: Entity) -> Option<Entity> {
    if world.get::<Ragdoll>(e).is_some() {
        return Some(e);
    }
    hitbox::model_for(world, e).filter(|m| world.get::<Ragdoll>(*m).is_some())
}

/// `editor.ragdoll {entity, on?, impulse?, point?}`: the state, and while
/// playing a request to turn it on or off.
pub fn m_ragdoll(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let owner = ragdoll_owner(world, e).ok_or("no Ragdoll on it or its model (editor.create_ragdoll first)")?;
    let on = p_bool(&params, "on");
    let requested = match on {
        None => Value::Null,
        Some(_) if !playing(world) => return Err("a ragdoll turns on or off only while playing (editor.play first)".into()),
        Some(on) => {
            let command = if on {
                let impulse = p(&params, "impulse").map(json_vec3).transpose()?.unwrap_or(Vec3::ZERO);
                let point = p(&params, "point").map(json_vec3).transpose()?;
                RagdollCommand::Enable { impulse, point }
            } else {
                RagdollCommand::Disable
            };
            world.write_message(RagdollRequest { entity: owner, command });
            json!(if on { "on" } else { "off" })
        }
    };
    let r = world.get::<Ragdoll>(owner).cloned().unwrap_or_default();
    let mut out = ragdoll_json(world, owner, &r);
    out["state"] = state_name(world.get::<RagdollState>(owner).copied());
    out["playing"] = json!(playing(world));
    out["requested"] = requested;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Inspector: the model card's section
// ---------------------------------------------------------------------------

/// The bones ticked in the card, and whether the user changed the suggestion
/// (an untouched suggestion of a humanoid makes the wizard's boxes and capsules).
#[derive(Clone, Default)]
struct BonePicks {
    paths: Vec<String>,
    humanoid: bool,
    edited: bool,
}

/// "Hitboxes & Ragdoll" on a model's card (Edit mode: the bones, Create
/// Hitboxes, Remove, Create Ragdoll; Play: the ragdoll on / off).
pub fn model_card(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity) {
    if !physics_present(world) {
        return;
    }
    let count = hitbox::hitboxes_of(world, e).len();
    let ragdoll = world.get::<Ragdoll>(e).map(|r| (r.parts.len(), r.total_mass));
    ui.add_space(4.0);
    egui::CollapsingHeader::new("Hitboxes & Ragdoll").id_salt(("hitbox_card", e)).default_open(count > 0).show(ui, |ui| {
        ui.weak(match (count, ragdoll) {
            (0, _) => "No hitboxes: colliders on the bones that hits report (head, torso, limb) and a ragdoll can use.".to_string(),
            (n, None) => format!("{n} hitboxes on the bones (layer {HITBOX_LAYER} by default)."),
            (n, Some((parts, mass))) => format!("{n} hitboxes; ragdoll of {parts} parts, {mass} kg."),
        });
        if playing(world) {
            play_controls(ui, world, e, ragdoll.is_some());
            return;
        }
        let paths: Vec<(String, Entity)> =
            bones::bone_paths(world, e).into_iter().filter(|(_, b)| world.get::<hitbox::Hitbox>(*b).is_none()).collect();
        if paths.is_empty() {
            ui.weak("The model is still loading.");
            return;
        }
        let id = egui::Id::new(("hitbox_bones", e));
        let mut picks: BonePicks = match ui.data(|d| d.get_temp::<BonePicks>(id)) {
            Some(p) => p,
            None => {
                let (paths, humanoid) = hitbox::suggested_bones(world, e);
                BonePicks { paths, humanoid, edited: false }
            }
        };
        let header = if picks.edited || !picks.humanoid {
            format!("Bones ({} picked)", picks.paths.len())
        } else {
            format!("Bones ({} from the humanoid avatar)", picks.paths.len())
        };
        egui::CollapsingHeader::new(header).id_salt(("hitbox_bone_list", e)).show(ui, |ui| {
            ui.weak("Tick the bones that get a hitbox (each runs to the next ticked bone below it, or its child).");
            egui::ScrollArea::vertical().id_salt(("hitbox_bone_scroll", e)).max_height(220.0).show(ui, |ui| {
                for (path, _) in &paths {
                    let depth = path.matches('/').count();
                    let mut on = picks.paths.contains(path);
                    ui.horizontal(|ui| {
                        ui.add_space(depth as f32 * 8.0);
                        if ui.checkbox(&mut on, bones::bone_name(path)).on_hover_text(path.as_str()).changed() {
                            if on {
                                picks.paths.push(path.clone());
                            } else {
                                picks.paths.retain(|p| p != path);
                            }
                            picks.edited = true;
                        }
                    });
                }
            });
            if ui.small_button("Suggest again").on_hover_text("The humanoid avatar's bones, else the bones named like a head, spine, hips, arms and legs").clicked() {
                let (paths, humanoid) = hitbox::suggested_bones(world, e);
                picks = BonePicks { paths, humanoid, edited: false };
            }
        });
        ui.horizontal_wrapped(|ui| {
            let create = ui
                .add_enabled(!picks.paths.is_empty(), egui::Button::new("Create Hitboxes"))
                .on_hover_text("A capsule or box per ticked bone, sized from the bone lengths and the mesh (Unity's Ragdoll Wizard); replaces the model's hitboxes");
            if create.clicked() {
                let choices: Option<Vec<BoneChoice>> =
                    (picks.edited || !picks.humanoid).then(|| picks.paths.iter().map(|p| BoneChoice { bone: p.clone(), ..default() }).collect());
                s.queue(move |w| match create_from_card(w, e, choices.as_deref()) {
                    Ok(msg) => set_status(w, msg),
                    Err(err) => set_status(w, format!("Create Hitboxes: {err}")),
                });
            }
            if count > 0 && ui.button("Remove Hitboxes").on_hover_text("Delete the model's hitbox objects (and its ragdoll)").clicked() {
                s.queue(move |w| match remove(w, e) {
                    Ok(n) => {
                        crate::history::commit(w, "Remove Hitboxes");
                        set_status(w, format!("Removed {n} hitboxes"));
                    }
                    Err(err) => set_status(w, format!("Remove Hitboxes: {err}")),
                });
            }
        });
        let mass_id = egui::Id::new(("ragdoll_mass", e));
        let mut mass: f32 = ui.data(|d| d.get_temp(mass_id)).unwrap_or(ragdoll.map_or(DEFAULT_TOTAL_MASS, |r| r.1));
        ui.horizontal_wrapped(|ui| {
            let make = ui
                .add_enabled(count > 0, egui::Button::new(if ragdoll.is_some() { "Rebuild Ragdoll" } else { "Create Ragdoll" }))
                .on_hover_text("Each hitbox a body tied to the one above it (ball joints, hinges for elbows and knees), the mass shared by size. Off until a script calls this.ragdoll(true)");
            ui.add(egui::DragValue::new(&mut mass).range(0.1..=100_000.0).speed(0.5).suffix(" kg"));
            if make.clicked() {
                s.queue(move |w| match hitbox::create_ragdoll(w, e, mass) {
                    Ok((_, r)) => {
                        crate::history::commit(w, "Create Ragdoll");
                        set_status(w, format!("Ragdoll of {} parts, {} kg", r.parts.len(), r.total_mass));
                    }
                    Err(err) => set_status(w, format!("Create Ragdoll: {err}")),
                });
            }
        });
        ui.data_mut(|d| {
            d.insert_temp(id, picks);
            d.insert_temp(mass_id, mass);
        });
    });
}

/// The Ragdoll component's card: the total mass, then its parts as a table
/// (the part's bone and the one it hangs from by name, full path on hover;
/// its mass; its joint and limits), aligned in columns. Returns whether a
/// value changed (the caller makes it an undo step).
pub fn ragdoll_card(ui: &mut egui::Ui, world: &mut World, e: Entity, editable: bool) -> bool {
    let Some(mut r) = world.get::<Ragdoll>(e).cloned() else { return false };
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label("Total Mass").on_hover_text("The mass the parts share (kg); Rebuild Ragdoll on the model shares it again by size");
        changed |= ui.add_enabled(editable, egui::DragValue::new(&mut r.total_mass).range(0.1..=100_000.0).speed(0.5).suffix(" kg")).changed();
        ui.weak(format!("{} parts", r.parts.len()));
    });
    if r.parts.is_empty() {
        ui.weak("No parts: Create Ragdoll on the model's card (Hitboxes & Ragdoll).");
    }
    let degrees = |ui: &mut egui::Ui, value: &mut f32, what: &str| {
        ui.add_enabled(editable, egui::DragValue::new(value).range(0.0..=180.0).speed(0.5).suffix("°")).on_hover_text(what).changed()
    };
    egui::Grid::new(("ragdoll_parts", e)).num_columns(4).striped(true).spacing([12.0, 2.0]).show(ui, |ui| {
        ui.weak("Part");
        ui.weak("Hangs from");
        ui.weak("Mass");
        ui.weak("Joint");
        ui.end_row();
        for part in &mut r.parts {
            ui.label(bones::bone_name(&part.bone)).on_hover_text(part.bone.as_str());
            if part.parent.trim().is_empty() {
                ui.weak("(root)").on_hover_text("The root part: it carries the others");
            } else {
                ui.label(bones::bone_name(&part.parent)).on_hover_text(part.parent.as_str());
            }
            changed |= ui.add_enabled(editable, egui::DragValue::new(&mut part.mass).range(0.0..=10_000.0).speed(0.05).suffix(" kg")).changed();
            ui.horizontal(|ui| match &mut part.joint {
                RagdollJoint::None => {
                    ui.weak("none");
                }
                RagdollJoint::Ball { swing, twist } => {
                    ui.label("Ball");
                    changed |= degrees(ui, swing, "Swing: the cone it turns in");
                    changed |= degrees(ui, twist, "Twist: about the bone, each way");
                }
                RagdollJoint::Hinge { max_bend } => {
                    ui.label("Hinge");
                    changed |= degrees(ui, max_bend, "Max bend: from straight");
                }
            });
            ui.end_row();
        }
    });
    if changed && let Some(mut ragdoll) = world.get_mut::<Ragdoll>(e) {
        *ragdoll = r;
    }
    changed
}

/// The card's Create Hitboxes: one undo step and a status line.
fn create_from_card(world: &mut World, e: Entity, choices: Option<&[BoneChoice]>) -> Result<String, String> {
    let (made, added) = create(world, e, choices, HITBOX_LAYER)?;
    crate::history::commit(world, "Create Hitboxes");
    let mut msg = format!("Created {} hitboxes", made.hitboxes.len());
    if made.replaced > 0 {
        msg.push_str(&format!(" (replacing {})", made.replaced));
    }
    if added {
        msg.push_str(&format!("; added the layer {HITBOX_LAYER} to Project Settings > Physics"));
    }
    Ok(msg)
}

/// While playing: the ragdoll's state and on / off.
fn play_controls(ui: &mut egui::Ui, world: &mut World, e: Entity, has_ragdoll: bool) {
    if !has_ragdoll {
        ui.weak("No ragdoll (Create Ragdoll in Edit mode).");
        return;
    }
    let state = world.get::<RagdollState>(e).copied();
    ui.horizontal_wrapped(|ui| {
        ui.label(match state {
            Some(RagdollState::Ragdoll) => "Ragdoll: on",
            Some(RagdollState::Animated) => "Ragdoll: animated",
            None => "Ragdoll: starting",
        });
        if ui.button("Ragdoll on").clicked() {
            world.write_message(RagdollRequest { entity: e, command: RagdollCommand::Enable { impulse: Vec3::ZERO, point: None } });
        }
        if ui.button("Ragdoll off").clicked() {
            world.write_message(RagdollRequest { entity: e, command: RagdollCommand::Disable });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_choices_take_names_and_objects() {
        let params = Some(json!({ "bones": ["Head", { "bone": "Spine", "name": "torso", "multiplier": 1.5 }] }));
        let c = bone_choices(&params).unwrap().unwrap();
        assert_eq!(c[0], BoneChoice { bone: "Head".into(), ..default() });
        assert_eq!(c[1], BoneChoice { bone: "Spine".into(), name: Some("torso".into()), damage_multiplier: Some(1.5) });
        assert!(bone_choices(&None).unwrap().is_none());
        assert!(bone_choices(&Some(json!({ "bones": [3] }))).is_err());
        assert!(bone_choices(&Some(json!({ "bones": [{ "name": "head" }] }))).unwrap_err().contains("needs 'bone'"));
    }

    #[test]
    fn joints_and_states_as_json() {
        assert_eq!(joint_json(&RagdollJoint::Hinge { max_bend: 140.0 })["kind"], "hinge");
        assert_eq!(joint_json(&RagdollJoint::Ball { swing: 70.0, twist: 35.0 })["swing"], 70.0);
        assert_eq!(state_name(Some(RagdollState::Ragdoll)), json!("Ragdoll"));
        assert_eq!(state_name(None), Value::Null);
    }
}
