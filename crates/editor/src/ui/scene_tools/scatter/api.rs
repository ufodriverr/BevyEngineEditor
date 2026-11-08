//! The Scatter brush for an LLM: `editor.scatter` (one stroke at a point or
//! along points), `editor.scatter_erase` and `editor.scatter_settings` (the
//! Scatter Brush window's state). Specs in `editor_api_spec`.

use bevy::prelude::*;
use editor_runtime::SimulationState;
use serde_json::{Value, json};

use super::brush::{
    self, Amount, EraseFilter, PaletteEntry, PaletteItem, ParentChoice, Placed, Projection, RayRule, ScatterSettings, SurfaceFilter,
};
use crate::remote::{entity_ref_json, json_vec3, p, p_bool, p_f32, resolve_entity, vec3_json};
use crate::state::EditorState;

fn must_edit(world: &World) -> Result<(), String> {
    if !world.resource::<EditorState>().mode.is_standalone() {
        return Err("the scatter brush edits the scene of an open project (not an attached game)".into());
    }
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("stop Play first: the scatter brush edits the scene".into());
    }
    Ok(())
}

fn num(v: &Value, key: &str) -> Result<f32, String> {
    v.as_f64().map(|x| x as f32).ok_or_else(|| format!("'{key}' must be a number, got {v}"))
}

/// The settings as JSON (the same keys [`apply_settings_json`] reads).
pub fn settings_json(world: &World, s: &ScatterSettings) -> Value {
    let palette: Vec<Value> = s
        .palette
        .iter()
        .map(|e| {
            let mut o = match &e.item {
                PaletteItem::Prefab(p) | PaletteItem::Model(p) => json!({ "path": p }),
                PaletteItem::Primitive(p) => json!({ "primitive": p.kind_name().to_ascii_lowercase() }),
            };
            o["weight"] = json!(e.weight);
            o["enabled"] = json!(e.enabled);
            o
        })
        .collect();
    let surface = match &s.surface {
        SurfaceFilter::AnyMesh => json!("any"),
        SurfaceFilter::Selected => json!("selected"),
        SurfaceFilter::Objects(list) => json!({ "objects": list.iter().map(|e| entity_ref_json(world, *e)).collect::<Vec<_>>() }),
        SurfaceFilter::Layers(layers) => json!({ "layers": layers }),
    };
    let (group, parent) = match &s.parent {
        ParentChoice::AutoGroup => (json!("auto"), Value::Null),
        ParentChoice::Group(name) => (json!(name), Value::Null),
        ParentChoice::SceneRoot => (json!("none"), Value::Null),
        ParentChoice::Object(e) if world.get_entity(*e).is_ok() => (Value::Null, entity_ref_json(world, *e)),
        ParentChoice::Object(_) => (Value::Null, json!("(deleted)")),
    };
    let r = &s.rules;
    json!({
        "palette": palette,
        "radius": s.radius,
        "density": s.density,
        "min_spacing": s.min_spacing,
        "jitter": s.jitter,
        "projection": s.projection.name(),
        "scale": r.scale,
        "rotate_y": if r.rotate_y { json!(r.rotate_y_range) } else { json!(false) },
        "tilt": r.tilt,
        "align_to_normal": r.align_to_normal,
        "offset": r.offset,
        "slope_limit": r.slope_limit,
        "surface": surface,
        "on_scattered": s.on_scattered,
        "erase": match s.erase { EraseFilter::Palette => "palette", EraseFilter::AnyScattered => "any" },
        "group": group,
        "parent": parent,
        "auto_group_name": s.auto_group_name(),
        "seed": s.seed,
    })
}

/// Change `s` by the keys present in `v` (others stay).
pub fn apply_settings_json(world: &mut World, s: &mut ScatterSettings, v: &Value) -> Result<(), String> {
    let get = |k: &str| v.get(k).filter(|x| !x.is_null());
    if let Some(list) = get("palette") {
        let list = list.as_array().ok_or("'palette' must be a list of {path | primitive, weight}")?;
        let mut palette = Vec::new();
        for item in list {
            let entry = if let Some(path) = item.get("path").and_then(|x| x.as_str()) {
                PaletteItem::from_asset(path).ok_or_else(|| format!("palette path '{path}' is not a prefab (.scn.ron) or a model (.glb, .gltf, .fbx)"))?
            } else if let Some(name) = item.get("primitive").and_then(|x| x.as_str()).or_else(|| item.as_str()) {
                match PaletteItem::from_primitive_name(name) {
                    Some(p) => p,
                    None => PaletteItem::from_asset(name).ok_or_else(|| format!("'{name}' is not a primitive (cube, sphere, cylinder, capsule, cone, torus) or a prefab / model path"))?,
                }
            } else {
                return Err(format!("palette entry {item} needs 'path' (a prefab or model) or 'primitive' (cube, sphere ...)"));
            };
            let weight = match item.get("weight") {
                Some(w) if !w.is_null() => num(w, "weight")?.max(0.0),
                _ => 1.0,
            };
            let enabled = item.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true);
            palette.push(PaletteEntry { item: entry, weight, enabled });
        }
        s.palette = palette;
    }
    if let Some(x) = get("radius") {
        s.radius = num(x, "radius")?.clamp(0.05, 500.0);
    }
    if let Some(x) = get("density") {
        s.density = num(x, "density")?.clamp(0.0, 100.0);
    }
    if let Some(x) = get("min_spacing") {
        s.min_spacing = num(x, "min_spacing")?.max(0.0);
    }
    if let Some(x) = get("jitter") {
        s.jitter = num(x, "jitter")?.clamp(0.0, 1.0);
    }
    if let Some(x) = get("projection") {
        let name = x.as_str().unwrap_or_default();
        s.projection = Projection::parse(name).ok_or_else(|| format!("projection must be normal, down or view, got {x}"))?;
    }
    if let Some(x) = get("scale") {
        s.rules.scale = match x.as_array() {
            Some(a) if a.len() == 2 => [num(&a[0], "scale")?, num(&a[1], "scale")?],
            _ => {
                let k = num(x, "scale")?;
                [k, k]
            }
        };
        if s.rules.scale.iter().any(|k| *k <= 0.0) {
            return Err("scale must be above 0".into());
        }
    }
    if let Some(x) = get("rotate_y") {
        match x.as_bool() {
            Some(on) => {
                s.rules.rotate_y = on;
                if on {
                    s.rules.rotate_y_range = 360.0;
                }
            }
            None => {
                s.rules.rotate_y_range = num(x, "rotate_y")?.clamp(0.0, 360.0);
                s.rules.rotate_y = s.rules.rotate_y_range > 0.0;
            }
        }
    }
    if let Some(x) = get("tilt") {
        s.rules.tilt = num(x, "tilt")?.clamp(0.0, 180.0);
    }
    if let Some(x) = get("align_to_normal") {
        s.rules.align_to_normal = match x.as_bool() {
            Some(on) => f32::from(u8::from(on)),
            None => num(x, "align_to_normal")?.clamp(0.0, 1.0),
        };
    }
    if let Some(x) = get("offset") {
        s.rules.offset = num(x, "offset")?;
    }
    if let Some(x) = get("slope_limit") {
        s.rules.slope_limit = num(x, "slope_limit")?.clamp(0.0, 180.0);
    }
    if let Some(x) = get("surface") {
        s.surface = match (x.as_str(), x.get("layers"), x.get("objects")) {
            (Some("any"), _, _) => SurfaceFilter::AnyMesh,
            (Some("selected"), _, _) => SurfaceFilter::Selected,
            (_, Some(layers), _) => {
                let layers: Vec<String> =
                    layers.as_array().ok_or("surface.layers must be a list of layer names")?.iter().filter_map(|l| l.as_str().map(String::from)).collect();
                SurfaceFilter::Layers(layers)
            }
            (_, _, Some(objects)) => {
                let list = objects.as_array().ok_or("surface.objects must be a list of entities")?.clone();
                SurfaceFilter::Objects(list.iter().map(|o| resolve_entity(world, o)).collect::<Result<_, _>>()?)
            }
            _ => return Err(format!("surface must be 'any', 'selected', {{\"layers\": [..]}} or {{\"objects\": [..]}}, got {x}")),
        };
    }
    if let Some(x) = get("on_scattered") {
        s.on_scattered = x.as_bool().ok_or("on_scattered must be true or false")?;
    }
    if let Some(x) = get("erase") {
        s.erase = match x.as_str() {
            Some("palette") => EraseFilter::Palette,
            Some("any") => EraseFilter::AnyScattered,
            _ => return Err(format!("erase must be 'palette' or 'any', got {x}")),
        };
    }
    if let Some(x) = get("group") {
        let name = x.as_str().ok_or("group must be 'auto', 'none' or a group object's name")?.trim();
        s.parent = match name {
            "" | "auto" => ParentChoice::AutoGroup,
            "none" => ParentChoice::SceneRoot,
            other => ParentChoice::Group(other.to_string()),
        };
    }
    if let Some(x) = get("parent") {
        s.parent = ParentChoice::Object(resolve_entity(world, &x.clone())?);
    }
    if let Some(x) = get("seed") {
        s.seed = x.as_u64().ok_or("seed must be a whole number 0 or above")?;
    }
    Ok(())
}

fn placed_json(world: &World, p: &Placed) -> Value {
    let (y, x, z) = p.transform.rotation.to_euler(EulerRot::YXZ);
    let mut o = json!({
        "name": p.label,
        "position": vec3_json(p.transform.translation),
        "rotation": vec3_json(Vec3::new(x, y, z) * (180.0 / std::f32::consts::PI)),
        "scale": (p.transform.scale.x as f64 * 10000.0).round() / 10000.0,
        "surface": entity_ref_json(world, p.surface),
    });
    if let Some(e) = p.entity {
        o["id"] = json!(e.to_bits());
    }
    o
}

pub fn m_scatter(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    must_edit(world)?;
    let v = params.clone().unwrap_or_else(|| json!({}));
    if p(&params, "palette").is_none() {
        return Err("missing 'palette': e.g. [{\"path\": \"prefabs/Rock.scn.ron\", \"weight\": 2}, {\"primitive\": \"sphere\"}]".into());
    }
    let mut s = ScatterSettings::default();
    apply_settings_json(world, &mut s, &v)?;
    let centers: Vec<Vec3> = match (p(&params, "points"), p(&params, "center")) {
        (Some(points), _) => {
            let list = points.as_array().ok_or("'points' must be a list of [x, y, z]")?;
            list.iter().map(json_vec3).collect::<Result<_, _>>()?
        }
        (None, Some(c)) => vec![json_vec3(c)?],
        (None, None) => return Err("missing 'center' ([x, y, z]) or 'points' (a list of them)".into()),
    };
    let amount = match p(&params, "count") {
        Some(n) => Amount::Count(n.as_u64().ok_or("count must be a whole number")? as usize),
        None => Amount::Density(s.density),
    };
    let ray_height = p_f32(&params, "ray_height").unwrap_or(s.radius + 1.0).max(0.0);
    let dry_run = p_bool(&params, "dry_run").unwrap_or(false);
    let mut ctx = brush::new_context(world, &s, s.seed, true)?;
    let rule = RayRule::Along { normal: Vec3::Y, lift: ray_height };
    let mut placed = Vec::new();
    for c in centers {
        placed.extend(brush::paint_dab(world, &s, &mut ctx, c, Vec3::Y, rule, amount, dry_run));
    }
    let objects: Vec<Value> = placed.iter().map(|p| placed_json(world, p)).collect();
    let group = ctx.group().filter(|g| world.get_entity(*g).is_ok()).map(|g| entity_ref_json(world, g));
    Ok(json!({
        "count": placed.len(),
        "objects": objects,
        "group": group,
        "rejected": {
            "no_surface": ctx.rejected.no_surface,
            "too_steep": ctx.rejected.too_steep,
            "too_close": ctx.rejected.too_close,
        },
        "seed": s.seed,
        "dry_run": dry_run,
    }))
}

pub fn m_scatter_erase(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    must_edit(world)?;
    let center = json_vec3(p(&params, "center").ok_or("missing 'center' ([x, y, z])")?)?;
    let radius = p_f32(&params, "radius").ok_or("missing 'radius' (meters)")?.max(0.0);
    let group = match p(&params, "group") {
        Some(g) => Some(resolve_entity(world, &g.clone())?),
        None => None,
    };
    let s = ScatterSettings { radius: radius.max(0.05), ..default() };
    let mut ctx = brush::new_context(world, &s, 0, false)?;
    let erased = brush::erase_at(world, &mut ctx, center, radius, EraseFilter::AnyScattered, group);
    Ok(json!({
        "erased": erased.len(),
        "objects": erased.iter().map(|(e, name)| json!({ "id": e.to_bits(), "name": name })).collect::<Vec<_>>(),
    }))
}

pub fn m_scatter_settings(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    if let Some(set) = p(&params, "set") {
        let set = set.clone();
        let mut s = brush::brush(world).settings.clone();
        apply_settings_json(world, &mut s, &set)?;
        let mut b = brush::brush(world);
        b.settings = s;
        b.outline = None;
    }
    if let Some(on) = p_bool(&params, "paint") {
        let mut ui = world.get_resource_mut::<crate::ui::EditorUiState>().ok_or("the editor UI is not running")?;
        ui.scene_tool = if on { crate::ui::scene_tools::SceneTool::Scatter } else { crate::ui::scene_tools::SceneTool::None };
        if on {
            ui.open_tab(crate::ui::EditorTab::ScatterBrush);
        }
    }
    let painting = world
        .get_resource::<crate::ui::EditorUiState>()
        .is_some_and(|ui| ui.scene_tool == crate::ui::scene_tools::SceneTool::Scatter);
    let settings = brush::brush(world).settings.clone();
    let last = brush::brush(world).last_result.clone();
    Ok(json!({
        "settings": settings_json(world, &settings),
        "painting": painting,
        "last_stroke": last,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_runtime::MeshPrimitive;

    #[test]
    fn settings_round_trip_through_json() {
        let mut world = World::new();
        let s = ScatterSettings {
            palette: vec![
                PaletteEntry { item: PaletteItem::Prefab("prefabs/Rock.scn.ron".into()), weight: 2.0, enabled: true },
                PaletteEntry { item: PaletteItem::Model("models/tree.glb".into()), weight: 0.5, enabled: false },
                PaletteEntry { item: PaletteItem::Primitive(MeshPrimitive::Sphere { radius: 0.5 }), weight: 1.0, enabled: true },
            ],
            radius: 4.5,
            projection: Projection::Down,
            rules: super::super::math::ObjectRules { rotate_y_range: 90.0, tilt: 12.0, ..Default::default() },
            surface: SurfaceFilter::Layers(vec!["Ground".into()]),
            erase: EraseFilter::AnyScattered,
            parent: ParentChoice::Group("Rocks".into()),
            seed: 77,
            ..Default::default()
        };
        let v = settings_json(&world, &s);
        let mut back = ScatterSettings::default();
        apply_settings_json(&mut world, &mut back, &v).unwrap();
        assert_eq!(back, s);
        // The scene root and the auto group by name.
        for (group, parent) in [("none", ParentChoice::SceneRoot), ("auto", ParentChoice::AutoGroup)] {
            apply_settings_json(&mut world, &mut back, &json!({ "group": group })).unwrap();
            assert_eq!(back.parent, parent);
        }
    }

    #[test]
    fn bad_settings_are_refused() {
        let mut world = World::new();
        let mut s = ScatterSettings::default();
        assert!(apply_settings_json(&mut world, &mut s, &json!({ "palette": [{ "path": "textures/grass.png" }] })).is_err());
        assert!(apply_settings_json(&mut world, &mut s, &json!({ "palette": [{ "primitive": "teapot" }] })).is_err());
        assert!(apply_settings_json(&mut world, &mut s, &json!({ "scale": [0.0, 1.0] })).is_err());
        assert!(apply_settings_json(&mut world, &mut s, &json!({ "projection": "sideways" })).is_err());
        assert!(apply_settings_json(&mut world, &mut s, &json!({ "radius": "big" })).is_err());
        // Shorthands: a number scale, rotate_y as a range, align as a bool, a primitive as a bare string.
        let short = json!({ "scale": 2, "rotate_y": 45, "align_to_normal": true, "palette": ["cube"] });
        apply_settings_json(&mut world, &mut s, &short).unwrap();
        assert_eq!(s.rules.scale, [2.0, 2.0]);
        assert!(s.rules.rotate_y && s.rules.rotate_y_range == 45.0);
        assert_eq!(s.rules.align_to_normal, 1.0);
        assert_eq!(s.palette[0].item, PaletteItem::Primitive(MeshPrimitive::Cube { size: Vec3::ONE }));
        apply_settings_json(&mut world, &mut s, &json!({ "rotate_y": false })).unwrap();
        assert!(!s.rules.rotate_y);
    }

    #[test]
    fn palette_items_from_files() {
        assert_eq!(PaletteItem::from_asset("prefabs/Rock A.scn.ron"), Some(PaletteItem::Prefab("prefabs/Rock A.scn.ron".into())));
        assert_eq!(PaletteItem::from_asset("models\\Tree.FBX"), Some(PaletteItem::Model("models/Tree.FBX".into())));
        assert_eq!(PaletteItem::from_asset("textures/a.png"), None);
        assert_eq!(PaletteItem::Prefab("prefabs/Rock A.scn.ron".into()).label(), "Rock A");
        assert_eq!(PaletteItem::Model("models/tree.glb".into()).label(), "tree");
        assert_eq!(PaletteItem::Primitive(MeshPrimitive::Cone { radius: 0.5, height: 1.0 }).key(), "Cone");
        assert_eq!(brush::primitive_lift(&MeshPrimitive::Cube { size: Vec3::new(1.0, 3.0, 1.0) }), 1.5);
        assert_eq!(brush::primitive_lift(&MeshPrimitive::Capsule { radius: 0.5, length: 1.0 }), 1.0);
        let mut s = ScatterSettings::default();
        assert_eq!(s.auto_group_name(), "Scatter");
        s.add(PaletteItem::Prefab("prefabs/Rock.scn.ron".into()));
        s.add(PaletteItem::Prefab("prefabs/Rock.scn.ron".into()));
        assert_eq!(s.palette.len(), 1, "adding it again does not duplicate it");
        assert_eq!(s.auto_group_name(), "Scatter: Rock");
    }
}
