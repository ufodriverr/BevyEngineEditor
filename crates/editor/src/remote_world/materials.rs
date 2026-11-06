//! `editor.set_material` and `editor.edit_material_file`.

use super::*;

pub(super) fn material_spec_json(m: &MaterialSpec) -> Value {
    json!({
        "color": color_json(m.base_color),
        "metallic": round4(m.metallic),
        "roughness": round4(m.roughness),
        "emissive": color_json(m.emissive),
        "emissive_strength": round4(m.emissive_strength),
        "texture": m.texture,
        "unlit": m.unlit,
        "transparent": m.transparent,
        "double_sided": m.double_sided,
    })
}

/// The material properties a call wants changed (`editor.set_material`,
/// `editor.edit_material_file`); `None` = leave as is.
#[derive(Clone, Default)]
pub struct MaterialChanges {
    color: Option<Color>,
    emissive: Option<Color>,
    metallic: Option<f32>,
    roughness: Option<f32>,
    strength: Option<f32>,
    texture: Option<String>,
    unlit: Option<bool>,
    transparent: Option<bool>,
    double_sided: Option<bool>,
}

impl MaterialChanges {
    pub fn from_params(params: &Option<Value>) -> Result<Self, String> {
        let mut c = Self {
            color: p(params, "color").map(json_color).transpose()?,
            emissive: p(params, "emissive").map(json_color).transpose()?,
            metallic: p_f32(params, "metallic"),
            roughness: p_f32(params, "roughness"),
            strength: p_f32(params, "emissive_strength"),
            texture: params
                .as_ref()
                .and_then(|v| v.get("texture"))
                .map(|v| v.as_str().unwrap_or("").trim().replace('\\', "/")),
            unlit: p_bool(params, "unlit"),
            transparent: p_bool(params, "transparent"),
            double_sided: p_bool(params, "double_sided"),
        };
        if c.color.is_none()
            && c.emissive.is_none()
            && c.metallic.is_none()
            && c.roughness.is_none()
            && c.strength.is_none()
            && c.texture.is_none()
            && c.unlit.is_none()
            && c.transparent.is_none()
            && c.double_sided.is_none()
        {
            return Err("nothing to change: pass color, metallic, roughness, emissive, emissive_strength, texture, unlit, transparent or double_sided".into());
        }
        // A see-through color turns blending on unless said otherwise.
        if c.transparent.is_none() && c.color.is_some_and(|c| c.alpha() < 1.0) {
            c.transparent = Some(true);
        }
        Ok(c)
    }

    pub fn apply(&self, spec: &mut MaterialSpec, warnings: &mut Vec<String>) {
        if let Some(c) = self.color {
            spec.base_color = c;
        }
        if let Some(v) = self.metallic {
            spec.metallic = v.clamp(0.0, 1.0);
        }
        if let Some(v) = self.roughness {
            spec.roughness = v.clamp(0.0, 1.0);
        }
        if let Some(c) = self.emissive {
            spec.emissive = c;
        }
        if let Some(v) = self.strength {
            spec.emissive_strength = v.max(0.0);
        }
        if let Some(t) = &self.texture {
            spec.texture = t.clone();
        }
        if let Some(v) = self.unlit {
            spec.unlit = v;
        }
        if let Some(v) = self.transparent {
            spec.transparent = v;
        }
        if let Some(v) = self.double_sided {
            spec.double_sided = v;
        }
        let em = spec.emissive.to_linear();
        if self.strength.is_some() && self.emissive.is_none() && em.red + em.green + em.blue == 0.0 {
            warnings.push("emissive is black, so emissive_strength has no effect; also pass 'emissive'".into());
        }
    }
}

/// `editor.edit_material_file`: change a shared `.material.ron` (every object
/// using it updates); written at once, one undo step.
pub fn m_edit_material_file(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = p_str(&params, "path").ok_or("'path' is required (a .material.ron under assets/)")?.trim().replace('\\', "/");
    if !editor_runtime::material_asset::is_material_file(&rel) {
        return Err(format!("'{rel}' is not a material file (*.material.ron)"));
    }
    let root = crate::project_ops::assets_dir(world)?;
    if !root.join(&rel).exists() {
        return Err(format!("'{rel}' was not found under assets/ (see editor.list_assets)"));
    }
    let changes = MaterialChanges::from_params(&params)?;
    let mut spec = match crate::material_ops::current(world, &rel) {
        Some(s) => s,
        // Not loaded by the asset server yet: read the file itself.
        None => {
            let text = std::fs::read_to_string(root.join(&rel)).map_err(|e| e.to_string())?;
            editor_runtime::material_asset::material_from_ron(&text)?
        }
    };
    let mut warnings = Vec::new();
    changes.apply(&mut spec, &mut warnings);
    crate::material_ops::edit(world, &rel, spec.clone());
    crate::material_ops::flush_now(world);
    let users = crate::material_ops::users(world, &rel).len();
    let mut out = json!({ "path": rel, "material": material_spec_json(&spec), "objects_using_it": users });
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    Ok(out)
}

pub fn m_set_material(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    // Use a shared material file (every object using it changes when the file does).
    if let Some(asset) = p_str(&params, "asset").map(|a| a.trim().replace('\\', "/")).filter(|a| !a.is_empty()) {
        if !editor_runtime::material_asset::is_material_file(&asset) {
            return Err(format!("'{asset}' is not a material file (*.material.ron)"));
        }
        if let Ok(root) = crate::project_ops::assets_dir(world)
            && !root.join(&asset).exists()
        {
            return Err(format!("'{asset}' was not found under assets/ (see editor.list_assets)"));
        }
        if crate::material_ops::assign_material(world, &[e], &asset) == 0 {
            return Err(format!("{} uses a custom shader (ShaderMaterial); remove it first", ops::entity_label(world, e)));
        }
        let users = crate::material_ops::users(world, &asset).len();
        return Ok(json!({ "entity": entity_ref_json(world, e), "material_asset": asset, "objects_using_it": users,
                          "hint": "edit the .material.ron file to change every object that uses it" }));
    }
    let changes = MaterialChanges::from_params(&params)?;
    let MaterialChanges { color, emissive, metallic, roughness, strength, texture, unlit, transparent, double_sided } =
        changes.clone();
    let label = ops::entity_label(world, e);
    if world.get::<UsesCustomMaterial>(e).is_some() {
        return Err(format!(
            "{label} uses a custom material (UsesCustomMaterial); edit that material's component with editor.set_component instead"
        ));
    }
    let mut warnings = Vec::new();
    if let Some(tex) = texture.as_ref().filter(|t| !t.is_empty())
        && let Ok(assets) = crate::project_ops::assets_dir(world)
        && !assets.join(tex).exists()
    {
        warnings.push(format!("texture '{tex}' was not found under assets/ (see editor.list_assets)"));
    }

    // Uses a shared material file: give it its own copy first, so only this object changes.
    if let Some(shared) = world.get::<editor_runtime::SharedMaterial>(e).map(|m| m.path.clone()) {
        let spec = crate::material_ops::current(world, &shared).unwrap_or_default();
        world.entity_mut(e).remove::<editor_runtime::SharedMaterial>().insert(spec);
        warnings.push(format!(
            "detached from the shared material '{shared}' (this object now has its own copy); to change every object using it, edit that file"
        ));
    }

    // Scene objects: edit the saved MaterialSpec (the runtime rebuilds the StandardMaterial).
    if world.get::<MaterialSpec>(e).is_some() || world.get::<MeshPrimitive>(e).is_some() {
        let mut spec = world.get::<MaterialSpec>(e).cloned().unwrap_or_default();
        changes.apply(&mut spec, &mut warnings);
        world.entity_mut(e).insert(spec.clone());
        let mut out = json!({ "entity": entity_ref_json(world, e), "material": material_spec_json(&spec), "saved_in_scene": true });
        if !warnings.is_empty() {
            out["warnings"] = json!(warnings);
        }
        return Ok(out);
    }

    // Other meshes (inside glTF models, or game entities when attached): edit the StandardMaterial asset.
    let Some(handle) = world.get::<MeshMaterial3d<StandardMaterial>>(e).map(|m| m.0.clone()) else {
        let hint = if world.get::<GltfModel>(e).is_some() {
            "it is a model root; its meshes are child entities: list them with editor.scene_tree all=true (or editor.entity) and edit those"
        } else {
            "it has no mesh. Spawn a mesh kind (cube, sphere, ...) or add a MeshPrimitive component"
        };
        return Err(format!("{label} has no StandardMaterial: {hint}"));
    };
    let shared = {
        let mut q = world.query::<&MeshMaterial3d<StandardMaterial>>();
        q.iter(world).filter(|m| m.0.id() == handle.id()).count() > 1
    };
    let mut mat = world
        .resource::<Assets<StandardMaterial>>()
        .get(&handle)
        .cloned()
        .ok_or("the material is not loaded yet; try again in a moment")?;
    if let Some(c) = color {
        mat.base_color = c;
    }
    if let Some(v) = metallic {
        mat.metallic = v.clamp(0.0, 1.0);
    }
    if let Some(v) = roughness {
        mat.perceptual_roughness = v.clamp(0.0, 1.0);
    }
    match (emissive, strength) {
        (Some(c), s) => mat.emissive = c.to_linear() * s.unwrap_or(1.0),
        (None, Some(s)) => mat.emissive = mat.emissive * s,
        _ => {}
    }
    if let Some(t) = &texture {
        mat.base_color_texture =
            if t.is_empty() { None } else { Some(world.resource::<AssetServer>().load(t.clone())) };
    }
    if let Some(v) = unlit {
        mat.unlit = v;
    }
    if let Some(v) = transparent {
        mat.alpha_mode = if v { AlphaMode::Blend } else { AlphaMode::Opaque };
    }
    if let Some(v) = double_sided {
        mat.double_sided = v;
        mat.cull_mode = if v { None } else { Some(bevy::render::render_resource::Face::Back) };
    }
    let summary = json!({
        "color": color_json(mat.base_color),
        "metallic": round4(mat.metallic),
        "roughness": round4(mat.perceptual_roughness),
        "unlit": mat.unlit,
        "transparent": !matches!(mat.alpha_mode, AlphaMode::Opaque),
        "double_sided": mat.double_sided,
    });
    if shared {
        let new_handle = world.resource_mut::<Assets<StandardMaterial>>().add(mat);
        world.entity_mut(e).insert(MeshMaterial3d(new_handle));
    } else if let Some(mut target) = world.resource_mut::<Assets<StandardMaterial>>().get_mut(&handle) {
        *target = mat;
    }
    warnings.push(format!(
        "{label} has no MaterialSpec, so this change is runtime-only and is not saved with the scene"
    ));
    Ok(json!({
        "entity": entity_ref_json(world, e),
        "material": summary,
        "copied_shared_material": shared,
        "saved_in_scene": false,
        "warnings": warnings,
    }))
}
