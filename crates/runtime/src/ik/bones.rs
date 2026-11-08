//! Bones by their path inside a model object ("Armature/Hips/Spine/Neck/Head"),
//! named the way prefab overrides name a model's parts
//! (`prefab_overrides`): the path starts below the model's scene root, a
//! `/` in a name becomes `_`, a repeated name gets `#n` ("Bone#1") and an
//! unnamed part `#n` by its place among the unnamed. A path survives the
//! model respawning (scene load, Play / Stop), unlike an entity id.
//!
//! The model of an IK component is the nearest object at or above it that
//! shows a model (a `GltfModel`, or a glTF scene a game spawns).

use std::collections::HashMap;

use bevy::prelude::*;

use crate::components::{EditorOnly, GltfModel, is_instance_root};
use crate::prefab_overrides::{ModelNodeName, PrefabAttach, model_scene_root};

/// The model object an IK component on `e` works on: `e` itself or its
/// nearest ancestor that shows a model.
pub fn model_of(world: &World, e: Entity) -> Option<Entity> {
    let mut cur = Some(e);
    for _ in 0..256 {
        let c = cur?;
        if world.get::<GltfModel>(c).is_some() || world.get::<bevy::world_serialization::WorldAssetRoot>(c).is_some() {
            return Some(c);
        }
        cur = world.get::<ChildOf>(c).map(|p| p.parent());
    }
    None
}

/// Whether `ancestor` is `e` or above it.
pub fn is_ancestor_or_self(world: &World, ancestor: Entity, e: Entity) -> bool {
    let mut cur = Some(e);
    for _ in 0..256 {
        let Some(c) = cur else { return false };
        if c == ancestor {
            return true;
        }
        cur = world.get::<ChildOf>(c).map(|p| p.parent());
    }
    false
}

/// The children of `e` that are model parts, with their path names.
fn named_children(world: &World, e: Entity) -> Vec<(String, Entity)> {
    let Some(children) = world.get::<Children>(e) else { return Vec::new() };
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for c in children.iter() {
        if world.get::<EditorOnly>(c).is_some() || world.get::<Transform>(c).is_none() || world.get::<PrefabAttach>(c).is_some() {
            continue;
        }
        let base = world.get::<Name>(c).map(|n| n.as_str().replace('/', "_")).unwrap_or_default();
        let k = seen.entry(base.clone()).or_insert(0);
        let name = match (base.is_empty(), *k) {
            (true, k) => format!("#{k}"),
            (false, 0) => base,
            (false, k) => format!("{base}#{k}"),
        };
        *k += 1;
        out.push((name, c));
    }
    out
}

/// Every part of a spawned model with its path, depth first (empty while
/// the model has not spawned). Nested models and prefabs are not entered.
pub fn bone_paths(world: &World, model: Entity) -> Vec<(String, Entity)> {
    let Some(root) = model_scene_root(world, model) else { return Vec::new() };
    let mut out = Vec::new();
    let mut stack: Vec<(String, Entity)> = named_children(world, root).into_iter().rev().collect();
    while let Some((path, e)) = stack.pop() {
        if !is_instance_root(world, e) {
            for (name, c) in named_children(world, e).into_iter().rev() {
                stack.push((format!("{path}/{name}"), c));
            }
        }
        out.push((path, e));
    }
    out
}

/// The last part of a path ("Head" for "Armature/Hips/Spine/Neck/Head").
pub fn bone_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Find a bone: its exact path, else (a single name, for convenience) the
/// one part with that name or that name in the model file. The answer is
/// the entity and its full path.
pub fn find_bone(paths: &[(String, Entity)], world: &World, wanted: &str) -> Result<(String, Entity), String> {
    let wanted = wanted.trim().trim_matches('/');
    if wanted.is_empty() {
        return Err("no bone given".into());
    }
    if let Some((p, e)) = paths.iter().find(|(p, _)| p == wanted) {
        return Ok((p.clone(), *e));
    }
    let last = bone_name(wanted);
    let by_name: Vec<&(String, Entity)> = paths
        .iter()
        .filter(|(p, e)| {
            bone_name(p) == last || world.get::<ModelNodeName>(*e).is_some_and(|n| n.0 == last)
        })
        .filter(|(p, _)| !wanted.contains('/') || p.ends_with(wanted))
        .collect();
    match by_name.as_slice() {
        [one] => Ok((one.0.clone(), one.1)),
        [] => Err(format!("the model has no bone '{wanted}'")),
        many => Err(format!(
            "'{wanted}' matches {} bones ({}); give the full path",
            many.len(),
            many.iter().take(4).map(|(p, _)| p.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// The path of `bone` in the model (None if it is not one of its parts).
pub fn path_of(paths: &[(String, Entity)], bone: Entity) -> Option<String> {
    paths.iter().find(|(_, e)| *e == bone).map(|(p, _)| p.clone())
}

/// The parent path of a bone path, `levels` up ("" past the top).
pub fn ancestor_path(path: &str, levels: usize) -> Option<String> {
    let mut parts: Vec<&str> = path.split('/').collect();
    if levels >= parts.len() {
        return None;
    }
    parts.truncate(parts.len() - levels);
    Some(parts.join("/"))
}

/// The bones from `root` down to `tip` (both included), or why not.
pub fn chain_between(world: &World, root: Entity, tip: Entity) -> Result<Vec<Entity>, String> {
    let mut chain = vec![tip];
    let mut cur = tip;
    for _ in 0..256 {
        if cur == root {
            chain.reverse();
            return Ok(chain);
        }
        let Some(parent) = world.get::<ChildOf>(cur).map(|c| c.parent()) else { break };
        chain.push(parent);
        cur = parent;
    }
    Err("the root bone is not above the tip bone".into())
}

/// How many levels below the model's scene root a path is.
fn depth(path: &str) -> usize {
    path.matches('/').count()
}

/// Leg ends a foot-placement setup can start from: bones named like a foot
/// (foot, paw, hoof, ankle), the topmost of each leg (a wolf's back leg
/// has BackFoot above BackPaw: BackFoot), with at least two bones above
/// them in the model (thigh and knee). Sorted by path.
pub fn detect_feet(paths: &[(String, Entity)]) -> Vec<String> {
    let is_foot = |p: &str| {
        let n = bone_name(p).to_ascii_lowercase();
        ["foot", "paw", "hoof", "ankle"].iter().any(|k| n.contains(k)) && !n.contains("toe") && !n.ends_with("_end") && !n.ends_with("end")
    };
    let feet: Vec<&String> = paths.iter().map(|(p, _)| p).filter(|p| is_foot(p.as_str()) && depth(p.as_str()) >= 2).collect();
    let mut out: Vec<String> = feet
        .iter()
        .filter(|p| !feet.iter().any(|q| q != *p && p.starts_with(&format!("{q}/"))))
        .map(|p| (*p).clone())
        .collect();
    out.sort();
    out
}

/// The deepest bone above every one of `paths` (the pelvis / hips of a set
/// of legs): their longest common path prefix, minus the legs themselves.
pub fn common_parent(paths: &[String]) -> Option<String> {
    let first: Vec<&str> = paths.first()?.split('/').collect();
    let mut keep = first.len();
    for p in &paths[1..] {
        let parts: Vec<&str> = p.split('/').collect();
        keep = keep.min(first.iter().zip(&parts).take_while(|(a, b)| a == b).count());
    }
    if paths.len() == 1 {
        // One leg: its thigh's parent.
        keep = first.len().saturating_sub(1);
    }
    (keep > 0).then(|| first[..keep].join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefab_overrides::ModelSceneRoot;

    /// A model object with a spawned scene: Scene0 / Armature / Hips with two
    /// legs (Thigh, Knee, Foot, Toe) and a spine; two parts named "Bone".
    fn model() -> (World, Entity, HashMap<&'static str, Entity>) {
        let mut world = World::new();
        let model = world.spawn((GltfModel { path: "models/goblin.glb".into(), scene: 0 }, Transform::default())).id();
        let scene = world.spawn((Name::new("Scene0"), ModelSceneRoot, Transform::default(), ChildOf(model))).id();
        let mut named = HashMap::new();
        let mut add = |world: &mut World, name: &'static str, parent: Entity| {
            let e = world.spawn((Name::new(name), ModelNodeName(name.into()), Transform::default(), ChildOf(parent))).id();
            named.insert(name, e);
            e
        };
        let arm = add(&mut world, "Armature", scene);
        let hips = add(&mut world, "Hips", arm);
        for side in ["L", "R"] {
            let thigh = world.spawn((Name::new(format!("Thigh.{side}")), Transform::default(), ChildOf(hips))).id();
            let knee = world.spawn((Name::new(format!("Knee.{side}")), Transform::default(), ChildOf(thigh))).id();
            let foot = world.spawn((Name::new(format!("Foot.{side}")), Transform::default(), ChildOf(knee))).id();
            world.spawn((Name::new(format!("Toe.{side}")), Transform::default(), ChildOf(foot)));
        }
        let spine = add(&mut world, "Spine", hips);
        add(&mut world, "Bone", spine);
        // The file has two nodes of that name.
        world.spawn((Name::new("Bone"), ModelNodeName("Bone".into()), Transform::default(), ChildOf(spine)));
        // Not a part: an editor helper.
        world.spawn((Name::new("Gizmo"), EditorOnly, Transform::default(), ChildOf(spine)));
        (world, model, named)
    }

    #[test]
    fn paths_name_parts_like_prefab_overrides() {
        let (world, model, named) = model();
        let paths = bone_paths(&world, model);
        let list: Vec<&str> = paths.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(list[0], "Armature");
        assert!(list.contains(&"Armature/Hips/Thigh.L/Knee.L/Foot.L/Toe.L"));
        assert!(list.contains(&"Armature/Hips/Spine/Bone") && list.contains(&"Armature/Hips/Spine/Bone#1"));
        assert!(!list.iter().any(|p| p.contains("Gizmo")), "editor helpers are not parts");
        assert_eq!(path_of(&paths, named["Spine"]).as_deref(), Some("Armature/Hips/Spine"));
        // Not spawned yet: no bones.
        let mut w = World::new();
        let m = w.spawn(GltfModel::default()).id();
        assert!(bone_paths(&w, m).is_empty());
    }

    #[test]
    fn bones_resolve_by_path_or_unique_name() {
        let (world, model, named) = model();
        let paths = bone_paths(&world, model);
        assert_eq!(find_bone(&paths, &world, "Armature/Hips/Spine").map(|(_, e)| e), Ok(named["Spine"]));
        let (path, _) = find_bone(&paths, &world, "Foot.L").unwrap();
        assert_eq!(path, "Armature/Hips/Thigh.L/Knee.L/Foot.L", "a name gives the full path");
        assert!(find_bone(&paths, &world, "Bone").unwrap_err().contains("matches 2"), "ambiguous");
        assert!(find_bone(&paths, &world, "Spine/Bone#1").is_ok(), "a path end disambiguates");
        assert!(find_bone(&paths, &world, "Tail").unwrap_err().contains("no bone 'Tail'"));
        // A renamed part (an override) still resolves by its name in the file.
        let mut world = world;
        world.entity_mut(named["Spine"]).insert(Name::new("Torso"));
        let paths = bone_paths(&world, model);
        assert_eq!(find_bone(&paths, &world, "Spine").map(|(p, _)| p), Ok("Armature/Hips/Torso".to_string()));
    }

    #[test]
    fn chains_auto_paths_and_model_lookup() {
        let (mut world, model, named) = model();
        let paths = bone_paths(&world, model);
        let (_, foot) = find_bone(&paths, &world, "Foot.R").unwrap();
        let (_, thigh) = find_bone(&paths, &world, "Thigh.R").unwrap();
        let chain = chain_between(&world, thigh, foot).unwrap();
        assert_eq!(chain.len(), 3);
        assert_eq!((chain[0], chain[2]), (thigh, foot));
        assert!(chain_between(&world, named["Spine"], foot).is_err(), "not above the tip");
        assert_eq!(ancestor_path("A/B/C/D", 2).as_deref(), Some("A/B"));
        assert_eq!(ancestor_path("A/B", 2), None);
        // An IK object under the model finds it; the bones do too.
        let ik = world.spawn((Name::new("LeftHandIK"), Transform::default(), ChildOf(model))).id();
        assert_eq!(model_of(&world, ik), Some(model));
        assert_eq!(model_of(&world, foot), Some(model));
        assert_eq!(model_of(&world, model), Some(model));
        assert!(is_ancestor_or_self(&world, model, foot) && !is_ancestor_or_self(&world, foot, model));
    }

    #[test]
    fn feet_and_pelvis_are_detected() {
        let (world, model, _) = model();
        let paths = bone_paths(&world, model);
        let feet = detect_feet(&paths);
        assert_eq!(feet, vec!["Armature/Hips/Thigh.L/Knee.L/Foot.L".to_string(), "Armature/Hips/Thigh.R/Knee.R/Foot.R".to_string()]);
        let thighs: Vec<String> = feet.iter().map(|f| ancestor_path(f, 2).unwrap()).collect();
        assert_eq!(common_parent(&thighs).as_deref(), Some("Armature/Hips"));
        // A wolf: BackFoot above BackPaw counts once; front paws hang from the spine.
        let wolf: Vec<(String, Entity)> = [
            "Rig/Pelvis/Spine1/Spine2/FrontUpperLeg_L/FrontLowerLeg_L/FrontPaw_L",
            "Rig/Pelvis/BackUpperLeg_L/BackLowerLeg_L/BackFoot_L",
            "Rig/Pelvis/BackUpperLeg_L/BackLowerLeg_L/BackFoot_L/BackPaw_L",
            "Rig/Pelvis/Spine1/Spine2/Neck/Head/Tongue_1",
        ]
        .iter()
        .map(|p| (p.to_string(), Entity::PLACEHOLDER))
        .collect();
        let feet = detect_feet(&wolf);
        assert_eq!(feet.len(), 2, "{feet:?}");
        assert!(feet.iter().any(|f| f.ends_with("BackFoot_L")) && feet.iter().any(|f| f.ends_with("FrontPaw_L")));
        let thighs: Vec<String> = feet.iter().map(|f| ancestor_path(f, 2).unwrap()).collect();
        assert_eq!(common_parent(&thighs).as_deref(), Some("Rig/Pelvis"));
    }
}
