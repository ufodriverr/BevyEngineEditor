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
//! Apply writes one component or property into the base file
//! ([`apply_override`]). Objects added there under the base's objects are
//! saved in the variant file with a `PrefabAttach` to its root (not roots of
//! the file for [`outline`]); instances of the variant put them under the
//! base's objects (see `editor_runtime::prefab_overrides`).
//!
//! Apply targets: a part of an instance nested in another (a variant's base
//! in an instance of the variant) can be applied to its own prefab or, as
//! Unity's "Apply as Override in Prefab '<outer>'", into the outer file as an
//! override of the nested instance ([`ApplyTarget`], [`apply_targets`]).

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
    /// (Files written before per-property overrides have none.)
    #[serde(default)]
    field: String,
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
    /// Objects the variant adds under its base's objects.
    pub added: usize,
}

fn type_path_of<T: bevy::reflect::TypePath>() -> &'static str {
    T::type_path()
}

/// Read a prefab file's text far enough to know whether it is a variant.
pub fn outline(text: &str) -> Result<PrefabOutline, String> {
    let file: FileOutline = ron::from_str(text).map_err(|e| format!("not a scene file: {e}"))?;
    let child_of = type_path_of::<ChildOf>();
    // (Objects a variant adds under its base's objects are saved without a
    // parent, with a PrefabAttach: they are not roots of the file.)
    let attach = type_path_of::<PrefabAttach>();
    let roots: Vec<&EntityOutline> =
        file.entities.values().filter(|e| !e.components.contains_key(child_of) && !e.components.contains_key(attach)).collect();
    let mut out = PrefabOutline { roots: roots.len(), ..Default::default() };
    out.added = file.entities.values().filter(|e| e.components.contains_key(attach)).count();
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
            entries: o
                .entries
                .into_iter()
                .map(|x| PrefabOverride { object: x.object, component: x.component, field: x.field, value: x.value })
                .collect(),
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
            "field": x.field.trim_start_matches('.'),
            "removed": x.field.is_empty() && x.value.is_empty(),
        })).collect::<Vec<_>>(),
        "removed_objects": o.overrides.removed,
        "added_objects": o.added,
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
    apply_override(world, object, component, None, ApplyTarget::Prefab)
}

/// Where Apply writes an override of a part of a nested instance (Unity's
/// two choices for a part of a prefab inside a prefab or of a variant's base).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyTarget {
    /// The file the part comes from ("Apply to Prefab 'Lamp'"): every
    /// instance of that prefab (and of its variants) gets it.
    Prefab,
    /// The file of the instance holding the part's instance, as an override
    /// of the nested instance there ("Apply as Override in Prefab 'Lamp
    /// Variant'"): only that prefab (the variant) gets it.
    Outer,
}

impl ApplyTarget {
    pub fn from_name(name: &str) -> Result<Self, String> {
        match name {
            "prefab" | "inner" | "base" => Ok(ApplyTarget::Prefab),
            "outer" | "variant" => Ok(ApplyTarget::Outer),
            other => Err(format!("unknown target '{other}' (prefab, outer)")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ApplyTarget::Prefab => "prefab",
            ApplyTarget::Outer => "outer",
        }
    }
}

/// The files an override of `object` (a part of an instance) can be applied
/// to, with Unity's menu labels: the part's own prefab, and (for a part of
/// an instance nested in another, like a variant's base) the outer prefab.
/// Empty for a model's parts (the model file is the importer's).
pub fn apply_targets(world: &World, object: Entity) -> Vec<(ApplyTarget, String, String)> {
    let Some((root, _)) = overrides::part_of(world, object) else { return Vec::new() };
    let Some(rel) = world.get::<Prefab>(root).map(|p| p.path.clone()) else { return Vec::new() };
    let mut out = Vec::new();
    let outer = overrides::part_of(world, root).and_then(|(outer, _)| world.get::<Prefab>(outer).map(|p| p.path.clone()));
    // The variant open in Prefab Mode: its root is the base's instance.
    let base_of_open = crate::prefab_mode::current(world).is_some() && outer.is_none() && world.get::<ChildOf>(root).is_none();
    let label = if base_of_open { format!("Apply to Base Prefab '{}'", stem(&rel)) } else { format!("Apply to Prefab '{}'", stem(&rel)) };
    out.push((ApplyTarget::Prefab, rel, label));
    if let Some(outer) = outer {
        let label = format!("Apply as Override in Prefab '{}'", stem(&outer));
        out.push((ApplyTarget::Outer, outer, label));
    }
    out
}

/// Write an override of a part of an instance into a prefab file (one
/// undo step with the file edit): `component` (type path) of `object`,
/// one property of it (`field`, a reflect path like "translation") or all
/// of its overrides, into the file `target` names. Returns that file
/// (relative to assets/).
pub fn apply_override(world: &mut World, object: Entity, component: &str, field: Option<&str>, target: ApplyTarget) -> Result<String, String> {
    let (root, path) = overrides::part_of(world, object)
        .ok_or_else(|| format!("{} is not part of a prefab instance", crate::ops::entity_label(world, object)))?;
    world.get::<Prefab>(root).ok_or("a model's parts can't be applied (the model file is the importer's)")?;
    overrides::refresh(world);
    let field = field.map(overrides::properties::normalize_field).filter(|f| !f.is_empty());
    let picked: Vec<PrefabOverride> = overrides::own_overrides(world, root)
        .into_iter()
        .filter(|x| x.object == path && x.component == component)
        .filter(|x| field.as_deref().is_none_or(|f| !x.field.is_empty() && overrides::properties::covers(f, &x.field)))
        .collect();
    let short = component.rsplit("::").next().unwrap_or(component).to_string();
    let what = match &field {
        Some(f) => format!("{short}{f}"),
        None => short.clone(),
    };
    if picked.is_empty() {
        return Err(format!("{path} has no override of {what}"));
    }
    let rel = match target {
        ApplyTarget::Prefab => {
            let rel = world.get::<Prefab>(root).map(|p| p.path.clone()).unwrap_or_default();
            let before = read_rel(world, &rel)?;
            // The part's value now: the whole component, or the one property.
            let after = match &field {
                None => {
                    let value = part_ron(world, object, component);
                    set_in_file(world, &before, &path, component, &value)?
                }
                Some(f) => {
                    let value = overrides::component_ron(world, object, component)
                        .and_then(|text| overrides::property_ron(world, component, &text, f))
                        .ok_or_else(|| format!("{path} has no {what} to apply"))?;
                    set_property_in_file(world, &before, &path, component, f, &value)?
                }
            };
            write_rel(world, &rel, &after)?;
            crate::history::push_file_step(world, "Apply Override", &rel, before, after);
            match &field {
                None => overrides::rebase_component(world, root, &path, component),
                Some(f) => overrides::rebase_property(world, root, &path, component, f),
            }
            rel
        }
        ApplyTarget::Outer => {
            let (outer, nested_path) =
                overrides::part_of(world, root).ok_or_else(|| format!("{path} is not inside a nested prefab: apply it to its prefab"))?;
            let rel = world.get::<Prefab>(outer).map(|p| p.path.clone()).ok_or("the outer instance is a model, not a prefab")?;
            let before = read_rel(world, &rel)?;
            let after = edit_in_file(world, &before, &nested_path, |scratch, e| {
                let mut file = scratch.get::<PrefabOverrides>(e).cloned().unwrap_or_default();
                for entry in &picked {
                    file.entries.retain(|x| !x.same_key(entry));
                    file.entries.push(entry.clone());
                }
                file.entries.sort();
                scratch.entity_mut(e).insert(file);
                Ok(())
            })?;
            write_rel(world, &rel, &after)?;
            crate::history::push_file_step(world, "Apply Override", &rel, before, after);
            for entry in &picked {
                overrides::rebase_nested_override(world, outer, &nested_path, entry);
            }
            rel
        }
    };
    crate::history::commit(world, "Apply Override");
    set_status(world, format!("Applied {what} of {path} to {rel}"));
    Ok(rel)
}

/// `component` of `object` as RON now ("" when the object doesn't have it:
/// applying removes it from the file).
fn part_ron(world: &World, object: Entity, component: &str) -> String {
    overrides::component_ron(world, object, component).unwrap_or_default()
}

fn write_rel(world: &World, rel: &str, text: &str) -> Result<(), String> {
    let file = assets_dir(world)?.join(rel);
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))
}

/// A prefab file's text with the object at `object` (a path as overrides
/// name it, "Lamp/Bulb") given `component` = `value` (RON; empty removes it).
pub fn set_in_file(world: &World, text: &str, object: &str, component: &str, value: &str) -> Result<String, String> {
    edit_in_file(world, text, object, |scratch, e| overrides::set_component_ron(scratch, e, component, value))
}

/// A prefab file's text with property `field` of `component` on the object
/// at `object` set to `value` (RON).
pub fn set_property_in_file(world: &World, text: &str, object: &str, component: &str, field: &str, value: &str) -> Result<String, String> {
    edit_in_file(world, text, object, |scratch, e| overrides::set_property_ron(scratch, e, component, field, value))
}

/// A prefab file's text after `edit` changed the object at `object` (a path
/// as overrides name it), in a scratch world.
fn edit_in_file(
    world: &World,
    text: &str,
    object: &str,
    edit: impl FnOnce(&mut World, Entity) -> Result<(), String>,
) -> Result<String, String> {
    let scene = editor_runtime::scene::parse_scene(world, text)?;
    let mut scratch = scratch_world(world);
    let pairs = editor_runtime::scene::spawn_dynamic_world(&mut scratch, &scene, &EntityHashMap::default())?;
    let ordered: Vec<Entity> = pairs.iter().map(|(_, e)| *e).collect();
    // The file's objects under one holder, as under an instance: paths as
    // overrides name them. (A variant's added objects stay where they are:
    // they are named through the nested instance they are attached to.)
    let holder = scratch.spawn(Transform::default()).id();
    let roots: Vec<Entity> = ordered
        .iter()
        .copied()
        .filter(|e| scratch.get::<ChildOf>(*e).is_none() && scratch.get::<PrefabAttach>(*e).is_none())
        .collect();
    for &r in &roots {
        scratch.entity_mut(r).insert(ChildOf(holder));
    }
    let target = overrides::object_paths(&scratch, holder)
        .into_iter()
        .find(|(p, _)| p == object)
        .map(|(_, e)| e)
        .ok_or_else(|| format!("the prefab file has no object {object}"))?;
    edit(&mut scratch, target)?;
    for &r in &roots {
        scratch.entity_mut(r).remove::<ChildOf>();
    }
    editor_runtime::scene::serialize_entities(&scratch, &ordered)
}

/// Unity's Apply All on an instance of a variant: the instance's changes to
/// the variant's own overrides (of its root, the base's instance) go into
/// the variant file; objects added in the scene stay overrides of the
/// instance. One undo step with the file edit. Returns the file.
pub fn apply_all_to_variant(world: &mut World, instance: Entity, root: Entity) -> Result<String, String> {
    let rel = world.get::<Prefab>(instance).map(|p| p.path.clone()).ok_or("not a prefab instance")?;
    overrides::refresh(world);
    let root_path = overrides::part_of(world, root).map(|(_, p)| p).ok_or("the variant's root is not spawned yet")?;
    let entries = overrides::own_overrides(world, instance);
    let before = read_rel(world, &rel)?;
    let mut after = before.clone();
    // The base's instance: its overrides now are the variant's.
    let now = world.get::<PrefabOverrides>(root).cloned().unwrap_or_default();
    after = edit_in_file(world, &after, &root_path, |scratch, e| {
        if now.is_empty() {
            scratch.entity_mut(e).remove::<PrefabOverrides>();
        } else {
            scratch.entity_mut(e).insert(now.clone());
        }
        Ok(())
    })?;
    // The variant's own objects (added under the base's): their overrides.
    let mut applied: Vec<PrefabOverride> = Vec::new();
    for entry in entries.iter().filter(|x| x.object != root_path && x.component != <PrefabOverrides as bevy::reflect::TypePath>::type_path()) {
        let Some(part) = overrides::part_at(world, instance, &entry.object) else { continue };
        let result = if entry.field.is_empty() {
            set_in_file(world, &after, &entry.object, &entry.component, &part_ron(world, part, &entry.component))
        } else {
            set_property_in_file(world, &after, &entry.object, &entry.component, &entry.field, &entry.value)
        };
        match result {
            Ok(text) => {
                after = text;
                applied.push(entry.clone());
            }
            Err(e) => warn!("apply {} {}: {e}", entry.object, entry.component),
        }
    }
    if after == before {
        return Err("nothing to apply".into());
    }
    write_rel(world, &rel, &after)?;
    crate::history::push_file_step(world, "Apply Prefab Overrides", &rel, before, after);
    overrides::rebase_component(world, instance, &root_path, <PrefabOverrides as bevy::reflect::TypePath>::type_path());
    for entry in &applied {
        if entry.field.is_empty() {
            overrides::rebase_component(world, instance, &entry.object, &entry.component);
        } else {
            overrides::rebase_property(world, instance, &entry.object, &entry.component, &entry.field);
        }
    }
    crate::history::commit(world, "Apply Prefab Overrides");
    let added = world.query::<&PrefabAttach>().iter(world).filter(|a| a.instance == instance).count();
    let note = if added > 0 { format!(" ({added} added object(s) stay overrides of the instance)") } else { String::new() };
    set_status(world, format!("Applied the instance to the variant {rel}{note}"));
    Ok(rel)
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
    let field = p_str(&params, "field").filter(|f| !f.trim().is_empty());
    let target = match p_str(&params, "target") {
        Some(t) => ApplyTarget::from_name(&t)?,
        None => ApplyTarget::Prefab,
    };
    let rel = apply_override(world, object, &type_path, field.as_deref(), target)?;
    Ok(json!({
        "applied_to": rel,
        "target": target.name(),
        "object": entity_ref_json(world, object),
        "component": type_path,
        "field": field.map(|f| f.trim_start_matches('.').to_string()),
    }))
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

    /// A variant that overrides one property and adds an object under the base's bulb.
    const VARIANT_ADDED: &str = r#"(
  resources: {},
  entities: {
    4294967296: (
      components: {
        "bevy_ecs::name::Name": "Lamp Variant",
        "editor_runtime::components::Prefab": (
          path: "prefabs/Lamp.scn.ron",
        ),
        "editor_runtime::prefab_overrides::PrefabOverrides": (
          entries: [
            (
              object: "Lamp",
              component: "bevy_transform::components::transform::Transform",
              field: ".translation",
              value: "(0.0,1.0,0.0)",
            ),
          ],
          removed: ["Lamp/Shade"],
        ),
      },
    ),
    4294967297: (
      components: {
        "bevy_ecs::name::Name": "Sword",
        "editor_runtime::prefab_overrides::PrefabAttach": (
          instance: 4294967296,
          path: "Lamp/Bulb",
        ),
      },
    ),
  },
)"#;

    #[test]
    fn a_variant_with_added_objects_is_still_a_variant() {
        let o = outline(VARIANT_ADDED).unwrap();
        assert_eq!(o.roots, 1, "the added object is not a root of the file");
        assert_eq!(o.base.as_deref(), Some("prefabs/Lamp.scn.ron"));
        assert_eq!(o.added, 1);
        assert_eq!(o.overrides.entries[0].field, ".translation", "a property override");
        assert_eq!(o.overrides.removed, vec!["Lamp/Shade".to_string()]);
        // Files from before per-property overrides: no field, the whole component.
        assert_eq!(outline(VARIANT).unwrap().overrides.entries[0].field, "");
        assert_eq!(type_path_of::<PrefabAttach>(), "editor_runtime::prefab_overrides::PrefabAttach");
    }

    #[test]
    fn apply_targets_have_names() {
        for t in [ApplyTarget::Prefab, ApplyTarget::Outer] {
            assert_eq!(ApplyTarget::from_name(t.name()), Ok(t));
        }
        assert!(ApplyTarget::from_name("sideways").is_err());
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
