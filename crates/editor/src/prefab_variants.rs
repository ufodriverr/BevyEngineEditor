//! Prefab Variants (Unity's): a prefab based on another prefab plus overrides.
//!
//! A variant file is an ordinary prefab file whose only root object is an
//! instance of its base (`Prefab { path: <base> }`) carrying the variant's
//! overrides in the format instance overrides use (`PrefabOverrides`, see
//! `editor_runtime::prefab_overrides`). So nothing new loads it: an instance
//! of the variant spawns the variant file, whose root spawns the base, then
//! the variant's overrides are applied, then the instance's own (the outer
//! instance stores only what it changes in the variant's overrides, a delta,
//! so later changes to the variant still arrive). A change to the base file
//! respawns every variant built on it (the variant's overridden values stay),
//! a variant of a variant chains the same way, and a cycle (a variant whose
//! chain comes back to itself) is refused when made, reported by
//! `editor.prefab_variant_info` and the Inspector, and never spawns forever
//! (`runtime::sync::sync_prefabs` stops a prefab inside itself).
//!
//! Open a variant in Prefab Mode to edit it: its root is the base's instance,
//! so the Inspector marks the variant's overrides (blue bar, Revert) and
//! Apply writes one component into the base file
//! ([`apply_override_to_base`]).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bevy::ecs::entity::EntityHashMap;
use bevy::prelude::*;
use editor_runtime::Prefab;
use editor_runtime::prefab_overrides::{self as overrides, PrefabAttach, PrefabOverride, PrefabOverrides};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::project_ops::assets_dir;
use crate::remote::{entity_ref_json, p, p_str, resolve_entity};
use crate::state::set_status;

// ---- reading a prefab file's outline ----------------------------------------

#[derive(Deserialize)]
struct FileOutline {
    #[serde(default)]
    entities: BTreeMap<u64, EntityOutline>,
}

#[derive(Deserialize)]
struct EntityOutline {
    #[serde(default)]
    components: BTreeMap<String, Box<ron::value::RawValue>>,
}

#[derive(Deserialize)]
struct PrefabRon {
    path: String,
}

#[derive(Deserialize)]
struct OverridesRon {
    #[serde(default)]
    entries: Vec<OverrideRon>,
    #[serde(default)]
    removed: Vec<String>,
}

#[derive(Deserialize)]
struct OverrideRon {
    object: String,
    component: String,
    value: String,
}

/// What a prefab file is: a variant (its base and overrides) or not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrefabOutline {
    /// Objects without a parent in the file.
    pub roots: usize,
    /// The base prefab when the file is a variant (one root, an instance).
    pub base: Option<String>,
    /// The variant's overrides (its root's `PrefabOverrides`).
    pub overrides: PrefabOverrides,
    /// The root's name.
    pub name: Option<String>,
}

fn type_path_of<T: bevy::reflect::TypePath>() -> &'static str {
    T::type_path()
}

/// Read a prefab file's text far enough to know whether it is a variant.
pub fn outline(text: &str) -> Result<PrefabOutline, String> {
    let file: FileOutline = ron::from_str(text).map_err(|e| format!("not a scene file: {e}"))?;
    let child_of = type_path_of::<ChildOf>();
    let roots: Vec<&EntityOutline> = file.entities.values().filter(|e| !e.components.contains_key(child_of)).collect();
    let mut out = PrefabOutline { roots: roots.len(), ..Default::default() };
    let [root] = roots[..] else { return Ok(out) };
    out.name = root.components.get(type_path_of::<Name>()).and_then(|v| v.into_rust::<String>().ok());
    if let Some(prefab) = root.components.get(type_path_of::<Prefab>()) {
        let prefab: PrefabRon = prefab.into_rust().map_err(|e| format!("its Prefab can't be read: {e}"))?;
        let base = normalize(&prefab.path);
        out.base = (!base.is_empty()).then_some(base);
    }
    if let Some(o) = root.components.get(type_path_of::<PrefabOverrides>()) {
        let o: OverridesRon = o.into_rust().map_err(|e| format!("its PrefabOverrides can't be read: {e}"))?;
        out.overrides = PrefabOverrides {
            entries: o.entries.into_iter().map(|x| PrefabOverride { object: x.object, component: x.component, value: x.value }).collect(),
            removed: o.removed,
        };
    }
    Ok(out)
}

/// A path relative to assets/ as the editor writes it (forward slashes, no leading slash).
pub fn normalize(rel: &str) -> String {
    rel.trim().replace('\\', "/").trim_start_matches('/').to_string()
}

/// A user-given prefab path relative to assets/: inside the folder, with `.scn.ron`.
pub fn checked_rel(rel: &str) -> Result<String, String> {
    let p = normalize(rel);
    if p.is_empty() {
        return Err("empty path".into());
    }
    if p.split('/').any(|s| s == "..") || Path::new(&p).is_absolute() || p.contains(':') {
        return Err(format!("'{p}' must be a path inside the assets folder, e.g. prefabs/Lamp.scn.ron"));
    }
    Ok(if p.ends_with(".scn.ron") { p } else { format!("{}.scn.ron", p.trim_end_matches(".ron").trim_end_matches(".scn")) })
}

/// The bases of `rel`, nearest first (a variant of a variant: [its base, the
/// base's base, ...]); `base_of` reads one file's base. `Err` holds the
/// chain up to the file that comes back (a cycle).
pub fn base_chain(rel: &str, base_of: impl Fn(&str) -> Option<String>) -> Result<Vec<String>, Vec<String>> {
    let mut seen = vec![normalize(rel)];
    let mut chain = Vec::new();
    let mut cur = normalize(rel);
    while let Some(base) = base_of(&cur).map(|b| normalize(&b)) {
        if seen.contains(&base) {
            let mut cycle = seen;
            cycle.push(base);
            return Err(cycle);
        }
        seen.push(base.clone());
        chain.push(base.clone());
        cur = base;
    }
    Ok(chain)
}

// ---- files on disk --------------------------------------------------------------

fn read_rel(world: &World, rel: &str) -> Result<String, String> {
    let path = assets_dir(world)?.join(rel);
    std::fs::read_to_string(&path).map_err(|e| format!("{rel}: {e}"))
}

/// The base of a prefab file when it is a variant.
pub fn variant_base(world: &World, rel: &str) -> Option<String> {
    outline(&read_rel(world, rel).ok()?).ok()?.base
}

/// The bases of a prefab file, nearest first (`Err`: a cycle, see [`base_chain`]).
pub fn chain_of(world: &World, rel: &str) -> Result<Vec<String>, Vec<String>> {
    base_chain(rel, |r| variant_base(world, r))
}

/// The Assets panel's badges: a scene file's base when it is a variant, by
/// file and modification time (read once per change, not every frame).
#[derive(Resource, Default)]
pub struct VariantBadges(HashMap<PathBuf, (Option<SystemTime>, Option<String>)>);

/// The base of the scene file at `path` (absolute) when it is a variant; `modified`
/// is the time the Assets listing read (a changed file is read again).
pub fn cached_base(world: &mut World, path: &Path, modified: Option<SystemTime>) -> Option<String> {
    let mut badges = world.get_resource_or_insert_with(VariantBadges::default);
    if let Some((at, base)) = badges.0.get(path)
        && *at == modified
    {
        return base.clone();
    }
    let base = std::fs::read_to_string(path).ok().and_then(|t| outline(&t).ok()).and_then(|o| o.base);
    badges.0.insert(path.to_path_buf(), (modified, base.clone()));
    base
}

/// A prefab file's info for the Inspector and `editor.prefab_variant_info`.
pub fn variant_info(world: &World, rel: &str) -> Result<Value, String> {
    let rel = checked_rel(rel)?;
    let text = read_rel(world, &rel)?;
    let o = outline(&text)?;
    let (chain, cycle) = match chain_of(world, &rel) {
        Ok(chain) => (chain, Value::Null),
        Err(cycle) => (Vec::new(), json!(cycle)),
    };
    Ok(json!({
        "path": rel,
        "is_variant": o.base.is_some(),
        "base": o.base,
        "chain": chain,
        "cycle": cycle,
        "roots": o.roots,
        "overrides": o.overrides.entries.iter().map(|x| json!({
            "object": x.object,
            "component": x.component.rsplit("::").next().unwrap_or(&x.component),
            "type_path": x.component,
            "removed": x.value.is_empty(),
        })).collect::<Vec<_>>(),
        "removed_objects": o.overrides.removed,
    }))
}

/// The object an instance shows as itself in the Inspector: its prefab's
/// single root object, through variants (a variant's root is an instance of
/// its base) down to the base's own root object.
pub fn shown_root(world: &World, instance: Entity) -> Option<Entity> {
    let mut root = crate::prefab_ops::merged_root(world, instance)?;
    while let Some(inner) = crate::prefab_ops::merged_root(world, root) {
        root = inner;
    }
    Some(root)
}

/// A scratch world that serializes like the editor's (same types, same
/// scene components), for files built or edited without touching the scene.
fn scratch_world(world: &World) -> World {
    let mut scratch = World::new();
    scratch.insert_resource(world.resource::<AppTypeRegistry>().clone());
    scratch.insert_resource(world.resource::<editor_runtime::SceneComponentRegistry>().clone());
    scratch
}

/// A free file name in `dir` (relative to assets/): `<stem>.scn.ron`, else numbered.
fn free_name(world: &World, dir: &str, stem: &str) -> Result<String, String> {
    let assets = assets_dir(world)?;
    let join = |name: String| if dir.is_empty() { name } else { format!("{dir}/{name}") };
    let mut rel = join(format!("{stem}.scn.ron"));
    let mut n = 1;
    while assets.join(&rel).exists() {
        rel = join(format!("{stem} {n}.scn.ron"));
        n += 1;
    }
    Ok(rel)
}

/// `prefabs/Lamp.scn.ron` -> `Lamp`.
pub fn stem(rel: &str) -> String {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.strip_suffix(".scn.ron").unwrap_or(name).to_string()
}

fn parent_dir(rel: &str) -> String {
    rel.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default()
}

/// Make a variant of `base` (relative to assets/) at `path` (default: next
/// to the base, "<Base> Variant.scn.ron"), with `with` as its overrides.
/// Returns the new file, relative to assets/.
pub fn create_variant(world: &mut World, base: &str, path: Option<&str>, with: PrefabOverrides) -> Result<String, String> {
    let base = checked_rel(base)?;
    let assets = assets_dir(world)?;
    if !assets.join(&base).is_file() {
        return Err(format!("{base} does not exist"));
    }
    let rel = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => {
            let rel = checked_rel(p)?;
            if assets.join(&rel).exists() {
                return Err(format!("{rel} already exists"));
            }
            rel
        }
        None => free_name(world, &parent_dir(&base), &format!("{} Variant", stem(&base)))?,
    };
    // A variant whose base leads back to it would contain itself.
    match chain_of(world, &base) {
        Err(cycle) => return Err(format!("{base} is part of a cycle of variants ({}); fix that first", cycle.join(" > "))),
        Ok(chain) if rel == base || chain.contains(&rel) => {
            return Err(format!("{rel} can't be a variant of {base}: {base} is based on it (a cycle)"));
        }
        Ok(_) => {}
    }
    let text = variant_text(world, &stem(&rel), &base, with)?;
    let file = assets.join(&rel);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    set_status(world, format!("Created prefab variant {rel} (based on {base})"));
    Ok(rel)
}

/// The text of a variant file: one root, an instance of `base` with `with` as its overrides.
fn variant_text(world: &World, name: &str, base: &str, with: PrefabOverrides) -> Result<String, String> {
    let mut scratch = scratch_world(world);
    let root = scratch.spawn((Name::new(name.to_string()), Prefab { path: base.to_string() }, Transform::IDENTITY)).id();
    if !with.is_empty() {
        scratch.entity_mut(root).insert(with);
    }
    editor_runtime::scene::serialize_entities(&scratch, &[root])
}

/// Unity's "Prefab Variant" when an instance is dragged into the Assets
/// panel: a variant of the instance's prefab with the instance's overrides,
/// and the instance becomes an instance of the variant. An instance with
/// added objects keeps them (and stays an instance of its prefab): only the
/// file is made. Returns the variant (relative to assets/).
pub fn variant_from_instance(world: &mut World, instance: Entity, path: Option<&str>) -> Result<String, String> {
    let base = world.get::<Prefab>(instance).map(|p| p.path.clone()).ok_or("not a prefab instance")?;
    // Up to date with the edits made since the last undo step.
    overrides::refresh(world);
    let with = world.get::<PrefabOverrides>(instance).cloned().unwrap_or_default();
    let added = world.query::<&PrefabAttach>().iter(world).any(|a| a.instance == instance);
    let rel = create_variant(world, &base, path, with)?;
    if added {
        set_status(world, format!("Created {rel}; the instance keeps its added objects and stays an instance of {base}"));
        return Ok(rel);
    }
    // The overrides live in the variant now.
    world.entity_mut(instance).remove::<PrefabOverrides>();
    if let Some(mut p) = world.get_mut::<Prefab>(instance) {
        p.path = rel.clone();
    }
    // Its objects come back from the variant (overrides are not recomputed meanwhile).
    overrides::detach_added(world, instance);
    crate::history::commit(world, "Create Prefab Variant");
    set_status(world, format!("Created prefab variant {rel}; the instance now uses it"));
    Ok(rel)
}

/// Unity's "Original Prefab" when an instance is dragged into the Assets
/// panel: the instance is unpacked and saved as a new prefab (its overrides
/// included), which it becomes an instance of.
pub fn original_from_instance(world: &mut World, instance: Entity, path: Option<&str>) -> Result<String, String> {
    overrides::refresh(world);
    let root = crate::prefab_ops::unpack(world, instance)?;
    let (_, rel) = crate::prefab_ops::create_prefab(world, root, path)?;
    Ok(rel)
}

// ---- Apply one override to the base ----------------------------------------------

/// Write one overridden component of a part of an instance into the prefab
/// file it comes from (Unity's "Apply to Prefab" for one component; in
/// Prefab Mode of a variant: "Apply to base"). Every instance of that file
/// gets it; the file edit is an undo step. Returns the file (relative to assets/).
pub fn apply_override_to_base(world: &mut World, object: Entity, component: &str) -> Result<String, String> {
    let (root, path) = overrides::part_of(world, object)
        .ok_or_else(|| format!("{} is not part of a prefab instance", crate::ops::entity_label(world, object)))?;
    let rel = world.get::<Prefab>(root).map(|p| p.path.clone()).ok_or("a model's parts can't be applied (the model file is the importer's)")?;
    overrides::refresh(world);
    let entry = world
        .get::<PrefabOverrides>(root)
        .and_then(|o| o.entries.iter().find(|x| x.object == path && x.component == component).cloned())
        .ok_or_else(|| format!("{path} has no override of {component}"))?;
    let before = read_rel(world, &rel)?;
    let after = set_in_file(world, &before, &path, component, &entry.value)?;
    let file = assets_dir(world)?.join(&rel);
    std::fs::write(&file, &after).map_err(|e| format!("{}: {e}", file.display()))?;
    crate::history::push_file_step(world, "Apply Override", &rel, before, after);
    overrides::rebase_component(world, root, &path, component);
    crate::history::commit(world, "Apply Override");
    let short = component.rsplit("::").next().unwrap_or(component);
    set_status(world, format!("Applied {short} of {path} to {rel}"));
    Ok(rel)
}

/// A prefab file's text with the object at `object` (a path as overrides
/// name it, "Lamp/Bulb") given `component` = `value` (RON; empty removes it).
pub fn set_in_file(world: &World, text: &str, object: &str, component: &str, value: &str) -> Result<String, String> {
    let scene = editor_runtime::scene::parse_scene(world, text)?;
    let mut scratch = scratch_world(world);
    let pairs = editor_runtime::scene::spawn_dynamic_world(&mut scratch, &scene, &EntityHashMap::default())?;
    let ordered: Vec<Entity> = pairs.iter().map(|(_, e)| *e).collect();
    // The file's objects under one holder, as under an instance: paths as overrides name them.
    let holder = scratch.spawn(Transform::default()).id();
    let roots: Vec<Entity> = ordered.iter().copied().filter(|e| scratch.get::<ChildOf>(*e).is_none()).collect();
    for &r in &roots {
        scratch.entity_mut(r).insert(ChildOf(holder));
    }
    let target = overrides::object_paths(&scratch, holder)
        .into_iter()
        .find(|(p, _)| p == object)
        .map(|(_, e)| e)
        .ok_or_else(|| format!("the prefab file has no object {object}"))?;
    overrides::set_component_ron(&mut scratch, target, component, value)?;
    for &r in &roots {
        scratch.entity_mut(r).remove::<ChildOf>();
    }
    editor_runtime::scene::serialize_entities(&scratch, &ordered)
}

// ---- API ---------------------------------------------------------------------------

/// `editor.prefab_create_variant`: a variant of `base` (or of `instance`'s prefab).
pub fn m_prefab_create_variant(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let path = p_str(&params, "path");
    let rel = match p(&params, "instance") {
        Some(v) => {
            let e = resolve_entity(world, &v.clone())?;
            variant_from_instance(world, e, path.as_deref())?
        }
        None => {
            let base = p_str(&params, "base").ok_or("pass 'base' (a prefab file, e.g. prefabs/Lamp.scn.ron) or 'instance'")?;
            create_variant(world, &base, path.as_deref(), PrefabOverrides::default())?
        }
    };
    let mut out = variant_info(world, &rel)?;
    if let Some(v) = p(&params, "instance") {
        let e = resolve_entity(world, &v.clone())?;
        out["instance"] = entity_ref_json(world, e);
    }
    Ok(out)
}

/// `editor.prefab_variant_info`: a prefab file's base chain and overrides.
pub fn m_prefab_variant_info(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = p_str(&params, "path").ok_or("missing 'path' (a prefab file relative to assets/)")?;
    variant_info(world, &rel)
}

/// `editor.prefab_apply_override`: write one overridden component into the prefab file.
pub fn m_prefab_apply_override(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let v = p(&params, "entity").cloned().ok_or("missing 'entity'")?;
    let picked = resolve_entity(world, &v)?;
    let component = p_str(&params, "component").ok_or("missing 'component' (short name or type path, e.g. 'MaterialSpec')")?;
    let type_path = world
        .resource::<editor_runtime::SceneComponentRegistry>()
        .find(&component)
        .map(|i| i.type_path.clone())
        .ok_or_else(|| format!("unknown component '{component}'"))?;
    // A part given by its path below an instance.
    let object = match p_str(&params, "object") {
        Some(path) => overrides::part_at(world, picked, &path).ok_or_else(|| format!("the instance has no part '{path}'"))?,
        None => picked,
    };
    let rel = apply_override_to_base(world, object, &type_path)?;
    Ok(json!({ "applied_to": rel, "object": entity_ref_json(world, object), "component": type_path }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A variant file as the editor writes it (Bevy's scene layout).
    const VARIANT: &str = r#"(
  resources: {},
  entities: {
    4294967296: (
      components: {
        "bevy_camera::visibility::Visibility": Inherited,
        "bevy_ecs::name::Name": "Lamp Variant",
        "bevy_transform::components::transform::Transform": (
          translation: (0.0, 0.0, 0.0),
          rotation: (0.0, 0.0, 0.0, 1.0),
          scale: (1.0, 1.0, 1.0),
        ),
        "editor_runtime::components::Prefab": (
          path: "prefabs/Lamp.scn.ron",
        ),
        "editor_runtime::prefab_overrides::PrefabOverrides": (
          entries: [
            (
              object: "Lamp/Bulb",
              component: "editor_runtime::components::MaterialSpec",
              value: "(base_color: Srgba((red: 1.0, green: 0.0, blue: 0.0, alpha: 1.0)))",
            ),
          ],
          removed: [],
        ),
      },
    ),
  },
)"#;

    /// A plain prefab: two objects, one under the other.
    const PLAIN: &str = r#"(
  resources: {},
  entities: {
    4294967296: (
      components: {
        "bevy_ecs::name::Name": "Lamp",
      },
    ),
    4294967295: (
      components: {
        "bevy_ecs::hierarchy::ChildOf": (4294967296),
        "bevy_ecs::name::Name": "Bulb",
      },
    ),
  },
)"#;

    #[test]
    fn a_variant_file_names_its_base_and_overrides() {
        let o = outline(VARIANT).unwrap();
        assert_eq!(o.roots, 1);
        assert_eq!(o.base.as_deref(), Some("prefabs/Lamp.scn.ron"));
        assert_eq!(o.name.as_deref(), Some("Lamp Variant"));
        assert_eq!(o.overrides.entries.len(), 1);
        assert_eq!(o.overrides.entries[0].object, "Lamp/Bulb");
        assert!(o.overrides.entries[0].value.contains("red: 1.0"));
        let plain = outline(PLAIN).unwrap();
        assert_eq!((plain.roots, plain.base), (1, None), "a plain prefab is no variant");
        assert!(outline("not ron at all (").is_err());
    }

    #[test]
    fn the_type_paths_match_the_file_format() {
        // The outline reads components by these names (as the scene files store them).
        assert_eq!(type_path_of::<Prefab>(), "editor_runtime::components::Prefab");
        assert_eq!(type_path_of::<PrefabOverrides>(), "editor_runtime::prefab_overrides::PrefabOverrides");
        assert_eq!(type_path_of::<ChildOf>(), "bevy_ecs::hierarchy::ChildOf");
        assert_eq!(type_path_of::<Name>(), "bevy_ecs::name::Name");
    }

    #[test]
    fn chains_follow_bases_and_cycles_are_found() {
        let bases: HashMap<&str, &str> =
            [("v2.scn.ron", "v1.scn.ron"), ("v1.scn.ron", "base.scn.ron"), ("a.scn.ron", "b.scn.ron"), ("b.scn.ron", "a.scn.ron")]
                .into_iter()
                .collect();
        let base_of = |r: &str| bases.get(r).map(|b| b.to_string());
        assert_eq!(base_chain("v2.scn.ron", base_of), Ok(vec!["v1.scn.ron".to_string(), "base.scn.ron".to_string()]));
        assert_eq!(base_chain("base.scn.ron", base_of), Ok(vec![]));
        assert_eq!(
            base_chain("a.scn.ron", base_of),
            Err(vec!["a.scn.ron".to_string(), "b.scn.ron".to_string(), "a.scn.ron".to_string()]),
            "a cycle is reported, not followed"
        );
        let self_based = |_: &str| Some("x.scn.ron".to_string());
        assert!(base_chain("x.scn.ron", self_based).is_err());
    }

    #[test]
    fn paths_are_checked() {
        assert_eq!(checked_rel("prefabs\\Lamp Variant"), Ok("prefabs/Lamp Variant.scn.ron".to_string()));
        assert_eq!(checked_rel("/prefabs/a.scn.ron"), Ok("prefabs/a.scn.ron".to_string()));
        assert!(checked_rel("../x").is_err());
        assert!(checked_rel("C:/x").is_err());
        assert_eq!(stem("prefabs/Lamp.scn.ron"), "Lamp");
        assert_eq!(parent_dir("prefabs/sub/Lamp.scn.ron"), "prefabs/sub");
        assert_eq!(parent_dir("Lamp.scn.ron"), "");
    }
}
