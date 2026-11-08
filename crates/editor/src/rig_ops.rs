//! Models' rig settings in the editor (Unity's Rig tab: Animation Type,
//! Root node, Avatar) and their API: `editor.model_rig`,
//! `editor.set_model_rig`, `editor.retarget_check`. The settings and the
//! retargeting itself live in `editor_runtime::retarget`, which the built
//! game uses too; this module reads and writes `<model>.rig.ron` for the
//! Inspector and the API.

use std::collections::{BTreeMap, HashMap};

use bevy::prelude::*;
use editor_runtime::retarget::{self, AnimationType, AvatarSource, HumanBone, RetargetWait, RigSettings, Skeleton};
use serde_json::{Value, json};

use crate::state::set_status;

/// The Rig tab's edits not applied yet, per model (path as the user sees it).
#[derive(Resource, Default)]
pub struct RigDrafts(pub HashMap<String, RigDraft>);

#[derive(Clone, Debug)]
pub struct RigDraft {
    /// What `<model>.rig.ron` holds.
    pub saved: RigSettings,
    /// What the tab shows; Apply saves it, Revert drops it.
    pub edit: RigSettings,
    /// The Configure… view (the human bone list) is open.
    pub configure: bool,
}

/// A model path as the user sees it: a generated FBX GLB means its FBX.
pub fn source_path(world: &World, model: &str) -> String {
    let assets = crate::project_ops::assets_dir(world).ok();
    retarget::model_source(assets.as_deref(), model)
}

/// The saved rig settings of a model (defaults when it has none).
pub fn read(world: &World, model: &str) -> Result<RigSettings, String> {
    let assets = crate::project_ops::assets_dir(world)?;
    retarget::read_rig(Some(&assets), &source_path(world, model))
}

/// Save a model's rig settings (Rig tab ▸ Apply) and retarget its clips
/// again from now on.
pub fn apply(world: &mut World, model: &str, settings: &RigSettings) -> Result<(), String> {
    let assets = crate::project_ops::assets_dir(world)?;
    let model = source_path(world, model);
    retarget::write_rig(&assets, &model, settings)?;
    retarget::invalidate_model(world, &model);
    set_status(world, format!("Applied the rig settings of {model}"));
    Ok(())
}

/// The bone map a model's avatar uses now: its own (or the auto-mapped one
/// when it has none), or the other model's it copies.
pub fn effective_avatar(world: &World, settings: &RigSettings, sk: &Skeleton) -> Result<BTreeMap<HumanBone, String>, String> {
    match &settings.avatar {
        AvatarSource::CreateFromThisModel if settings.human_bones.is_empty() => Ok(retarget::auto_avatar(sk)),
        AvatarSource::CreateFromThisModel => Ok(settings.human_bones.clone()),
        AvatarSource::CopyFromOther(other) => Ok(read(world, other)?.human_bones),
    }
}

fn param<'a>(params: &'a Option<Value>, key: &str) -> Result<&'a str, String> {
    params.as_ref().and_then(|p| p.get(key)).and_then(Value::as_str).ok_or_else(|| format!("missing '{key}'"))
}

fn wait_error(w: RetargetWait) -> String {
    match w {
        RetargetWait::Loading(m) => format!("still loading ({m}): call again in a moment"),
        RetargetWait::Failed(m) => m,
    }
}

fn describe(world: &mut World, model: &str) -> Result<Value, String> {
    let model = source_path(world, model);
    let settings = read(world, &model)?;
    let sk = retarget::model_skeleton(world, &model).map_err(wait_error)?;
    let avatar = effective_avatar(world, &settings, &sk).unwrap_or_default();
    let (nodes, missing) = retarget::resolve_avatar(&sk, &avatar);
    let clips = retarget::model_clip_names(world, &model).unwrap_or_default();
    Ok(json!({
        "path": model,
        "rig_file": retarget::rig_file_of(&model),
        "settings": serde_json::to_value(&settings).map_err(|e| e.to_string())?,
        "nodes": sk.nodes.iter().map(|n| n.name.clone()).collect::<Vec<_>>(),
        "clips": clips,
        "avatar": avatar.iter().map(|(b, n)| (format!("{b:?}"), json!(n))).collect::<serde_json::Map<_, _>>(),
        "avatar_mapped": nodes.len(),
        "missing_required": missing.iter().map(|b| format!("{b:?}")).collect::<Vec<_>>(),
        "human_bones": HumanBone::ALL.len(),
    }))
}

pub fn m_model_rig(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    describe(world, param(&params, "path")?)
}

pub fn m_set_model_rig(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let model = source_path(world, param(&params, "path")?);
    let p = params.as_ref().expect("checked by param");
    let mut settings = read(world, &model)?;
    if let Some(t) = p.get("animation_type").and_then(Value::as_str) {
        settings.animation_type = AnimationType::ALL
            .into_iter()
            .find(|a| a.label().eq_ignore_ascii_case(t))
            .ok_or_else(|| format!("animation_type is None, Generic or Humanoid, not '{t}'"))?;
    }
    if let Some(r) = p.get("root_node").and_then(Value::as_str) {
        settings.root_node = r.trim().to_string();
    }
    if let Some(a) = p.get("avatar_from").and_then(Value::as_str) {
        settings.avatar = if a.trim().is_empty() { AvatarSource::CreateFromThisModel } else { AvatarSource::CopyFromOther(a.trim().to_string()) };
    }
    if p.get("auto_map").and_then(Value::as_bool) == Some(true) {
        let sk = retarget::model_skeleton(world, &model).map_err(wait_error)?;
        settings.human_bones = retarget::auto_avatar(&sk);
    }
    if let Some(bones) = p.get("human_bones").and_then(Value::as_object) {
        for (key, node) in bones {
            let bone: HumanBone = serde_json::from_value(Value::String(key.clone()))
                .map_err(|_| format!("'{key}' is no human bone (Hips, Spine, LeftUpperArm, …)"))?;
            match node.as_str().map(str::trim) {
                Some(n) if !n.is_empty() => {
                    settings.human_bones.insert(bone, n.to_string());
                }
                _ => {
                    settings.human_bones.remove(&bone);
                }
            }
        }
    }
    apply(world, &model, &settings)?;
    // The Rig tab shows the file again, not an older draft.
    if let Some(mut drafts) = world.get_resource_mut::<RigDrafts>() {
        drafts.0.remove(&model);
    }
    describe(world, &model)
}

pub fn m_retarget_check(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let (source, clip) = (param(&params, "source")?, param(&params, "clip")?);
    let report = match params.as_ref().and_then(|p| p.get("entity")) {
        Some(e) => {
            let e = crate::remote::resolve_entity(world, e)?;
            retarget::retarget_onto_instance(world, source, clip, e).map(|r| r.report).map_err(wait_error)?
        }
        None => retarget::check(world, source, clip, param(&params, "target")?).map_err(wait_error)?,
    };
    Ok(json!({
        "mode": report.mode.label(),
        "matched_count": report.matched.len(),
        "unmatched_count": report.unmatched.len(),
        "matched": report.matched,
        "unmatched": report.unmatched,
        "reference": retarget::clip_ref(source, clip),
    }))
}
