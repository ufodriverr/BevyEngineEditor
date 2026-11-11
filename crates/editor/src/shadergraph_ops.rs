//! Shader Graph files in the editor (Unity's Shader Graph): the open graphs,
//! their edits, Save, and the `editor.shadergraph_*` API.
//!
//! The graph itself (file format, node library, WGSL generation, the edit
//! operations) lives in `editor_shaders::graph`; this module keeps one
//! [`GraphDoc`] per open file: the graph as edited (maybe unsaved), as saved,
//! an undo stack, and the WGSL generated from it. Every edit (the Shader
//! Graph window's and `editor.shadergraph_edit`'s) goes through [`edit`],
//! which applies `graph::ops`, regenerates the WGSL once and puts it in the
//! loaded shader asset, so the Main Preview and the objects using the graph
//! show unsaved edits at once (Bevy recompiles the pipelines). Save writes
//! the file (which a built game uses) and moves the per-object property
//! values of objects using the graph to the new slots.

use std::collections::HashMap;

use bevy::prelude::*;
use bevy::shader::Shader;
use editor_shaders::ShaderMaterial;
use editor_shaders::graph::{
    self, GraphError, GraphOp, Lighting, PropertyType, ShaderGraph, SurfaceType, codegen, nodes, ops,
};
use serde_json::{Value, json};

use crate::state::{EditorState, set_status};

/// How many edits a graph's undo keeps.
const MAX_UNDO: usize = 100;

pub fn plugin(app: &mut App) {
    app.init_resource::<GraphDocs>()
        .add_message::<ShaderGraphChanged>()
        .add_systems(Update, (follow_shader_events, push_pending_drafts))
        // The window's node previews (camera activity: with the editor's other preview cameras).
        .add_systems(crate::game_screen::EditorUpdate, crate::ui::shader_graph_window::update_node_previews);
}

/// An open graph changed (an edit, undo / redo, revert, or its file changed
/// on disk): what shows it again (node previews) follows this message.
#[derive(Message, Clone, Debug)]
pub struct ShaderGraphChanged {
    /// The graph, relative to assets/.
    pub rel: String,
}

/// One open Shader Graph file.
pub struct GraphDoc {
    /// The graph as edited (what the window shows).
    pub graph: ShaderGraph,
    /// The graph as the file has it.
    pub saved: ShaderGraph,
    undo: Vec<(String, ShaderGraph)>,
    redo: Vec<(String, ShaderGraph)>,
    /// An edit that goes on over several frames (a value being dragged):
    /// further edits with the same key join its undo step.
    group: Option<String>,
    /// The WGSL of `graph`, or why there is none.
    pub compiled: Result<codegen::Generated, GraphError>,
    /// What naga says about the generated graph code.
    pub check: Option<GraphError>,
    /// The new WGSL waits for the mouse button to be let go before it goes
    /// to the shader asset (a drag recompiles once, at the end).
    pending: bool,
    /// Keeps the shader asset loaded while the graph is open.
    _handle: Handle<Shader>,
    /// And its Alpha Clipping shader (`#prepass`), so unsaved edits reach it too.
    _prepass_handle: Handle<Shader>,
}

impl GraphDoc {
    pub fn dirty(&self) -> bool {
        self.graph != self.saved
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|(l, _)| l.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|(l, _)| l.as_str())
    }

    /// The first problem: a generation error, else naga's.
    pub fn error(&self) -> Option<&GraphError> {
        self.compiled.as_ref().err().or(self.check.as_ref())
    }

    fn recompile(&mut self, rel: &str) {
        self.compiled = graph::generate(&self.graph, rel);
        self.check = self.compiled.as_ref().ok().and_then(|g| codegen::validate(g).err());
    }
}

/// The open Shader Graph files, by path relative to assets/.
#[derive(Resource, Default)]
pub struct GraphDocs {
    pub docs: HashMap<String, GraphDoc>,
}

impl GraphDocs {
    /// A file was just made at `rel` where there was none: a document still
    /// open under that path belongs to a file that is gone (deleted, moved
    /// away), so it is closed. Kept, it would be taken for the new file:
    /// the window showed the old graph, and the next edit saved it over the
    /// new one. True when there was such a document.
    pub fn close_replaced(&mut self, rel: &str) -> bool {
        self.docs.remove(&normalize(rel)).is_some()
    }
}

pub fn normalize(rel: &str) -> String {
    rel.trim().replace('\\', "/").trim_start_matches('/').to_string()
}

/// A path given to the API: relative to assets/, ".shadergraph.ron" added when missing.
pub fn graph_path(rel: &str) -> Result<String, String> {
    let rel = normalize(rel);
    let rel = rel.strip_prefix("assets/").unwrap_or(&rel).to_string();
    if rel.is_empty() {
        return Err("missing 'path' (e.g. 'shaders/glow.shadergraph.ron')".into());
    }
    if graph::is_graph_file(&rel) {
        Ok(rel)
    } else if rel.to_ascii_lowercase().ends_with(".wgsl") || rel.contains(".ron") {
        Err(format!("'{rel}' is not a Shader Graph (*.shadergraph.ron)"))
    } else {
        Ok(format!("{rel}.{}", graph::GRAPH_EXTENSION))
    }
}

/// Open `rel` (read the file) if it isn't yet.
pub fn ensure_open(world: &mut World, rel: &str) -> Result<(), String> {
    let rel = normalize(rel);
    if world.get_resource::<GraphDocs>().is_some_and(|d| d.docs.contains_key(&rel)) {
        return Ok(());
    }
    let path = crate::project_ops::assets_dir(world)?.join(&rel);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("can't read assets/{rel}: {e}"))?;
    let graph = ShaderGraph::from_ron(&text).map_err(|e| format!("assets/{rel} is not a valid Shader Graph: {e}"))?;
    let handle = world.resource::<AssetServer>().load::<Shader>(rel.clone());
    let prepass_handle = world.resource::<AssetServer>().load::<Shader>(editor_shaders::docs::graph_prepass_path(&rel));
    let mut doc = GraphDoc {
        saved: graph.clone(),
        graph,
        undo: Vec::new(),
        redo: Vec::new(),
        group: None,
        compiled: Err(GraphError::new("not generated yet")),
        check: None,
        pending: false,
        _handle: handle,
        _prepass_handle: prepass_handle,
    };
    doc.recompile(&rel);
    world.get_resource_or_insert_with(GraphDocs::default).docs.insert(rel, doc);
    Ok(())
}

/// The graph of `rel` now: the open one (with unsaved edits), else the file.
pub fn graph_now(world: &World, rel: &str) -> Option<ShaderGraph> {
    let rel = normalize(rel);
    if let Some(doc) = world.get_resource::<GraphDocs>().and_then(|d| d.docs.get(&rel)) {
        return Some(doc.graph.clone());
    }
    let dir = world.resource::<EditorState>().mode.assets_dir()?;
    ShaderGraph::from_ron(&std::fs::read_to_string(dir.join(&rel)).ok()?).ok()
}

/// Change the graph `rel` with `f` (on a copy: an error changes nothing),
/// as one undo step called `label`. `group`: an edit that goes on (a value
/// being dragged) joins the previous step with the same key.
pub fn edit_with<T>(
    world: &mut World,
    rel: &str,
    label: &str,
    group: Option<&str>,
    f: impl FnOnce(&mut ShaderGraph) -> Result<T, String>,
) -> Result<T, String> {
    let rel = normalize(rel);
    ensure_open(world, &rel)?;
    let mut docs = world.resource_mut::<GraphDocs>();
    let doc = docs.docs.get_mut(&rel).ok_or("not open")?;
    let mut edited = doc.graph.clone();
    let out = f(&mut edited)?;
    if edited == doc.graph {
        return Ok(out);
    }
    let joins = group.is_some() && doc.group.as_deref() == group;
    if !joins {
        let before = std::mem::replace(&mut doc.graph, edited);
        doc.undo.push((label.to_string(), before));
        if doc.undo.len() > MAX_UNDO {
            doc.undo.remove(0);
        }
    } else {
        doc.graph = edited;
    }
    doc.group = group.map(str::to_string);
    doc.redo.clear();
    doc.recompile(&rel);
    doc.pending = true;
    world.write_message(ShaderGraphChanged { rel });
    Ok(out)
}

/// Apply edits to `rel` (one undo step); returns what each created.
pub fn edit(world: &mut World, rel: &str, ops_list: &[GraphOp], group: Option<&str>) -> Result<Vec<Vec<String>>, String> {
    let label = ops_list.first().map_or("Edit", |o| o.label());
    edit_with(world, rel, label, group, |g| ops::apply_all(g, ops_list))
}

/// An ongoing edit ended (the value field was let go): the next edit is a new step.
pub fn end_group(world: &mut World, rel: &str) {
    if let Some(mut docs) = world.get_resource_mut::<GraphDocs>()
        && let Some(doc) = docs.docs.get_mut(&normalize(rel))
    {
        doc.group = None;
    }
}

pub fn undo(world: &mut World, rel: &str) -> Result<String, String> {
    step(world, rel, true)
}

pub fn redo(world: &mut World, rel: &str) -> Result<String, String> {
    step(world, rel, false)
}

fn step(world: &mut World, rel: &str, back: bool) -> Result<String, String> {
    let rel = normalize(rel);
    let mut docs = world.resource_mut::<GraphDocs>();
    let doc = docs.docs.get_mut(&rel).ok_or("the graph is not open")?;
    let (from, to) = if back { (&mut doc.undo, &mut doc.redo) } else { (&mut doc.redo, &mut doc.undo) };
    let (label, graph) = from.pop().ok_or(if back { "nothing to undo" } else { "nothing to redo" })?;
    let current = std::mem::replace(&mut doc.graph, graph);
    to.push((label.clone(), current));
    doc.group = None;
    doc.recompile(&rel);
    doc.pending = true;
    world.write_message(ShaderGraphChanged { rel });
    Ok(label)
}

/// Put the graph's current WGSL into its loaded shader asset (objects and
/// the preview using the file show it; Bevy recompiles their pipelines).
pub fn push_draft(world: &mut World, rel: &str) {
    let rel = normalize(rel);
    let drafts = {
        let Some(mut docs) = world.get_resource_mut::<GraphDocs>() else { return };
        let Some(doc) = docs.docs.get_mut(&rel) else { return };
        doc.pending = false;
        doc.compiled.as_ref().ok().map(|g| (g.wgsl.clone(), g.prepass_wgsl.clone()))
    };
    let Some((wgsl, prepass)) = drafts else { return };
    // The graph's shader, and its Alpha Clipping shader (`<rel>#prepass`).
    let prepass_path = editor_shaders::docs::graph_prepass_path(&rel);
    for (path, source) in [(rel.clone(), wgsl), (prepass_path, prepass)] {
        let Some(handle) = world.resource::<AssetServer>().get_handle::<Shader>(path.clone()) else { continue };
        let mut shaders = world.resource_mut::<Assets<Shader>>();
        if shaders.get(&handle).is_none_or(|s| !source_is(s, &source)) {
            let _ = shaders.insert(handle.id(), Shader::from_wgsl(source, path));
        }
    }
    // The preview object takes the property defaults again.
    crate::asset_preview::refresh(world);
}

fn source_is(shader: &Shader, wgsl: &str) -> bool {
    matches!(&shader.source, bevy::shader::Source::Wgsl(src) if src.as_ref() == wgsl)
}

/// Edits wait for the mouse button to be let go (a drag on a value is one
/// recompile); then their WGSL goes to the shader asset.
fn push_pending_drafts(world: &mut World) {
    let Some(docs) = world.get_resource::<GraphDocs>() else { return };
    let pending: Vec<String> = docs.docs.iter().filter(|(_, d)| d.pending).map(|(k, _)| k.clone()).collect();
    if pending.is_empty() || world.resource::<ButtonInput<MouseButton>>().get_pressed().next().is_some() {
        return;
    }
    for rel in pending {
        push_draft(world, &rel);
    }
}

/// The shader asset of an open graph was (re)loaded: a reload of the file
/// brings the unsaved edits back into it; a file changed outside the window
/// (another program, git) is read again when the graph has no unsaved edits.
fn follow_shader_events(
    mut events: MessageReader<AssetEvent<Shader>>,
    server: Res<AssetServer>,
    mut shaders: ResMut<Assets<Shader>>,
    docs: Option<ResMut<GraphDocs>>,
    state: Res<EditorState>,
    mut changed: MessageWriter<ShaderGraphChanged>,
) {
    let Some(mut docs) = docs else { return };
    for ev in events.read() {
        let (AssetEvent::LoadedWithDependencies { id } | AssetEvent::Modified { id }) = ev else { continue };
        let Some(path) = server.get_path(*id) else { continue };
        let rel = path.path().to_string_lossy().replace('\\', "/");
        // The graph's own shader, or its Alpha Clipping shader (`#prepass`).
        let prepass = match path.label() {
            None => false,
            Some(graph::PREPASS_LABEL) => true,
            Some(_) => continue,
        };
        let Some(doc) = docs.docs.get_mut(&rel) else { continue };
        if doc.dirty() {
            if let Ok(g) = &doc.compiled {
                let (draft, name) = if prepass {
                    (&g.prepass_wgsl, editor_shaders::docs::graph_prepass_path(&rel))
                } else {
                    (&g.wgsl, rel.clone())
                };
                if shaders.get(*id).is_some_and(|s| !source_is(s, draft)) {
                    let _ = shaders.insert(*id, Shader::from_wgsl(draft.clone(), name));
                }
            }
        } else if !prepass
            && let Some(dir) = state.mode.assets_dir()
            && let Ok(text) = std::fs::read_to_string(dir.join(&rel))
            && let Ok(g) = ShaderGraph::from_ron(&text)
            && g != doc.saved
        {
            doc.graph = g.clone();
            doc.saved = g;
            doc.recompile(&rel);
            changed.write(ShaderGraphChanged { rel: rel.clone() });
        }
    }
}

/// Write the graph to its file. Objects using it keep their property values
/// (moved to the properties' new slots); new properties, and the ones still
/// at their old default, get the new default.
pub fn save(world: &mut World, rel: &str) -> Result<String, String> {
    let rel = normalize(rel);
    let (graph, saved) = {
        let docs = world.resource::<GraphDocs>();
        let doc = docs.docs.get(&rel).ok_or("the graph is not open")?;
        (doc.graph.clone(), doc.saved.clone())
    };
    let path = crate::project_ops::assets_dir(world)?.join(&rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, graph.to_ron()).map_err(|e| format!("can't write assets/{rel}: {e}"))?;
    if let Some(doc) = world.resource_mut::<GraphDocs>().docs.get_mut(&rel) {
        doc.saved = graph.clone();
        doc.group = None;
    }
    push_draft(world, &rel);
    let moved = follow_properties(world, &rel, &saved, &graph);
    if moved > 0 {
        crate::history::commit(world, "Shader Graph properties");
    }
    crate::ui::request(world, crate::ui::UiRequest::FilesChanged(vec![path]));
    set_status(world, format!("Saved {rel}"));
    Ok(rel)
}

/// Undo the unsaved edits.
pub fn revert(world: &mut World, rel: &str) -> Result<(), String> {
    let rel = normalize(rel);
    let saved = world.resource::<GraphDocs>().docs.get(&rel).map(|d| d.saved.clone()).ok_or("not open")?;
    edit_with(world, &rel, "Revert", None, |g| {
        *g = saved;
        Ok(())
    })?;
    push_draft(world, &rel);
    Ok(())
}

/// Objects whose ShaderMaterial uses `rel`: their property values move from
/// the `old` graph's slots to the `new` one's. Returns how many changed.
fn follow_properties(world: &mut World, rel: &str, old: &ShaderGraph, new: &ShaderGraph) -> usize {
    let (Ok(old_slots), Ok(new_slots)) = (codegen::allocate_slots(&old.properties), codegen::allocate_slots(&new.properties)) else {
        return 0;
    };
    let mut q = world.query::<(Entity, &ShaderMaterial)>();
    let users: Vec<Entity> = q.iter(world).filter(|(_, sm)| normalize(&sm.shader) == rel).map(|(e, _)| e).collect();
    let mut changed = 0;
    for e in users {
        let Some(sm) = world.get::<ShaderMaterial>(e).cloned() else { continue };
        let mut next = sm.clone();
        for (p, slot) in new.properties.iter().zip(&new_slots) {
            let before = old.properties.iter().zip(&old_slots).find(|(q, _)| q.reference == p.reference);
            if let graph::Slot::Texture(index) = slot.slot {
                // The object's own texture stays (moved to the new slot); one
                // still at the old default takes the new default.
                let own = before.and_then(|(q, s)| match s.slot {
                    graph::Slot::Texture(old_index) if q.kind == PropertyType::Texture2D => {
                        Some(graph::read_texture(&sm, old_index)).filter(|t| *t != q.texture)
                    }
                    _ => None,
                });
                graph::write_texture(&mut next, index, own.as_deref().unwrap_or(&p.texture));
                continue;
            }
            let value = match before {
                // Same type: keep the object's value unless it still had the old default.
                Some((q, s)) if std::mem::discriminant(&q.kind) == std::mem::discriminant(&p.kind) => {
                    let v = graph::read_slot(&sm, q, &s.slot);
                    let at_default = v.iter().zip(&q.default).take(p.kind.dims().max(1) as usize).all(|(a, b)| (a - b).abs() < 1e-4);
                    if at_default { p.default } else { v }
                }
                _ => p.default,
            };
            graph::write_slot(&mut next, p, &slot.slot, value);
        }
        if next != sm
            && let Some(mut target) = world.get_mut::<ShaderMaterial>(e)
        {
            *target = next;
            changed += 1;
        }
    }
    changed
}

/// Use the shader `rel` on `entity` (as `editor_shaders::apply_shader`); a
/// Shader Graph newly given to it also gets its property defaults.
pub fn apply_shader(world: &mut World, entity: Entity, rel: &str) -> bool {
    let before = world.get::<ShaderMaterial>(entity).map(|sm| sm.shader.clone());
    if !editor_shaders::apply_shader(world, entity, rel) {
        return false;
    }
    shader_switched(world, entity, before.as_deref());
    true
}

/// An edit just set `entity`'s ShaderMaterial shader (it was `before`, None
/// when the component is new): a Shader Graph newly given to it takes the
/// graph's property defaults. Called by whatever made the edit and knows it
/// changed the shader: `apply_shader` (drops, Assets), the Inspector's
/// ShaderMaterial card, `editor.add_component` / `set_component` (when the
/// call sets no property values itself).
pub fn shader_switched(world: &mut World, entity: Entity, before: Option<&str>) {
    let Some(now) = world.get::<ShaderMaterial>(entity).map(|sm| normalize(&sm.shader)) else { return };
    if !graph::is_graph_file(&now) || before.map(normalize).as_deref() == Some(now.as_str()) {
        return;
    }
    if let Some(g) = graph_now(world, &now)
        && let Some(mut sm) = world.get_mut::<ShaderMaterial>(entity)
    {
        graph::apply_defaults(&g, &mut sm);
    }
}

/// Create a graph file `dir/name.shadergraph.ron` (relative to assets/; a
/// number is added when the name is taken). Returns its path.
pub fn create(world: &mut World, rel: &str, lighting: Lighting, unique: bool) -> Result<String, String> {
    let mut rel = graph_path(rel)?;
    let root = crate::project_ops::assets_dir(world)?;
    if root.join(&rel).exists() {
        if !unique {
            return Err(format!("assets/{rel} exists already"));
        }
        let stem = rel.trim_end_matches(".shadergraph.ron").to_string();
        rel = (1..).map(|n| format!("{stem}_{n}.shadergraph.ron")).find(|r| !root.join(r).exists()).unwrap_or(rel);
    }
    let path = root.join(&rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, ShaderGraph::template(lighting).to_ron()).map_err(|e| format!("can't write assets/{rel}: {e}"))?;
    if let Some(mut open) = world.get_resource_mut::<GraphDocs>() {
        open.close_replaced(&rel);
    }
    crate::ui::request(world, crate::ui::UiRequest::FilesChanged(vec![path]));
    Ok(rel)
}

/// Assets ▸ Create ▸ Shader Graph: a graph in `dir` (absolute, inside
/// assets/), opened in the Shader Graph window.
pub fn new_graph_file(world: &mut World, dir: &std::path::Path, name: &str, lighting: Lighting) {
    let result = crate::project_ops::assets_dir(world).and_then(|root| {
        let folder = dir.strip_prefix(&root).map_err(|_| "the folder is outside assets/".to_string())?;
        let stem: String = name
            .trim()
            .trim_end_matches(".ron")
            .trim_end_matches(".shadergraph")
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect();
        let stem = if stem.is_empty() { "new_shader_graph".to_string() } else { stem };
        let rel = folder.join(&stem).to_string_lossy().replace('\\', "/");
        create(world, &rel, lighting, true)
    });
    match result {
        Ok(rel) => {
            set_status(world, format!("Created {rel}"));
            crate::ui::shader_graph_window::open(world, &rel);
        }
        Err(e) => set_status(world, format!("Could not create the Shader Graph: {e}")),
    }
}

// ---------------------------------------------------------------------------
// JSON (the API)
// ---------------------------------------------------------------------------

fn port_json(p: &nodes::PortDef, dims: Option<u8>, connected: Option<&graph::GraphEdge>, value: Option<[f32; 4]>) -> Value {
    let declared = match p.ty {
        nodes::PortType::Dynamic => "Dynamic",
        nodes::PortType::DynamicVector => "DynamicVector",
        nodes::PortType::Texture => "Texture2D",
        t => nodes::type_name(t.dims().unwrap_or(1)),
    };
    let mut v = json!({ "id": p.id, "label": p.label, "type": declared });
    if let Some(d) = dims {
        v["resolved"] = json!(nodes::type_name(d));
    }
    match p.default {
        nodes::PortDefault::Value(d) if value.is_none() => v["default"] = json!(d),
        nodes::PortDefault::Input(expr, _) => v["default"] = json!(format!("(the mesh's {})", expr.trim_start_matches("i."))),
        _ => {}
    }
    if p.color {
        v["color"] = json!(true);
    }
    if p.vertex {
        v["stage"] = json!("vertex");
    }
    if let Some(e) = connected {
        v["from"] = json!({ "node": e.from, "port": e.from_port });
    } else if let Some(val) = value {
        v["value"] = json!(val);
    }
    v
}

fn output_json(o: &nodes::OutputDef, dims: Option<u8>) -> Value {
    let declared = match o.ty {
        nodes::PortType::Dynamic => "Dynamic",
        nodes::PortType::DynamicVector => "DynamicVector",
        nodes::PortType::FromMask => "FromMask",
        nodes::PortType::FromProperty => "FromProperty",
        nodes::PortType::Texture => "Texture2D",
        t => nodes::type_name(t.dims().unwrap_or(1)),
    };
    let mut v = json!({ "id": o.id, "label": o.label, "type": declared });
    if let Some(d) = dims {
        v["resolved"] = json!(nodes::type_name(d));
    }
    v
}

fn property_kind_json(k: &PropertyType) -> Value {
    match k {
        PropertyType::Range { min, max } => json!({ "type": "Range", "min": min, "max": max }),
        k => json!({ "type": k.name() }),
    }
}

/// The graph as the API shows it.
pub fn info_json(world: &World, rel: &str, with_wgsl: bool) -> Value {
    let rel = normalize(rel);
    let Some(doc) = world.get_resource::<GraphDocs>().and_then(|d| d.docs.get(&rel)) else {
        return json!({ "path": rel, "open": false });
    };
    let g = &doc.graph;
    let generated = doc.compiled.as_ref().ok();
    let types = generated.map(|x| &x.types);
    let slots = generated.map(|x| x.slots.clone()).or_else(|| codegen::allocate_slots(&g.properties).ok()).unwrap_or_default();
    let nodes_json: Vec<Value> = g
        .nodes
        .iter()
        .map(|n| {
            let Some(def) = n.def() else { return json!({ "id": n.id, "kind": n.kind, "error": "unknown kind" }) };
            let t = types.and_then(|t| t.get(&n.id));
            let inputs: Vec<Value> = def
                .inputs
                .iter()
                .map(|p| {
                    let value = matches!(p.default, nodes::PortDefault::Value(_)).then(|| codegen::inline_value(n, p));
                    port_json(p, t.and_then(|t| t.inputs.get(p.id).copied()), g.edge_into(&n.id, p.id), value)
                })
                .collect();
            let outputs: Vec<Value> = def.visible_outputs().map(|o| output_json(o, t.and_then(|t| t.outputs.get(o.id).copied()))).collect();
            json!({
                "id": n.id,
                "kind": def.kind,
                "name": def.name,
                "category": def.category.name(),
                "position": n.position,
                "options": n.options,
                "inputs": inputs,
                "outputs": outputs,
            })
        })
        .collect();
    let properties: Vec<Value> = g
        .properties
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let mut v = json!({
                "name": p.name,
                "reference": p.reference,
                "default": p.default,
                "slot": slots.get(k).map(|s| s.slot.field()),
            });
            if let (Some(o), Some(kind)) = (v.as_object_mut(), property_kind_json(&p.kind).as_object()) {
                o.extend(kind.clone());
            }
            if p.kind == PropertyType::Texture2D {
                v["texture"] = json!(p.texture);
            }
            v
        })
        .collect();
    let output_connections: serde_json::Map<String, Value> = g
        .edges
        .iter()
        .filter(|e| e.to == graph::OUTPUT_ID)
        .map(|e| (e.to_port.clone(), json!({ "node": e.from, "port": e.from_port })))
        .collect();
    let bevy_error = world.get_resource::<crate::code_errors::CodeErrors>().and_then(|c| c.by_file.get(&rel)).map(|e| {
        let node = generated.and_then(|x| x.node_at_line(e.line));
        json!({ "message": e.message, "line": e.line, "node": node })
    });
    let error = doc.error().map(|e| json!({ "message": e.message, "node": e.node, "line": e.line }));
    let s = &g.settings;
    let mut out = json!({
        "path": rel,
        "open": true,
        "unsaved": doc.dirty(),
        "settings": {
            "surface": if s.surface == SurfaceType::Transparent { "transparent" } else { "opaque" },
            "lighting": if s.lighting == Lighting::Lit { "lit" } else { "unlit" },
            "two_sided": s.two_sided,
            "alpha_clip": s.alpha_clip,
        },
        "properties": properties,
        "nodes": nodes_json,
        "edges": g.edges,
        "output_connections": output_connections,
        "has_vertex_stage": generated.is_some_and(|x| x.has_vertex),
        "error": error,
        "compile_error": bevy_error,
        "undo": doc.undo_label(),
        "redo": doc.redo_label(),
    });
    if with_wgsl {
        out["wgsl"] = json!(generated.map(|x| x.wgsl.clone()));
        out["prepass_wgsl"] = json!(generated.map(|x| x.prepass_wgsl.clone()));
    }
    if let Some(drawn) = crate::ui::shader_graph_window::drawn_json(world, &rel) {
        out["window"] = drawn;
    }
    out
}

fn json_f32s(v: &Value) -> Option<Vec<f32>> {
    if let Some(x) = v.as_f64() {
        return Some(vec![x as f32]);
    }
    if let Some(b) = v.as_bool() {
        return Some(vec![if b { 1.0 } else { 0.0 }]);
    }
    v.as_array().and_then(|a| a.iter().map(|x| x.as_f64().map(|f| f as f32)).collect())
}

/// A value from JSON: a number, [x, y, ...], true/false, or for colors
/// "#rrggbb" / a CSS name (stored as sRGB). A single number fills every component.
fn json_value(v: &Value, color: bool) -> Result<[f32; 4], String> {
    if v.is_string() || (color && v.is_array()) {
        if let Ok(c) = crate::remote::json_color(v) {
            let s = c.to_srgba();
            return Ok([s.red, s.green, s.blue, s.alpha]);
        }
    }
    let n = json_f32s(v).ok_or_else(|| format!("expected a number, [x, y, ...] or a color, got {v}"))?;
    let mut out = [0.0; 4];
    match n.len() {
        0 => return Err("empty value".into()),
        1 => out = [n[0]; 4],
        _ => {
            for (k, x) in n.iter().take(4).enumerate() {
                out[k] = *x;
            }
            if color && n.len() == 3 {
                out[3] = 1.0;
            }
        }
    }
    Ok(out)
}

fn s<'a>(op: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| op.get(*k).and_then(|v| v.as_str()))
}

fn req<'a>(op: &'a Value, keys: &[&str]) -> Result<&'a str, String> {
    s(op, keys).ok_or_else(|| format!("missing '{}'", keys[0]))
}

/// "$2" = the id op 2 of this call created.
fn node_ref(op: &Value, keys: &[&str], created: &[Vec<String>]) -> Result<String, String> {
    let raw = req(op, keys)?;
    match raw.strip_prefix('$').and_then(|n| n.parse::<usize>().ok()) {
        Some(k) => created.get(k).and_then(|c| c.first()).cloned().ok_or_else(|| format!("'{raw}': op {k} created nothing (yet)")),
        None => Ok(raw.to_string()),
    }
}

fn json_position(op: &Value) -> Option<[f32; 2]> {
    let a = json_f32s(op.get("position")?)?;
    (a.len() == 2).then(|| [a[0], a[1]])
}

fn json_property_type(op: &Value) -> Result<Option<PropertyType>, String> {
    let Some(t) = s(op, &["type", "kind"]) else { return Ok(None) };
    let mut kind = PropertyType::parse(t).ok_or_else(|| format!("unknown property type '{t}' (Float, Range, Color, Vector2, Vector3, Vector4, Texture2D, Boolean)"))?;
    if let PropertyType::Range { min, max } = &mut kind {
        if let Some(v) = op.get("min").and_then(|v| v.as_f64()) {
            *min = v as f32;
        }
        if let Some(v) = op.get("max").and_then(|v| v.as_f64()) {
            *max = v as f32;
        }
    }
    Ok(Some(kind))
}

/// One API op as a [`GraphOp`], against the graph as the earlier ops left it.
fn parse_op(graph: &ShaderGraph, op: &Value, created: &[Vec<String>]) -> Result<GraphOp, String> {
    let name = req(op, &["op"])?;
    Ok(match name {
        "add_node" => {
            let kind = req(op, &["kind"])?.to_string();
            let def = nodes::find(&kind).ok_or_else(|| format!("unknown node kind '{kind}' (see editor.shadergraph_nodes)"))?;
            let mut values = Vec::new();
            if let Some(map) = op.get("values").and_then(|v| v.as_object()) {
                for (port, v) in map {
                    let color = def.input(port).is_some_and(|p| p.color);
                    values.push((port.clone(), json_value(v, color)?));
                }
            }
            let mut options: Vec<(String, String)> = op
                .get("options")
                .and_then(|v| v.as_object())
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))).collect())
                .unwrap_or_default();
            for key in ["property", "space", "mask"] {
                if let Some(v) = s(op, &[key]) {
                    options.push((key.to_string(), v.to_string()));
                }
            }
            GraphOp::AddNode {
                kind,
                id: s(op, &["id"]).map(str::to_string),
                position: json_position(op).unwrap_or_else(|| free_spot(graph)),
                values,
                options,
            }
        }
        "remove_node" | "remove_nodes" | "delete_node" => {
            let ids = match op.get("ids").and_then(|v| v.as_array()) {
                Some(a) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
                None => vec![node_ref(op, &["id", "node"], created)?],
            };
            GraphOp::RemoveNodes { ids }
        }
        "connect" => GraphOp::Connect {
            from: node_ref(op, &["from"], created)?,
            from_port: s(op, &["from_port"]).unwrap_or("Out").to_string(),
            to: node_ref(op, &["to"], created)?,
            to_port: req(op, &["to_port"])?.to_string(),
        },
        "disconnect" => {
            if s(op, &["to", "node"]).is_some() && s(op, &["to_port", "port"]).is_some() {
                GraphOp::Disconnect { node: node_ref(op, &["to", "node"], created)?, port: req(op, &["to_port", "port"])?.to_string() }
            } else {
                GraphOp::Disconnect { node: node_ref(op, &["from"], created)?, port: req(op, &["from_port"])?.to_string() }
            }
        }
        "set_value" => {
            let node = node_ref(op, &["node", "id"], created)?;
            let port = req(op, &["port"])?.to_string();
            let color = graph.node(&node).and_then(|n| n.def()).and_then(|d| d.input(&port)).is_some_and(|p| p.color);
            let value = json_value(op.get("value").ok_or("missing 'value'")?, color)?;
            GraphOp::SetValue { node, port, value }
        }
        "set_option" => GraphOp::SetOption {
            node: node_ref(op, &["node", "id"], created)?,
            option: req(op, &["option"])?.to_string(),
            value: req(op, &["value"])?.to_string(),
        },
        "move_node" => GraphOp::MoveNodes {
            moves: vec![(node_ref(op, &["id", "node"], created)?, json_position(op).ok_or("missing 'position' [x, y]")?)],
        },
        "duplicate" => {
            let ids = op.get("ids").and_then(|v| v.as_array()).ok_or("missing 'ids'")?.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
            let offset = op.get("offset").and_then(json_f32s).filter(|a| a.len() == 2).map_or([30.0, 30.0], |a| [a[0], a[1]]);
            GraphOp::DuplicateNodes { ids, offset }
        }
        "paste" => {
            let text = req(op, &["text", "clipboard"])?;
            let clipboard = graph::GraphClipboard::from_text(text)?;
            let at = op.get("at").or_else(|| op.get("position")).and_then(json_f32s).filter(|a| a.len() == 2).map_or_else(|| free_spot(graph), |a| [a[0], a[1]]);
            GraphOp::Paste { clipboard, at }
        }
        "add_property" => {
            let kind = json_property_type(op)?.ok_or("missing 'type' (Float, Range, Color, Vector2, Vector3, Vector4, Texture2D, Boolean)")?;
            let default = op.get("default").map(|v| json_value(v, kind == PropertyType::Color)).transpose()?;
            GraphOp::AddProperty {
                name: s(op, &["name"]).unwrap_or(kind.name()).to_string(),
                reference: s(op, &["reference"]).map(str::to_string),
                kind,
                default,
                texture: s(op, &["texture"]).map(str::to_string),
            }
        }
        "set_property" => {
            let reference = property_ref(graph, op)?;
            let current = graph.property(&reference).map(|p| p.kind);
            let mut kind = json_property_type(op)?;
            // min / max alone change a Range.
            if kind.is_none()
                && let Some(PropertyType::Range { mut min, mut max }) = current
                && (op.get("min").is_some() || op.get("max").is_some())
            {
                min = op.get("min").and_then(|v| v.as_f64()).map_or(min, |v| v as f32);
                max = op.get("max").and_then(|v| v.as_f64()).map_or(max, |v| v as f32);
                kind = Some(PropertyType::Range { min, max });
            }
            let color = kind.or(current) == Some(PropertyType::Color);
            GraphOp::SetProperty {
                reference,
                name: s(op, &["new_name"]).map(str::to_string),
                new_reference: s(op, &["new_reference"]).map(str::to_string),
                kind,
                default: op.get("default").map(|v| json_value(v, color)).transpose()?,
                texture: s(op, &["texture"]).map(str::to_string),
            }
        }
        "remove_property" => GraphOp::RemoveProperty { reference: property_ref(graph, op)? },
        "set_settings" => {
            let surface = match s(op, &["surface"]).map(|v| v.to_ascii_lowercase()) {
                Some(v) if v == "opaque" => Some(SurfaceType::Opaque),
                Some(v) if v == "transparent" => Some(SurfaceType::Transparent),
                Some(v) => return Err(format!("surface '{v}': opaque or transparent")),
                None => None,
            };
            let lighting = match s(op, &["lighting"]).map(|v| v.to_ascii_lowercase()) {
                Some(v) if v == "lit" => Some(Lighting::Lit),
                Some(v) if v == "unlit" => Some(Lighting::Unlit),
                Some(v) => return Err(format!("lighting '{v}': lit or unlit")),
                None => None,
            };
            GraphOp::SetSettings {
                surface,
                lighting,
                two_sided: op.get("two_sided").and_then(|v| v.as_bool()),
                alpha_clip: op.get("alpha_clip").and_then(|v| v.as_bool()),
            }
        }
        other => {
            return Err(format!(
                "unknown op '{other}' (add_node, remove_node, connect, disconnect, set_value, set_option, move_node, duplicate, copy, paste, add_property, set_property, remove_property, set_settings)"
            ));
        }
    })
}

/// A property named by its reference, or by its display name.
fn property_ref(graph: &ShaderGraph, op: &Value) -> Result<String, String> {
    let r = req(op, &["reference", "name"])?;
    graph
        .properties
        .iter()
        .find(|p| p.reference == r)
        .or_else(|| graph.properties.iter().find(|p| p.name.eq_ignore_ascii_case(r)))
        .map(|p| p.reference.clone())
        .ok_or_else(|| format!("no property '{r}'"))
}

/// A canvas spot right of the other nodes (the Output node excepted).
pub fn free_spot(graph: &ShaderGraph) -> [f32; 2] {
    let others: Vec<&graph::GraphNode> = graph.nodes.iter().filter(|n| n.id != graph::OUTPUT_ID).collect();
    match others.iter().map(|n| n.position[1]).fold(None, |m: Option<f32>, y| Some(m.map_or(y, |m| m.max(y)))) {
        Some(y) => [others.iter().map(|n| n.position[0]).fold(f32::MAX, f32::min), y + 140.0],
        None => [-260.0, -120.0],
    }
}

// ---------------------------------------------------------------------------
// API methods
// ---------------------------------------------------------------------------

pub fn m_shadergraph_create(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let path = crate::remote::p_str(&params, "path").ok_or("missing 'path' (e.g. 'shaders/glow.shadergraph.ron')")?;
    let lighting = match crate::remote::p_str(&params, "template").as_deref().map(str::to_ascii_lowercase).as_deref() {
        None | Some("lit") => Lighting::Lit,
        Some("unlit") => Lighting::Unlit,
        Some(other) => return Err(format!("template '{other}': lit or unlit")),
    };
    let rel = create(world, &path, lighting, false)?;
    ensure_open(world, &rel)?;
    if crate::remote::p_bool(&params, "open").unwrap_or(false) {
        crate::ui::shader_graph_window::open(world, &rel);
    }
    Ok(info_json(world, &rel, false))
}

pub fn m_shadergraph_info(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = graph_path(&crate::remote::p_str(&params, "path").unwrap_or_default())?;
    ensure_open(world, &rel)?;
    if crate::remote::p_bool(&params, "open").unwrap_or(false) {
        crate::ui::shader_graph_window::open(world, &rel);
    }
    Ok(info_json(world, &rel, crate::remote::p_bool(&params, "wgsl").unwrap_or(true)))
}

pub fn m_shadergraph_edit(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = graph_path(&crate::remote::p_str(&params, "path").unwrap_or_default())?;
    ensure_open(world, &rel)?;
    let list = crate::remote::p(&params, "ops").and_then(|v| v.as_array()).cloned().ok_or("missing 'ops' (a list of {op: ...})")?;
    let label = list.first().and_then(|o| o.get("op")).and_then(|v| v.as_str()).unwrap_or("edit").to_string();
    let mut copied: Option<String> = None;
    let created = edit_with(world, &rel, &format!("API {label}"), None, |g| {
        let mut created: Vec<Vec<String>> = Vec::new();
        for (k, op) in list.iter().enumerate() {
            // Copy changes nothing: its result is the clipboard text.
            if s(op, &["op"]) == Some("copy") {
                let text = copy_text(g, op, &created).map_err(|e| format!("op {k} (copy): {e}"))?;
                copied = Some(text.clone());
                created.push(vec![text]);
                continue;
            }
            let parsed = parse_op(g, op, &created).map_err(|e| format!("op {k}: {e}"))?;
            created.push(ops::apply(g, &parsed).map_err(|e| format!("op {k} ({}): {e}", parsed.label()))?);
        }
        Ok(created)
    })?;
    if let Some(text) = &copied
        && crate::remote::p_bool(&params, "to_clipboard").unwrap_or(false)
        && let Some(mut clipboard) = world.get_resource_mut::<bevy_egui::EguiClipboard>()
    {
        clipboard.set_text(text);
    }
    push_draft(world, &rel);
    let saved = crate::remote::p_bool(&params, "save").unwrap_or(true);
    if saved {
        save(world, &rel)?;
    }
    let mut info = info_json(world, &rel, crate::remote::p_bool(&params, "wgsl").unwrap_or(false));
    info["created"] = json!(created.iter().map(|c| c.first().cloned()).collect::<Vec<_>>());
    // A paste creates several nodes: all of them per op.
    info["created_all"] = json!(created);
    info["saved"] = json!(saved);
    if let Some(text) = copied {
        info["clipboard"] = json!(text);
    }
    Ok(info)
}

/// `{op: copy, ids}`: the clipboard text of those nodes (ids may be "$k").
fn copy_text(graph: &ShaderGraph, op: &Value, created: &[Vec<String>]) -> Result<String, String> {
    let ids: Vec<String> = match op.get("ids").and_then(|v| v.as_array()) {
        Some(a) => a
            .iter()
            .filter_map(|v| v.as_str())
            .map(|raw| node_ref(&json!({ "id": raw }), &["id"], created))
            .collect::<Result<_, _>>()?,
        None => vec![node_ref(op, &["id", "node"], created)?],
    };
    let clip = graph::GraphClipboard::copy(graph, &ids).ok_or("no nodes to copy (the Output node is never copied)")?;
    Ok(clip.to_text())
}

/// The graph an object's ShaderMaterial uses, with its property slots.
fn object_graph(world: &World, e: Entity) -> Result<(String, ShaderGraph, Vec<graph::PropertySlot>), String> {
    let sm = world.get::<ShaderMaterial>(e).ok_or("the object has no ShaderMaterial")?;
    let rel = normalize(&sm.shader);
    if !graph::is_graph_file(&rel) {
        return Err(format!("its ShaderMaterial uses '{rel}', not a Shader Graph (set params / extra_params / color by field instead)"));
    }
    let g = graph_now(world, &rel).ok_or_else(|| format!("can't read the Shader Graph assets/{rel}"))?;
    let slots = codegen::allocate_slots(&g.properties).map_err(|e| e.message)?;
    Ok((rel, g, slots))
}

/// An object's Shader Graph property values by name: {reference: {name,
/// type, slot, value}} (a texture's value is its path; colors sRGB).
pub fn object_properties_json(world: &World, e: Entity) -> Result<Value, String> {
    let (rel, g, slots) = object_graph(world, e)?;
    let sm = world.get::<ShaderMaterial>(e).ok_or("the object has no ShaderMaterial")?;
    let mut out = serde_json::Map::new();
    for (p, s) in g.properties.iter().zip(&slots) {
        let value = match s.slot {
            graph::Slot::Texture(index) => json!(graph::read_texture(sm, index)),
            slot => {
                let v = graph::read_slot(sm, p, &slot);
                match p.kind.dims() {
                    1 => json!(v[0]),
                    n => json!(v[..n as usize]),
                }
            }
        };
        let mut row = json!({ "name": p.name, "slot": s.slot.field(), "value": value });
        if let (Some(o), Some(kind)) = (row.as_object_mut(), property_kind_json(&p.kind).as_object()) {
            o.extend(kind.clone());
        }
        out.insert(p.reference.clone(), row);
    }
    Ok(json!({ "shader": rel, "properties": out }))
}

/// Set Shader Graph property values on an object's ShaderMaterial by
/// reference or name: {"_Tint": "#ff8000", "Speed": 2, "Detail": "textures/d.png"}.
/// All or none: an unknown name or a bad value changes nothing.
pub fn set_object_properties(world: &mut World, e: Entity, values: &serde_json::Map<String, Value>) -> Result<Vec<String>, String> {
    let (rel, g, slots) = object_graph(world, e)?;
    let mut sm = world.get::<ShaderMaterial>(e).cloned().ok_or("the object has no ShaderMaterial")?;
    let mut set = Vec::new();
    for (key, v) in values {
        let k = g
            .properties
            .iter()
            .position(|p| p.reference == *key)
            .or_else(|| g.properties.iter().position(|p| p.name.eq_ignore_ascii_case(key)))
            .ok_or_else(|| {
                let names: Vec<String> = g.properties.iter().map(|p| format!("{} ({})", p.reference, p.name)).collect();
                format!("{rel} has no property '{key}' (properties: {})", if names.is_empty() { "none".into() } else { names.join(", ") })
            })?;
        let (p, slot) = (&g.properties[k], slots[k].slot);
        match slot {
            graph::Slot::Texture(index) => {
                let path = match v {
                    Value::Null => String::new(),
                    Value::String(s) => s.clone(),
                    other => return Err(format!("'{key}' is a Texture2D: give its path (relative to assets/), got {other}")),
                };
                graph::write_texture(&mut sm, index, &path);
            }
            slot => {
                let value = json_value(v, p.kind == PropertyType::Color).map_err(|e| format!("'{key}': {e}"))?;
                graph::write_slot(&mut sm, p, &slot, value);
            }
        }
        set.push(p.reference.clone());
    }
    if let Some(mut target) = world.get_mut::<ShaderMaterial>(e)
        && *target != sm
    {
        *target = sm;
    }
    Ok(set)
}

pub fn m_shadergraph_properties(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = crate::remote::entity_param(world, &params)?;
    let mut set = Vec::new();
    if let Some(values) = crate::remote::p(&params, "values") {
        let map = values.as_object().ok_or("'values' is an object: {reference or name: value}")?;
        set = set_object_properties(world, e, map)?;
    }
    let mut out = object_properties_json(world, e)?;
    out["entity"] = crate::remote::entity_ref_json(world, e);
    out["set"] = json!(set);
    Ok(out)
}

pub fn m_shadergraph_nodes(_world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let category = crate::remote::p_str(&params, "category").map(|c| nodes::norm(&c));
    let kind = crate::remote::p_str(&params, "kind");
    let list: Vec<Value> = nodes::NODES
        .iter()
        .chain([&nodes::OUTPUT])
        .filter(|d| category.as_ref().is_none_or(|c| nodes::norm(d.category.name()) == *c))
        .filter(|d| kind.as_ref().is_none_or(|k| nodes::find(k).is_some_and(|f| f.kind == d.kind)))
        .map(|d| {
            json!({
                "kind": d.kind,
                "name": d.name,
                "category": d.category.name(),
                "description": d.description,
                "inputs": d.inputs.iter().map(|p| port_json(p, None, None, None)).collect::<Vec<_>>(),
                "outputs": d.visible_outputs().map(|o| output_json(o, None)).collect::<Vec<_>>(),
                "options": d.options.iter().map(|o| json!({ "id": o.id, "label": o.label, "choices": o.choices, "default": o.default })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({
        "nodes": list,
        "property_types": ["Float", "Range", "Color", "Vector2", "Vector3", "Vector4", "Texture2D", "Boolean"],
        "types": "Float / Vector2 / Vector3 / Vector4 convert like Unity: a Float fills every component, a longer vector is cut (.xy), a shorter one gets zeros. Dynamic ports take the widest wire into the node.",
        "output_node": "id 'output'; Position Offset is the vertex stage (object space), the rest the fragment stage. Smoothness = 1 - roughness.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g() -> ShaderGraph {
        ShaderGraph::template(Lighting::Lit)
    }

    #[test]
    fn api_ops_parse_and_refer_to_earlier_ones() {
        let mut graph = g();
        let list = [
            json!({"op": "add_node", "kind": "Fresnel Effect", "values": {"Power": 3}}),
            json!({"op": "add_node", "kind": "Time", "id": "clock"}),
            json!({"op": "connect", "from": "$0", "to": "output", "to_port": "Emission"}),
            json!({"op": "add_property", "name": "Glow", "type": "Color", "default": "#ff8000"}),
            json!({"op": "set_value", "node": "output", "port": "BaseColor", "value": "red"}),
            json!({"op": "set_settings", "surface": "Transparent", "two_sided": true}),
        ];
        let mut created: Vec<Vec<String>> = Vec::new();
        for op in &list {
            let parsed = parse_op(&graph, op, &created).unwrap();
            created.push(ops::apply(&mut graph, &parsed).unwrap());
        }
        assert_eq!(created[1], ["clock"]);
        assert_eq!(created[3], ["_Glow"]);
        assert_eq!(graph.edges.last().map(|e| e.from.as_str()), Some(created[0][0].as_str()));
        assert_eq!(graph.node(&created[0][0]).unwrap().values["Power"], [3.0; 4]);
        let glow = graph.property("_Glow").unwrap();
        assert!((glow.default[1] - 128.0 / 255.0).abs() < 0.01 && glow.default[3] == 1.0);
        assert_eq!(graph.node("output").unwrap().values["BaseColor"][..3], [1.0, 0.0, 0.0]);
        assert!(graph.settings.two_sided && graph.settings.surface == SurfaceType::Transparent);
        assert!(parse_op(&graph, &json!({"op": "explode"}), &[]).is_err());
        assert!(parse_op(&graph, &json!({"op": "connect", "from": "$9", "to": "output", "to_port": "Alpha"}), &created).is_err());
    }

    /// A graph made where a deleted one was is the new file (the old
    /// document stayed open under the path and was taken for it).
    #[test]
    fn a_graph_made_anew_replaces_the_open_document() {
        let mut old = g();
        let add_clock = parse_op(&old, &json!({"op": "add_node", "kind": "Time", "id": "clock"}), &[]).unwrap();
        ops::apply(&mut old, &add_clock).unwrap();
        let doc = GraphDoc {
            saved: old.clone(),
            graph: old,
            undo: Vec::new(),
            redo: Vec::new(),
            group: None,
            compiled: Err(GraphError::new("not generated")),
            check: None,
            pending: false,
            _handle: Handle::default(),
            _prepass_handle: Handle::default(),
        };
        let mut open = GraphDocs::default();
        open.docs.insert("shaders/glow.shadergraph.ron".into(), doc);
        assert!(!open.close_replaced("shaders/other.shadergraph.ron"), "another path");
        assert_eq!(open.docs.len(), 1);
        assert!(open.close_replaced("shaders\\glow.shadergraph.ron"), "the same file, whichever way its path is written");
        assert!(open.docs.is_empty());
    }

    #[test]
    fn paths() {
        assert_eq!(graph_path("shaders/glow").unwrap(), "shaders/glow.shadergraph.ron");
        assert_eq!(graph_path("assets\\shaders\\a.shadergraph.ron").unwrap(), "shaders/a.shadergraph.ron");
        assert!(graph_path("shaders/a.wgsl").is_err() && graph_path("").is_err());
    }

    #[test]
    fn properties_follow_their_slots_on_save() {
        let old = g();
        let mut new = old.clone();
        ops::apply(&mut new, &GraphOp::AddProperty { name: "Speed".into(), reference: None, kind: PropertyType::Float, default: Some([2.0; 4]), texture: None }).unwrap();
        let mut world = World::new();
        let mut sm = ShaderMaterial::with_shader("shaders/x.shadergraph.ron");
        graph::apply_defaults(&old, &mut sm);
        // The object's own color stays; the new Float gets its default.
        sm.color = Color::srgb(0.1, 0.2, 0.3);
        let e = world.spawn(sm).id();
        assert_eq!(follow_properties(&mut world, "shaders/x.shadergraph.ron", &old, &new), 1);
        let sm = world.get::<ShaderMaterial>(e).unwrap();
        assert_eq!(sm.params.x, 2.0);
        assert!((sm.color.to_srgba().red - 0.1).abs() < 1e-4);
        // A default change reaches objects still at the old default.
        let mut newer = new.clone();
        ops::apply(&mut newer, &GraphOp::SetProperty { reference: "_Speed".into(), name: None, new_reference: None, kind: None, default: Some([5.0; 4]), texture: None }).unwrap();
        follow_properties(&mut world, "shaders/x.shadergraph.ron", &new, &newer);
        assert_eq!(world.get::<ShaderMaterial>(e).unwrap().params.x, 5.0);
    }

    /// An open graph (no file needed).
    fn open(world: &mut World, rel: &str, g: ShaderGraph) {
        let mut doc = GraphDoc {
            saved: g.clone(),
            graph: g,
            undo: Vec::new(),
            redo: Vec::new(),
            group: None,
            compiled: Err(GraphError::new("not generated yet")),
            check: None,
            pending: false,
            _handle: Handle::default(),
            _prepass_handle: Handle::default(),
        };
        doc.recompile(rel);
        world.get_resource_or_insert_with(GraphDocs::default).docs.insert(rel.to_string(), doc);
    }

    /// Properties by name on an object: numbers past params / extra_params
    /// (the property block), colors, and a second texture; textures follow
    /// their slot when a save moves them.
    #[test]
    fn object_properties_by_name() {
        let rel = "shaders/x.shadergraph.ron";
        let mut g = g();
        for k in 0..9 {
            ops::apply(&mut g, &GraphOp::AddProperty { name: format!("F{k}"), reference: None, kind: PropertyType::Float, default: Some([k as f32; 4]), texture: None }).unwrap();
        }
        for name in ["Main", "Detail"] {
            ops::apply(&mut g, &GraphOp::AddProperty { name: name.into(), reference: None, kind: PropertyType::Texture2D, default: None, texture: Some(format!("{name}.png")) }).unwrap();
        }
        let mut world = World::new();
        open(&mut world, rel, g.clone());
        let mut sm = ShaderMaterial::with_shader(rel);
        graph::apply_defaults(&g, &mut sm);
        let e = world.spawn(sm).id();
        let values = json!({"F8": 42, "_BaseColor": "#ff0000", "detail": "textures/d.png", "Main": null});
        let mut set = set_object_properties(&mut world, e, values.as_object().unwrap()).unwrap();
        set.sort();
        assert_eq!(set, ["_BaseColor", "_Detail", "_F8", "_Main"]);
        let sm = world.get::<ShaderMaterial>(e).unwrap();
        assert_eq!(sm.property_block[0].x, 42.0, "F8 is the ninth number: the property block");
        assert_eq!((sm.texture.as_str(), sm.texture_2.as_str()), ("", "textures/d.png"));
        assert!((sm.color.to_srgba().red - 1.0).abs() < 1e-5);
        let shown = object_properties_json(&world, e).unwrap();
        assert_eq!(shown["properties"]["_F8"]["value"], json!(42.0));
        assert_eq!(shown["properties"]["_F8"]["slot"], json!("property_block[0].x"));
        assert_eq!(shown["properties"]["_Detail"]["value"], json!("textures/d.png"));
        // All or none.
        assert!(set_object_properties(&mut world, e, json!({"F0": 1, "Nope": 2}).as_object().unwrap()).unwrap_err().contains("no property 'Nope'"));
        assert_eq!(world.get::<ShaderMaterial>(e).unwrap().params.x, 0.0);
        assert!(set_object_properties(&mut world, e, json!({"Main": 3}).as_object().unwrap()).is_err());
        // A save that moves Detail to the first texture slot keeps the object's texture.
        let mut moved = g.clone();
        ops::apply(&mut moved, &GraphOp::MoveProperty { reference: "_Detail".into(), index: 0 }).unwrap();
        follow_properties(&mut world, rel, &g, &moved);
        let sm = world.get::<ShaderMaterial>(e).unwrap();
        assert_eq!((sm.texture.as_str(), sm.texture_2.as_str()), ("textures/d.png", ""));
    }

    #[test]
    fn copy_and_paste_ops_parse() {
        let mut graph = g();
        let t = ops::apply(&mut graph, &GraphOp::add("Time", [10.0, 20.0])).unwrap().remove(0);
        let text = copy_text(&graph, &json!({"op": "copy", "ids": [t, "n1"]}), &[]).unwrap();
        assert!(text.starts_with("// Shader Graph nodes") && text.contains("Time"), "{text}");
        let op = parse_op(&graph, &json!({"op": "paste", "text": text, "at": [100, 200]}), &[]).unwrap();
        let created = ops::apply(&mut graph, &op).unwrap();
        assert_eq!(created.len(), 2);
        assert!(copy_text(&graph, &json!({"op": "copy", "ids": ["output"]}), &[]).is_err());
        assert!(parse_op(&graph, &json!({"op": "paste", "text": "nope"}), &[]).is_err());
    }
}
