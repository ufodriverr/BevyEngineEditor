//! Property clips (`*.anim.ron`) in the editor: the clips being edited,
//! their edits with undo, which clips an object plays, the fields it can
//! animate, and the `editor.anim_clip_*` API.
//!
//! The clip data, sampling and bindings are `editor_runtime::property_clip`.
//! Every edit goes through [`edit`] (written to the file at once, one undo
//! step of the file, the loaded asset updated so playing objects follow,
//! the Animation window's preview sampled again); a key drag is a draft
//! ([`draft`]) until the button is let go ([`finish_draft`]).

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::reflect::PartialReflect;
use editor_runtime::animator::events::EventArgument;
use editor_runtime::property_clip::binding::{self, PropertyKind, element, resolve_field};
use editor_runtime::property_clip::{Animation, PropertyClip, PropertyClipAsset, TangentMode, WrapMode, is_property_clip};
use editor_runtime::scene::SceneComponentRegistry;
use serde_json::{Value, json};

use crate::remote::{p, p_bool, p_f32, p_str, resolve_entity};
use crate::state::set_status;

pub fn plugin(app: &mut App) {
    app.init_resource::<ClipDocs>();
    crate::anim_preview::plugin(app);
}

/// One clip the editor has read.
struct ClipDoc {
    clip: PropertyClip,
    /// A drag in progress: the file's text before it (its undo step's
    /// "before"), written when the drag ends.
    draft_before: Option<String>,
}

/// The clips the editor has read, by path relative to assets/.
#[derive(Resource, Default)]
pub struct ClipDocs {
    docs: HashMap<String, ClipDoc>,
    /// Keeps the clips the editor touched loaded (the asset gets each edit).
    handles: HashMap<String, Handle<PropertyClipAsset>>,
    /// Every `*.anim.ron` under assets/ (read when asked, again after files changed).
    files: Option<Arc<Vec<String>>>,
}

pub fn normalize(rel: &str) -> String {
    rel.trim().replace('\\', "/").trim_start_matches('/').to_string()
}

/// A path given to the API: relative to assets/, ".anim.ron" added when missing.
pub fn clip_path(rel: &str) -> Result<String, String> {
    let rel = normalize(rel);
    if rel.is_empty() {
        return Err("give 'path': a clip file relative to assets/, e.g. 'animations/door_open.anim.ron'".into());
    }
    if rel.split('/').any(|s| s == "..") {
        return Err("'path' must stay inside assets/ (no '..')".into());
    }
    Ok(if is_property_clip(&rel) { rel } else { format!("{}.anim.ron", rel.trim_end_matches(".ron").trim_end_matches(".anim")) })
}

/// The clip as the editor has it (read from its file the first time).
pub fn current(world: &mut World, rel: &str) -> Result<PropertyClip, String> {
    let rel = normalize(rel);
    if let Some(d) = world.get_resource::<ClipDocs>().and_then(|d| d.docs.get(&rel)) {
        return Ok(d.clip.clone());
    }
    let root = crate::project_ops::assets_dir(world)?;
    let text = std::fs::read_to_string(root.join(&rel)).map_err(|e| format!("can't read assets/{rel}: {e}"))?;
    let clip = PropertyClip::from_ron(&text).map_err(|e| format!("assets/{rel}: {e}"))?;
    world.get_resource_or_insert_with(ClipDocs::default).docs.insert(rel, ClipDoc { clip: clip.clone(), draft_before: None });
    Ok(clip)
}

/// The file's text as it is on disk now.
fn file_text(world: &World, rel: &str) -> Option<String> {
    let root = crate::project_ops::assets_dir(world).ok()?;
    std::fs::read_to_string(root.join(rel)).ok()
}

/// Write `clip` to its file and everywhere that shows it; an undo step
/// from `before` when the text changed.
fn write(world: &mut World, rel: &str, clip: PropertyClip, before: Option<String>, label: &str) -> Result<(), String> {
    let root = crate::project_ops::assets_dir(world)?;
    let after = clip.to_ron();
    let path = root.join(rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, &after).map_err(|e| format!("could not save {}: {e}", path.display()))?;
    show(world, rel, clip);
    if let Some(before) = before.filter(|b| *b != after) {
        crate::history::push_file_step(world, label, rel, before, after);
    }
    Ok(())
}

/// The clip changed (an edit, undo, a reload): the loaded asset takes it
/// (objects playing it follow) and the preview shows it.
fn show(world: &mut World, rel: &str, clip: PropertyClip) {
    let handle = {
        let server = world.resource::<AssetServer>().clone();
        let mut docs = world.get_resource_or_insert_with(ClipDocs::default);
        docs.handles.entry(rel.to_string()).or_insert_with(|| server.load(rel.to_string())).clone()
    };
    if let Some(mut assets) = world.get_resource_mut::<Assets<PropertyClipAsset>>()
        && let Some(mut asset) = assets.get_mut(&handle)
    {
        asset.0 = clip.clone();
    }
    world.get_resource_or_insert_with(ClipDocs::default).docs.insert(rel.to_string(), ClipDoc { clip, draft_before: None });
    crate::anim_preview::clip_changed(world, rel);
}

/// Edit a clip: `f` changes a copy; when it returns Ok the clip is saved
/// (one undo step named `label`). Returns what `f` returned.
pub fn edit<R>(world: &mut World, rel: &str, label: &str, f: impl FnOnce(&mut PropertyClip) -> Result<R, String>) -> Result<R, String> {
    let rel = normalize(rel);
    let before_clip = current(world, &rel)?;
    let mut clip = before_clip.clone();
    let out = f(&mut clip)?;
    if clip != before_clip {
        let before = file_text(world, &rel);
        write(world, &rel, clip, before, label)?;
    }
    Ok(out)
}

/// A change still going on (keys being dragged): shown at once, saved by [`finish_draft`].
pub fn draft(world: &mut World, rel: &str, clip: PropertyClip) {
    let rel = normalize(rel);
    let before = match world.get_resource::<ClipDocs>().and_then(|d| d.docs.get(&rel)).and_then(|d| d.draft_before.clone()) {
        Some(b) => Some(b),
        None => file_text(world, &rel),
    };
    show(world, &rel, clip);
    if let Some(d) = world.resource_mut::<ClipDocs>().docs.get_mut(&rel) {
        d.draft_before = before;
    }
}

/// Save a draft (one undo step).
pub fn finish_draft(world: &mut World, rel: &str, label: &str) {
    let rel = normalize(rel);
    let Some((clip, before)) = world.get_resource_mut::<ClipDocs>().and_then(|mut d| {
        let doc = d.docs.get_mut(&rel)?;
        let before = doc.draft_before.take()?;
        Some((doc.clip.clone(), before))
    }) else {
        return;
    };
    if let Err(e) = write(world, &rel, clip, Some(before), label) {
        set_status(world, e);
    }
}

/// Undo / redo wrote a clip file with `text`: show it at once.
pub fn file_restored(world: &mut World, rel: &str, text: &str) {
    if !is_property_clip(rel) {
        return;
    }
    if let Ok(clip) = PropertyClip::from_ron(text) {
        show(world, &normalize(rel), clip);
    }
}

/// Files under the project changed: clips are read again when next asked
/// (not the ones being dragged), and the list of clip files too.
pub fn files_changed(world: &mut World) {
    let Some(mut docs) = world.get_resource_mut::<ClipDocs>() else { return };
    docs.docs.retain(|_, d| d.draft_before.is_some());
    docs.files = None;
}

/// Every property clip under assets/ (relative paths, sorted).
pub fn all_clip_files(world: &mut World) -> Arc<Vec<String>> {
    if let Some(f) = world.get_resource::<ClipDocs>().and_then(|d| d.files.clone()) {
        return f;
    }
    let mut out = Vec::new();
    if let Ok(root) = crate::project_ops::assets_dir(world) {
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let path = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                if path.is_dir() {
                    if !name.starts_with('.') {
                        stack.push(path);
                    }
                } else if is_property_clip(&name)
                    && let Ok(rel) = path.strip_prefix(&root)
                {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    out.sort();
    let files = Arc::new(out);
    world.get_resource_or_insert_with(ClipDocs::default).files = Some(files.clone());
    files
}

/// Make a new clip file (an error when it exists).
pub fn create_file(world: &mut World, rel: &str, clip: &PropertyClip) -> Result<(), String> {
    let root = crate::project_ops::assets_dir(world)?;
    let path = root.join(rel);
    if path.exists() {
        return Err(format!("assets/{rel} exists already"));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, clip.to_ron()).map_err(|e| format!("could not write {}: {e}", path.display()))?;
    if let Some(mut docs) = world.get_resource_mut::<ClipDocs>() {
        docs.files = None;
    }
    show(world, rel, clip.clone());
    Ok(())
}

/// Put a clip on an object's Animation component (adding one when the
/// object has neither an Animation nor an Animator): its default clip when
/// it has none, else one more of its clips. One scene undo step.
pub fn attach_to(world: &mut World, e: Entity, rel: &str) -> Result<(), String> {
    if world.get::<Animation>(e).is_none() && crate::animator_ops::animator_controller_of(world, e).is_some() {
        // Unity: an Animator's clips are its states' Motions (the Animator window adds them).
        return Ok(());
    }
    let label = crate::ops::entity_label(world, e);
    {
        let mut ec = world.get_entity_mut(e).map_err(|_| format!("entity {e} does not exist"))?;
        if ec.contains::<Animation>() {
            if let Some(mut a) = ec.get_mut::<Animation>() {
                if a.clip.trim().is_empty() {
                    a.clip = rel.to_string();
                } else if !a.all_clips().iter().any(|c| c == rel) {
                    a.clips.push(rel.to_string());
                }
            }
        } else {
            ec.insert(Animation { clip: rel.to_string(), ..default() });
        }
    }
    crate::history::commit(world, &format!("Add clip to {label}"));
    Ok(())
}

/// The property clips an object plays: its Animation's clips, and the
/// property clips its Animator's states play (Unity's clip dropdown).
pub fn clips_of(world: &mut World, e: Entity) -> Vec<String> {
    let mut out: Vec<String> = world.get::<Animation>(e).map(|a| a.all_clips()).unwrap_or_default();
    if let Some(rel) = crate::animator_ops::animator_controller_of(world, e).filter(|r| !r.trim().is_empty())
        && let Some(c) = crate::animator_ops::current(world, &rel)
    {
        for clip in c.all_clips() {
            let clip = normalize(clip);
            if is_property_clip(&clip) && !out.contains(&clip) {
                out.push(clip);
            }
        }
    }
    out
}

/// The object a clip of `e` animates from: `e` itself (its Animation or
/// Animator is the root, like Unity's), or the nearest object above it
/// with one.
pub fn animated_root(world: &mut World, e: Entity) -> Entity {
    let mut at = e;
    loop {
        if world.get::<Animation>(at).is_some() || crate::animator_ops::animator_controller_of(world, at).is_some() {
            return at;
        }
        match world.get::<ChildOf>(at) {
            Some(p) => at = p.parent(),
            None => return e,
        }
    }
}

// ---- the fields an object can animate ---------------------------------------

/// One field Add Property offers (a property: its channels are tracks).
#[derive(Clone, Debug, PartialEq)]
pub struct FieldInfo {
    /// The object below the root ("" = the root).
    pub path: String,
    pub component: String,
    /// The property's reflect path ("rotation", "intensity", "" for an enum component).
    pub property: String,
    pub kind: PropertyKind,
}

impl FieldInfo {
    /// The tracks' fields: "rotation.x", "rotation.y", "rotation.z"; "intensity".
    pub fn channel_fields(&self) -> Vec<String> {
        match self.kind {
            PropertyKind::Scalar(_) => vec![self.property.clone()],
            k => k.channels().iter().map(|c| format!("{}.{c}", self.property)).collect(),
        }
    }

    /// "Rotation (Euler)", "Intensity", "Color".
    pub fn label(&self) -> String {
        let last = self.property.rsplit('.').next().unwrap_or(&self.property);
        let mut name = if last.is_empty() { self.component.clone() } else { pretty_name(last) };
        if self.kind == PropertyKind::Euler {
            name.push_str(" (Euler)");
        }
        name
    }
}

/// "Position" for translation (Unity's name), "Shadow Maps Enabled" for shadow_maps_enabled.
pub fn pretty_name(field: &str) -> String {
    if field == "translation" {
        return "Position".into();
    }
    field
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The animatable properties of a component's value (numbers, bools, plain
/// enums, vectors, rotations, colours), down a few levels of structs.
pub fn properties_of(value: &dyn PartialReflect) -> Vec<(String, PropertyKind)> {
    fn walk(v: &dyn PartialReflect, path: &str, depth: usize, out: &mut Vec<(String, PropertyKind)>) {
        if let Some(k) = binding::property_kind(v) {
            out.push((path.to_string(), k));
            return;
        }
        if depth >= 3 {
            return;
        }
        if let bevy::reflect::ReflectRef::Struct(s) = v.reflect_ref() {
            for i in 0..s.field_len() {
                let (Some(name), Some(f)) = (s.name_at(i), s.field_at(i)) else { continue };
                let child = if path.is_empty() { name.to_string() } else { format!("{path}.{name}") };
                walk(f, &child, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(value, "", 0, &mut out);
    out
}

/// Every property of the root's and its children's scene components (Add Property).
pub fn animatable_fields(world: &mut World, root: Entity) -> Vec<FieldInfo> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let scene = world.resource::<SceneComponentRegistry>().clone();
    let mut out = Vec::new();
    let mut stack = vec![root];
    let mut order = Vec::new();
    while let Some(e) = stack.pop() {
        order.push(e);
        if let Some(children) = world.get::<Children>(e) {
            let mut c: Vec<Entity> = children.to_vec();
            c.reverse();
            stack.extend(c);
        }
    }
    for e in order {
        if world.get::<editor_runtime::EditorOnly>(e).is_some() {
            continue;
        }
        let Some(path) = binding::path_from(world, root, e) else { continue };
        if world.get_entity(e).is_err() {
            continue;
        }
        for info in &scene.entries {
            if info.name == "Name" || info.name == "ChildOf" {
                continue;
            }
            let Some(rc) = registry.get(info.type_id).and_then(|r| r.data::<ReflectComponent>()) else { continue };
            let Some(value) = rc.reflect(world.entity(e)) else { continue };
            for (property, kind) in properties_of(value.as_partial_reflect()) {
                out.push(FieldInfo { path: path.clone(), component: info.name.clone(), property, kind });
            }
        }
    }
    out
}

/// The track fields a changed reflect path (`multi_edit::changed_paths`,
/// ".rotation.x", ".color.0.red", "") of a component means: every channel
/// of the vector / rotation / colour it is in, or the number itself.
pub fn fields_for_change(component: &dyn PartialReflect, changed: &str) -> Vec<(String, PropertyKind)> {
    let path = changed.trim_start_matches('.');
    // The prefixes, shortest first: "color", "color.0", "color.0.red".
    let mut cuts: Vec<usize> = path.char_indices().filter(|(i, c)| *i > 0 && (*c == '.' || *c == '[')).map(|(i, _)| i).collect();
    cuts.push(path.len());
    for cut in cuts {
        let prefix = &path[..cut];
        let Some(v) = element(component, prefix) else { break };
        if let Some(kind) = binding::compound_kind(v) {
            return kind.channels().iter().map(|c| (format!("{prefix}.{c}"), kind)).collect();
        }
    }
    match element(component, path).and_then(binding::scalar_kind) {
        Some(k) => vec![(path.to_string(), PropertyKind::Scalar(k))],
        None => Vec::new(),
    }
}

/// A value for an Euler channel near `near` (the same angle, whole turns apart).
pub fn near_angle(value: f32, near: Option<f32>) -> f32 {
    match near {
        Some(n) => value + ((n - value) / 360.0).round() * 360.0,
        None => value,
    }
}

/// The current value of a track's field on an object (the API's "value": "current").
pub fn read_field(world: &World, root: Entity, path: &str, component: &str, field: &str) -> Result<(f32, PropertyKind), String> {
    let target = binding::find_by_path(world, root, path)?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let reg = binding::component_type(&registry, component).ok_or_else(|| format!("no component type '{component}'"))?;
    let rc = reg.data::<ReflectComponent>().ok_or("not a component")?;
    let value = rc.reflect(world.get_entity(target).map_err(|e| e.to_string())?).ok_or_else(|| format!("the object has no {component}"))?;
    let r = resolve_field(value.as_partial_reflect(), field)?;
    let prop = element(value.as_partial_reflect(), &r.property).ok_or("no such field")?;
    let v = binding::read_channel(r.kind, prop, r.channel).ok_or("can't read it")?;
    Ok((v, r.kind))
}

/// Add Property (Unity's): tracks for every channel of a property, each
/// with keys at 0 and at the clip's end holding the current value.
pub fn add_property(world: &mut World, rel: &str, root: Entity, path: &str, component: &str, property: &str) -> Result<Vec<usize>, String> {
    // A channel ("rotation.y") adds its whole property.
    let fields: Vec<String> = {
        let target = binding::find_by_path(world, root, path)?;
        let registry = world.resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        let reg = binding::component_type(&registry, component).ok_or_else(|| format!("no component type '{component}'"))?;
        let rc = reg.data::<ReflectComponent>().ok_or("not a component")?;
        let value = rc.reflect(world.get_entity(target).map_err(|e| e.to_string())?).ok_or_else(|| format!("the object has no {component}"))?;
        let v = value.as_partial_reflect();
        match element(v, property).and_then(binding::property_kind) {
            Some(PropertyKind::Scalar(_)) => vec![property.to_string()],
            Some(kind) => kind.channels().iter().map(|c| format!("{property}.{c}")).collect(),
            None => {
                let r = resolve_field(v, property)?;
                let kind = r.kind;
                if let PropertyKind::Scalar(_) = kind { vec![r.property] } else { kind.channels().iter().map(|c| format!("{}.{c}", r.property)).collect() }
            }
        }
    };
    let short = short_component(world, component);
    let mut values = Vec::new();
    for f in &fields {
        values.push(read_field(world, root, path, component, f)?);
    }
    edit(world, rel, "Add Property", |clip| {
        let mut out = Vec::new();
        let end = clip.length;
        for (f, (v, kind)) in fields.iter().zip(&values) {
            if clip.find_track(path, &short, f).is_some() {
                continue;
            }
            let t = clip.add_track(path, &short, f, kind.stepped());
            clip.set_key(t, 0.0, *v);
            clip.set_key(t, end, *v);
            out.push(t);
        }
        Ok(out)
    })
}

/// A component's short type name as tracks store it ("PointLight").
pub fn short_component(world: &World, name: &str) -> String {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    binding::component_type(&registry, name).map(|r| r.type_info().type_path_table().short_path().to_string()).unwrap_or_else(|| name.trim().to_string())
}

// ---- API ------------------------------------------------------------------------

fn round(x: f32) -> f64 {
    ((x as f64) * 10000.0).round() / 10000.0
}

fn arg_json(a: &EventArgument) -> Value {
    match a {
        EventArgument::None => Value::Null,
        EventArgument::Float(v) => json!(round(*v)),
        EventArgument::Int(v) => json!(v),
        EventArgument::String(s) => json!(s),
    }
}

/// An event argument from JSON: a number (whole: Int, unless argument_type
/// says Float), text, or null.
fn json_arg(v: Option<&Value>, kind: Option<&str>) -> Result<EventArgument, String> {
    let kind = kind.map(|k| k.to_ascii_lowercase());
    Ok(match (v, kind.as_deref()) {
        (None, _) | (Some(Value::Null), _) | (_, Some("none")) => EventArgument::None,
        (Some(v), Some("float")) => EventArgument::Float(v.as_f64().ok_or("argument: a number")? as f32),
        (Some(v), Some("int")) => EventArgument::Int(v.as_i64().ok_or("argument: a whole number")? as i32),
        (Some(v), Some("string")) => EventArgument::String(v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())),
        (Some(Value::String(s)), _) => EventArgument::String(s.clone()),
        (Some(v), _) if v.is_i64() => EventArgument::Int(v.as_i64().unwrap_or(0) as i32),
        (Some(v), _) => EventArgument::Float(v.as_f64().ok_or_else(|| format!("argument: a number or text, got {v}"))? as f32),
    })
}

/// A clip as JSON (what `editor.anim_clip_info` returns, without bindings).
pub fn clip_json(rel: &str, c: &PropertyClip) -> Value {
    let frame = |t: f32| (t * c.frame_rate).round() as i64;
    json!({
        "path": rel,
        "name": c.name,
        "length": round(c.length),
        "frame_rate": round(c.frame_rate),
        "frames": frame(c.length),
        "wrap_mode": format!("{:?}", c.wrap_mode),
        "tracks": c.tracks.iter().enumerate().map(|(i, t)| json!({
            "index": i,
            "path": t.path,
            "component": t.component,
            "field": t.field,
            "label": t.label(),
            "stepped": t.stepped,
            "keys": t.keys.iter().map(|k| json!({
                "time": round(k.time),
                "frame": frame(k.time),
                "value": round(k.value),
                "in_tangent": round(k.in_tangent),
                "out_tangent": round(k.out_tangent),
                "mode": format!("{:?}", k.mode),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "events": c.events.iter().enumerate().map(|(i, e)| json!({
            "index": i,
            "time": round(e.time),
            "frame": frame(e.time),
            "function": e.function,
            "argument": arg_json(&e.argument),
        })).collect::<Vec<_>>(),
    })
}

/// `editor.anim_clip_create {path, root?, length?, fps?, name?, wrap_mode?}`.
pub fn m_anim_clip_create(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    crate::remote::require_project(world)?;
    let rel = clip_path(&p_str(&params, "path").unwrap_or_default())?;
    let name = p_str(&params, "name").unwrap_or_else(|| crate::animator_ops::property_clip_name(&rel).to_string());
    let length = p_f32(&params, "length").unwrap_or(1.0);
    let fps = p_f32(&params, "fps").or_else(|| p_f32(&params, "frame_rate")).unwrap_or(60.0);
    if !(length > 0.0) || !(fps > 0.0) {
        return Err("length and fps must be above 0".into());
    }
    let mut clip = PropertyClip::new(&name, length, fps);
    if let Some(w) = p_str(&params, "wrap_mode") {
        clip.wrap_mode = WrapMode::parse(&w).ok_or_else(|| format!("wrap_mode: Once, Loop, PingPong or ClampForever, not '{w}'"))?;
    }
    let root = match p(&params, "root").or_else(|| p(&params, "entity")) {
        Some(v) => Some(resolve_entity(world, v)?),
        None => None,
    };
    create_file(world, &rel, &clip)?;
    if let Some(e) = root {
        attach_to(world, e, &rel)?;
    }
    set_status(world, format!("Created {rel}"));
    let mut out = clip_json(&rel, &clip);
    out["root"] = json!(root.map(|e| crate::ops::entity_label(world, e)));
    Ok(out)
}

/// The track an op names: `track` (index) or path + component + field.
fn op_track(clip: &PropertyClip, op: &Value) -> Result<usize, String> {
    if let Some(i) = op.get("track").and_then(Value::as_u64) {
        let i = i as usize;
        return if i < clip.tracks.len() { Ok(i) } else { Err(format!("no track {i} (the clip has {})", clip.tracks.len())) };
    }
    let path = op.get("object").or_else(|| op.get("path")).and_then(Value::as_str).unwrap_or("");
    let component = op.get("component").and_then(Value::as_str).ok_or("give 'track' (index) or 'component' and 'field'")?;
    let field = op.get("field").and_then(Value::as_str).ok_or("give 'field'")?;
    clip.find_track(path, component, field).ok_or_else(|| format!("no track {component}.{field} on '{path}'"))
}

/// The key an op names in a track: `key` (index) or `time` / `frame`.
fn op_key(clip: &PropertyClip, track: usize, op: &Value) -> Result<usize, String> {
    let t = &clip.tracks[track];
    if let Some(i) = op.get("key").and_then(Value::as_u64) {
        let i = i as usize;
        return if i < t.keys.len() { Ok(i) } else { Err(format!("no key {i} in track {track}")) };
    }
    let time = op_time(clip, op).ok_or("give 'key' (index), 'time' or 'frame'")?;
    t.key_at(time, clip.frame_time() * 0.5).ok_or_else(|| format!("track {track} has no key at {time} s"))
}

fn op_time(clip: &PropertyClip, op: &Value) -> Option<f32> {
    op.get("time").and_then(Value::as_f64).map(|t| t as f32).or_else(|| op.get("frame").and_then(Value::as_f64).map(|f| f as f32 / clip.frame_rate))
}

/// One op of `editor.anim_clip_edit` on the clip (`root` resolves fields
/// and "current" values).
fn apply_op(world: &mut World, clip: &mut PropertyClip, root: Option<Entity>, op: &Value) -> Result<Value, String> {
    let name = op.get("op").and_then(Value::as_str).ok_or("each op needs 'op'")?;
    let s = |k: &str| op.get(k).and_then(Value::as_str).map(str::to_string);
    match name {
        "add_track" | "set_key" => {
            let path = s("object").or_else(|| s("path")).unwrap_or_default();
            let (track, created) = match op_track(clip, op) {
                Ok(t) => (t, false),
                Err(_) if op.get("track").is_none() => {
                    let component = s("component").ok_or("give 'component'")?;
                    let field = s("field").ok_or("give 'field'")?;
                    let (stepped, component) = match root {
                        Some(r) => {
                            let (_, kind) = read_field(world, r, &path, &component, &field)?;
                            (kind.stepped(), short_component(world, &component))
                        }
                        None => (op.get("stepped").and_then(Value::as_bool).unwrap_or(false), component),
                    };
                    (clip.add_track(&path, &component, &field, stepped), true)
                }
                Err(e) => return Err(e),
            };
            if name == "add_track" {
                return Ok(json!({ "track": track, "created": created }));
            }
            let time = op_time(clip, op).ok_or("set_key: give 'time' (seconds) or 'frame'")?;
            let t = clip.tracks[track].clone();
            let value = match op.get("value") {
                Some(Value::String(v)) if v == "current" => {
                    let r = root.ok_or("'value': 'current' needs 'entity' (the animated object)")?;
                    read_field(world, r, &t.path, &t.component, &t.field)?.0
                }
                Some(Value::Bool(b)) => {
                    if *b {
                        1.0
                    } else {
                        0.0
                    }
                }
                Some(v) => v.as_f64().ok_or_else(|| format!("'value' must be a number, true / false or \"current\", got {v}"))? as f32,
                None => return Err("set_key: give 'value'".into()),
            };
            let key = clip.set_key(track, time, value).ok_or("could not set the key")?;
            if let Some(m) = s("tangent").or_else(|| s("mode")) {
                let mode = TangentMode::parse(&m).ok_or_else(|| format!("tangent: Auto, Free, Linear, Constant or Broken, not '{m}'"))?;
                clip.set_tangent(track, key, mode, op.get("in").and_then(Value::as_f64).map(|x| x as f32), op.get("out").and_then(Value::as_f64).map(|x| x as f32));
            }
            Ok(json!({ "track": track, "key": key }))
        }
        "remove_track" => {
            let track = op_track(clip, op)?;
            clip.tracks.remove(track);
            Ok(json!({ "removed": track }))
        }
        "remove_key" => {
            let track = op_track(clip, op)?;
            let key = op_key(clip, track, op)?;
            clip.remove_key(track, key);
            Ok(json!({ "track": track, "removed": key }))
        }
        "move_key" => {
            let track = op_track(clip, op)?;
            let key = op_key(clip, track, op)?;
            let k = clip.tracks[track].keys[key];
            let to = op.get("to_time").and_then(Value::as_f64).map(|t| t as f32).or_else(|| op.get("to_frame").and_then(Value::as_f64).map(|f| f as f32 / clip.frame_rate)).unwrap_or(k.time);
            let dv = op.get("value").and_then(Value::as_f64).map_or(0.0, |v| v as f32 - k.value);
            clip.move_keys(&[(track, key)], to - k.time, dv);
            Ok(json!({ "track": track }))
        }
        "set_tangent" => {
            let track = op_track(clip, op)?;
            let key = op_key(clip, track, op)?;
            let m = s("mode").ok_or("set_tangent: give 'mode'")?;
            let mode = TangentMode::parse(&m).ok_or_else(|| format!("mode: Auto, Free, Linear, Constant or Broken, not '{m}'"))?;
            clip.set_tangent(track, key, mode, op.get("in").and_then(Value::as_f64).map(|x| x as f32), op.get("out").and_then(Value::as_f64).map(|x| x as f32));
            Ok(json!({ "track": track, "key": key }))
        }
        "add_event" => {
            let time = op_time(clip, op).ok_or("add_event: give 'time' or 'frame'")?;
            let function = s("function").filter(|f| !f.trim().is_empty()).ok_or("add_event: give 'function'")?;
            let arg = json_arg(op.get("argument"), op.get("argument_type").and_then(Value::as_str))?;
            Ok(json!({ "event": clip.add_event(time, &function, arg) }))
        }
        "remove_event" => {
            let i = op.get("index").or_else(|| op.get("event")).and_then(Value::as_u64).ok_or("remove_event: give 'index'")? as usize;
            if i >= clip.events.len() {
                return Err(format!("no event {i}"));
            }
            clip.events.remove(i);
            Ok(json!({ "removed": i }))
        }
        "set_event" => {
            let i = op.get("index").or_else(|| op.get("event")).and_then(Value::as_u64).ok_or("set_event: give 'index'")? as usize;
            let snapped_time = op_time(clip, op).map(|t| clip.snap(t.max(0.0)));
            let e = clip.events.get_mut(i).ok_or_else(|| format!("no event {i}"))?;
            if let Some(t) = snapped_time {
                e.time = t;
            }
            if let Some(f) = s("function") {
                e.function = f;
            }
            if op.get("argument").is_some() || op.get("argument_type").is_some() {
                e.argument = json_arg(op.get("argument"), op.get("argument_type").and_then(Value::as_str))?;
            }
            clip.refresh();
            Ok(json!({ "event": i }))
        }
        "set_settings" => {
            if let Some(n) = s("name") {
                clip.name = n;
            }
            if let Some(l) = op.get("length").and_then(Value::as_f64) {
                if l <= 0.0 {
                    return Err("length must be above 0".into());
                }
                clip.length = l as f32;
            }
            if let Some(f) = op.get("frame_rate").or_else(|| op.get("fps")).and_then(Value::as_f64) {
                if f <= 0.0 {
                    return Err("frame_rate must be above 0".into());
                }
                clip.frame_rate = f as f32;
            }
            if let Some(w) = s("wrap_mode") {
                clip.wrap_mode = WrapMode::parse(&w).ok_or_else(|| format!("wrap_mode: Once, Loop, PingPong or ClampForever, not '{w}'"))?;
            }
            Ok(json!({}))
        }
        other => Err(format!(
            "unknown op '{other}' (add_track, set_key, remove_key, move_key, set_tangent, remove_track, add_event, remove_event, set_event, set_settings, add_property)"
        )),
    }
}

/// `editor.anim_clip_edit {path, ops, entity?, label?}`: the ops in order, one undo step (all or none).
pub fn m_anim_clip_edit(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    crate::remote::require_project(world)?;
    let rel = clip_path(&p_str(&params, "path").unwrap_or_default())?;
    let ops = p(&params, "ops").and_then(Value::as_array).cloned().ok_or("give 'ops': a list of {op: ...}")?;
    let root = match p(&params, "entity").or_else(|| p(&params, "root")) {
        Some(v) => Some(resolve_entity(world, v)?),
        None => None,
    };
    let label = p_str(&params, "label").unwrap_or_else(|| format!("Edit {}", crate::animator_ops::property_clip_name(&rel)));
    let mut clip = current(world, &rel)?;
    let before = clip.clone();
    let mut results = Vec::new();
    // Add Property makes keys from the object's values: a call of its own.
    if ops.iter().any(|op| op.get("op").and_then(Value::as_str) == Some("add_property")) {
        if ops.len() != 1 {
            return Err("add_property must be the only op of its call (it reads the object's values)".into());
        }
        return add_property_op(world, &rel, root, &ops[0]);
    }
    for (i, op) in ops.iter().enumerate() {
        results.push(apply_op(world, &mut clip, root, op).map_err(|e| format!("op {i} ({}): {e}", op.get("op").and_then(Value::as_str).unwrap_or("?")))?);
    }
    if clip != before {
        let text_before = file_text(world, &rel);
        write(world, &rel, clip.clone(), text_before, &label)?;
    }
    let mut out = clip_json(&rel, &clip);
    out["results"] = json!(results);
    Ok(out)
}

fn add_property_op(world: &mut World, rel: &str, root: Option<Entity>, op: &Value) -> Result<Value, String> {
    let root = root.ok_or("add_property needs 'entity' (the animated object)")?;
    let path = op.get("object").or_else(|| op.get("path")).and_then(Value::as_str).unwrap_or("");
    let component = op.get("component").and_then(Value::as_str).ok_or("add_property: give 'component'")?;
    let property = op.get("field").or_else(|| op.get("property")).and_then(Value::as_str).ok_or("add_property: give 'field' (e.g. 'rotation' or 'intensity')")?;
    let tracks = add_property(world, rel, root, path, component, property)?;
    let clip = current(world, rel)?;
    let mut out = clip_json(rel, &clip);
    out["results"] = json!([{ "tracks": tracks }]);
    Ok(out)
}

/// `editor.anim_clip_info {path, entity?, time?, open?}`.
pub fn m_anim_clip_info(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    crate::remote::require_project(world)?;
    let rel = clip_path(&p_str(&params, "path").unwrap_or_default())?;
    let clip = current(world, &rel)?;
    let mut out = clip_json(&rel, &clip);
    let root = match p(&params, "entity").or_else(|| p(&params, "root")) {
        Some(v) => Some(resolve_entity(world, v)?),
        None => None,
    };
    if let Some(root) = root {
        let time = p_f32(&params, "time");
        let b = editor_runtime::property_clip::RootBindings::build(world, root, &[(rel.as_str(), &clip)]);
        let bound = b.clip(&rel).unwrap_or_default();
        let rows: Vec<Value> = clip
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let hit = bound.iter().find(|bt| bt.track == i);
                let prefix = format!("{rel}: {}: ", t.label());
                let error = b.problems.iter().find_map(|pr| pr.strip_prefix(&prefix));
                json!({
                    "track": i,
                    "bound": hit.is_some(),
                    "target": hit.map(|bt| crate::ops::entity_label(world, b.bindings[bt.binding].target)),
                    "current": hit.and_then(|bt| b.bindings[bt.binding].read(world, bt.channel)).map(round),
                    "sampled": time.and_then(|tm| t.sample(tm)).map(round),
                    "error": error,
                })
            })
            .collect();
        out["bindings"] = json!(rows);
        out["problems"] = json!(b.problems);
        out["entity"] = json!(crate::ops::entity_label(world, root));
        out["clips_of_entity"] = json!(clips_of(world, root));
        out["fields"] = json!(
            animatable_fields(world, root)
                .iter()
                .map(|f| json!({ "object": f.path, "component": f.component, "property": f.property, "kind": f.kind.name(), "tracks": f.channel_fields() }))
                .collect::<Vec<_>>()
        );
        if p_bool(&params, "open").unwrap_or(false) {
            crate::ui::animation_window::open(world, Some(root), Some(&rel));
        }
    } else if p_bool(&params, "open").unwrap_or(false) {
        crate::ui::animation_window::open(world, None, Some(&rel));
    }
    if let Some(drawn) = crate::ui::animation_window::drawn_json(world, &rel) {
        out["window"] = drawn;
    }
    Ok(out)
}

/// The preview as JSON (`editor.anim_preview`'s answer).
fn preview_json(world: &World) -> Value {
    let Some(s) = crate::anim_preview::session(world) else {
        return json!({ "previewing": false });
    };
    let clip = world.get_resource::<ClipDocs>().and_then(|d| d.docs.get(&s.clip)).map(|d| &d.clip);
    let frame_rate = clip.map_or(60.0, |c| c.frame_rate);
    let b = s.bindings();
    let values: Vec<Value> = b
        .clip(&s.clip)
        .unwrap_or_default()
        .iter()
        .map(|bt| {
            let label = clip.and_then(|c| c.tracks.get(bt.track)).map(|t| t.label()).unwrap_or_default();
            json!({ "track": bt.track, "label": label, "value": b.bindings[bt.binding].read(world, bt.channel).map(round) })
        })
        .collect();
    json!({
        "previewing": true,
        "root": crate::ops::entity_label(world, s.root),
        "clip": s.clip,
        "time": round(s.time),
        "frame": (s.time * frame_rate).round() as i64,
        "recording": s.recording,
        "playing": s.playing,
        "values": values,
        "problems": s.problems(),
    })
}

/// `editor.anim_preview {entity, clip?, time? | frame?, record?, play?, stop?, open?}`.
pub fn m_anim_preview(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    crate::remote::require_project(world)?;
    if p_bool(&params, "stop").unwrap_or(false) {
        crate::anim_preview::stop(world);
        return Ok(preview_json(world));
    }
    let given = match p(&params, "entity").or_else(|| p(&params, "root")) {
        Some(v) => resolve_entity(world, v)?,
        None => match crate::anim_preview::session(world) {
            Some(s) => s.root,
            None => return Err("give 'entity': the animated object (with an Animation, or an Animator whose states play property clips)".into()),
        },
    };
    let root = animated_root(world, given);
    let clip = match p_str(&params, "clip") {
        Some(c) => clip_path(&c)?,
        None => match crate::anim_preview::session(world).filter(|s| s.root == root) {
            Some(s) => s.clip.clone(),
            None => clips_of(world, root)
                .into_iter()
                .next()
                .ok_or_else(|| format!("{} has no property clip: give 'clip'", crate::ops::entity_label(world, root)))?,
        },
    };
    let c = current(world, &clip)?;
    let time = p_f32(&params, "time")
        .or_else(|| p_f32(&params, "frame").map(|f| f / c.frame_rate))
        .or_else(|| crate::anim_preview::session(world).filter(|s| s.root == root && s.clip == clip).map(|s| s.time))
        .unwrap_or(0.0);
    crate::anim_preview::start(world, root, &clip, c.snap(time.max(0.0)))?;
    if let Some(r) = p_bool(&params, "record") {
        crate::anim_preview::set_recording(world, r)?;
    }
    if let Some(on) = p_bool(&params, "play") {
        crate::anim_preview::set_playing(world, on);
    }
    if p_bool(&params, "open").unwrap_or(false) {
        crate::ui::animation_window::open(world, Some(root), Some(&clip));
    }
    Ok(preview_json(world))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_paths_become_track_fields() {
        let t = Transform::default();
        let f = |p: &str| fields_for_change(t.as_partial_reflect(), p).into_iter().map(|(f, _)| f).collect::<Vec<_>>();
        assert_eq!(f(".rotation.y"), ["rotation.x", "rotation.y", "rotation.z"]);
        assert_eq!(f(".translation.x"), ["translation.x", "translation.y", "translation.z"]);
        let l = PointLight::default();
        let g = |p: &str| fields_for_change(l.as_partial_reflect(), p).into_iter().map(|(f, _)| f).collect::<Vec<_>>();
        assert_eq!(g(".intensity"), ["intensity"]);
        assert_eq!(g(".color.0.red"), ["color.r", "color.g", "color.b", "color.a"]);
        let v = Visibility::Hidden;
        assert_eq!(fields_for_change(v.as_partial_reflect(), "").into_iter().map(|(f, _)| f).collect::<Vec<_>>(), [""]);
        assert_eq!(near_angle(10.0, Some(355.0)), 370.0);
        assert_eq!(near_angle(-90.0, None), -90.0);
    }

    #[test]
    fn properties_are_listed() {
        let t = Transform::default();
        let props = properties_of(t.as_partial_reflect());
        let names: Vec<&str> = props.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(names, ["translation", "rotation", "scale"]);
        assert_eq!(props[1].1, PropertyKind::Euler);
        let l = PointLight::default();
        let props = properties_of(l.as_partial_reflect());
        assert!(props.iter().any(|(p, k)| p == "intensity" && *k == PropertyKind::Scalar(binding::ScalarKind::F32)));
        assert!(props.iter().any(|(p, k)| p == "color" && *k == PropertyKind::Color));
        let info = FieldInfo { path: String::new(), component: "Transform".into(), property: "rotation".into(), kind: PropertyKind::Euler };
        assert_eq!(info.channel_fields(), ["rotation.x", "rotation.y", "rotation.z"]);
        assert_eq!(clip_path("animations/door").unwrap(), "animations/door.anim.ron");
        assert_eq!(clip_path("animations\\door.anim.ron").unwrap(), "animations/door.anim.ron");
        assert!(clip_path("../x").is_err());
    }

    #[test]
    fn edit_ops_apply_in_order() {
        let mut world = World::new();
        let mut clip = PropertyClip::new("door", 1.0, 30.0);
        let ops = [
            json!({"op": "set_key", "component": "Transform", "field": "rotation.y", "time": 0.0, "value": 0.0}),
            json!({"op": "set_key", "track": 0, "frame": 30, "value": 90.0, "tangent": "linear"}),
            json!({"op": "set_tangent", "track": 0, "time": 0.0, "mode": "Constant"}),
            json!({"op": "add_event", "time": 0.5, "function": "Creak", "argument": 2}),
            json!({"op": "set_settings", "wrap_mode": "PingPong", "length": 2.0}),
            json!({"op": "move_key", "track": 0, "key": 1, "to_frame": 45}),
        ];
        for op in &ops {
            apply_op(&mut world, &mut clip, None, op).unwrap();
        }
        assert_eq!(clip.tracks.len(), 1);
        assert_eq!(clip.tracks[0].keys[0].mode, TangentMode::Constant);
        assert_eq!(clip.tracks[0].keys[1].time, 1.5);
        assert_eq!(clip.events[0].argument, EventArgument::Int(2));
        assert_eq!((clip.wrap_mode, clip.length), (WrapMode::PingPong, 2.0));
        assert!(apply_op(&mut world, &mut clip, None, &json!({"op": "remove_key", "track": 0, "time": 0.7})).unwrap_err().contains("no key"));
        assert!(apply_op(&mut world, &mut clip, None, &json!({"op": "explode"})).unwrap_err().contains("unknown op"));
        apply_op(&mut world, &mut clip, None, &json!({"op": "remove_key", "track": 0, "frame": 0})).unwrap();
        assert_eq!(clip.tracks[0].keys.len(), 1);
    }
}
