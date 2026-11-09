//! Shader Graph → WGSL.
//!
//! The generated file has three parts:
//!
//! 1. A comment header: what the file is, the exposed properties as named
//!    rows (`//   params.x  Speed (Float property _Speed)`, read by the
//!    Inspector like a hand-written shader's header, see `docs.rs`) and the
//!    surface settings (`// shader_graph: transparent unlit two_sided`, which
//!    the material follows).
//! 2. The graph itself, self-contained (no imports): `GraphInputs` /
//!    `GraphOutputs`, the `sg_*` helpers the nodes use and
//!    `fn graph_surface(i: GraphInputs) -> GraphOutputs` (plus
//!    `graph_vertex` when Position Offset is used), with one `let` per node
//!    output under a comment naming the node. It only reads `material`,
//!    `material_texture` and `material_sampler`, so tests (and the editor,
//!    on every edit) check it with naga against small stubs of those.
//! 3. Entry points that fill `GraphInputs` from Bevy's vertex data through the
//!    `editor::shader_material` prelude and light the result (`shade_graph`)
//!    or not (`finish`).
//!
//! Types: Float / Vector2 / 3 / 4 convert like Unity's: a Float fills every
//! component, a longer vector is cut (`.xy`), a shorter one gets zeros.
//! Dynamic ports take the widest wire into the node.
//!
//! Properties go into the ShaderMaterial's slots ([`allocate_slots`]):
//! Colors into `color` / `secondary_color`, numbers and vectors into
//! `params` / `extra_params` (8 numbers), then whatever doesn't fit there
//! (colors too) into `property_block` (16 vec4s); Texture2Ds into `texture`,
//! `texture_2`, `texture_3`, `texture_4`.
//!
//! With Alpha Clipping the graph code also gets `graph_clip` (only the nodes
//! Alpha and Alpha Clip Threshold read), and [`Generated::prepass_wgsl`] is
//! a second shader for the depth prepass and shadow maps that discards with
//! it (loaded as the graph file's `#prepass` shader).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

use super::nodes::{self, Emit, NodeDef, PortDef, PortDefault, PortType};
use super::{GraphNode, GraphProperty, Lighting, OUTPUT_ID, PropertyType, ShaderGraph, SurfaceType};

/// A problem that stops the graph from becoming a shader.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphError {
    pub message: String,
    /// The node it is about, if one.
    pub node: Option<String>,
    /// The line of the generated WGSL (1-based), for compile errors.
    pub line: Option<u32>,
}

impl GraphError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), node: None, line: None }
    }

    pub fn at(node: &str, message: impl Into<String>) -> Self {
        Self { message: message.into(), node: Some(node.to_string()), line: None }
    }
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.node {
            Some(n) => write!(f, "node '{n}': {}", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

// ---------------------------------------------------------------------------
// Property slots
// ---------------------------------------------------------------------------

/// Where a property lives on the ShaderMaterial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Color,
    SecondaryColor,
    /// `params`, components `start .. start + len` (0 = x).
    Params { start: u8, len: u8 },
    ExtraParams { start: u8, len: u8 },
    /// `property_block[index]`, components `start .. start + len`.
    Block { index: u8, start: u8, len: u8 },
    /// Texture slot 0..=3: `texture`, `texture_2`, `texture_3`, `texture_4`.
    Texture(u8),
}

const LETTERS: [&str; 4] = ["x", "y", "z", "w"];

/// What a texture slot is called on the ShaderMaterial ("texture", "texture_2", ...).
pub fn texture_field(index: u8) -> String {
    if index == 0 { "texture".into() } else { format!("texture_{}", index + 1) }
}

/// The WGSL names of a texture slot's texture and sampler (the preludes' bindings).
pub fn texture_bindings(index: u8) -> (String, String) {
    if index == 0 {
        ("material_texture".into(), "material_sampler".into())
    } else {
        (format!("material_texture_{}", index + 1), format!("material_sampler_{}", index + 1))
    }
}

impl Slot {
    fn components(start: u8, len: u8) -> String {
        LETTERS[start as usize..(start + len) as usize].concat()
    }

    /// The WGSL that reads it ("material.params.xy"); empty for a texture.
    pub fn wgsl(&self) -> String {
        match self {
            Slot::Color => "material.color".into(),
            Slot::SecondaryColor => "material.secondary_color".into(),
            Slot::Params { len: 4, .. } => "material.params".into(),
            Slot::ExtraParams { len: 4, .. } => "material.extra_params".into(),
            Slot::Block { index, len: 4, .. } => format!("material.property_block[{index}]"),
            Slot::Params { start, len } => format!("material.params.{}", Self::components(*start, *len)),
            Slot::ExtraParams { start, len } => format!("material.extra_params.{}", Self::components(*start, *len)),
            Slot::Block { index, start, len } => format!("material.property_block[{index}].{}", Self::components(*start, *len)),
            Slot::Texture(_) => String::new(),
        }
    }

    /// The ShaderMaterial field(s) as the Inspector's named rows write them
    /// ("color", "params.xy", "property_block[2].xyz", "texture_2").
    pub fn field(&self) -> String {
        match self {
            Slot::Color => "color".into(),
            Slot::SecondaryColor => "secondary_color".into(),
            Slot::Params { start, len } => format!("params.{}", Self::components(*start, *len)),
            Slot::ExtraParams { start, len } => format!("extra_params.{}", Self::components(*start, *len)),
            Slot::Block { index, start, len } => format!("property_block[{index}].{}", Self::components(*start, *len)),
            Slot::Texture(index) => texture_field(*index),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertySlot {
    pub reference: String,
    pub slot: Slot,
}

/// Number banks in slot order: `params`, `extra_params`, then the property block.
const NUMBER_BANKS: usize = 2 + crate::PROPERTY_BLOCK_LEN;

/// Give every property a slot of the ShaderMaterial, in Blackboard order:
/// colors take `color` / `secondary_color` first, numbers and vectors the
/// first free run of `params` / `extra_params`; what doesn't fit goes into
/// `property_block` (a color there takes a whole vec4). Graphs that fitted
/// before the property block existed keep their slots.
pub fn allocate_slots(properties: &[GraphProperty]) -> Result<Vec<PropertySlot>, GraphError> {
    let mut colors = [false; 2];
    let mut numbers = [[false; 4]; NUMBER_BANKS];
    let mut textures: u8 = 0;
    let mut out = Vec::new();
    let take = |numbers: &mut [[bool; 4]; NUMBER_BANKS], len: u8| -> Option<Slot> {
        for (bank, used) in numbers.iter_mut().enumerate() {
            for start in 0..=(4 - len) {
                let range = start as usize..(start + len) as usize;
                if used[range.clone()].iter().all(|u| !u) {
                    used[range].iter_mut().for_each(|u| *u = true);
                    return Some(match bank {
                        0 => Slot::Params { start, len },
                        1 => Slot::ExtraParams { start, len },
                        b => Slot::Block { index: (b - 2) as u8, start, len },
                    });
                }
            }
        }
        None
    };
    for p in properties {
        let slot = match p.kind {
            PropertyType::Texture2D if textures as usize >= crate::TEXTURE_SLOTS => {
                return Err(GraphError::new(format!(
                    "'{}': a ShaderMaterial has {} textures, and the graph's other Texture2D properties use them",
                    p.name,
                    crate::TEXTURE_SLOTS
                )));
            }
            PropertyType::Texture2D => {
                textures += 1;
                Some(Slot::Texture(textures - 1))
            }
            PropertyType::Color if !colors[0] => {
                colors[0] = true;
                Some(Slot::Color)
            }
            PropertyType::Color if !colors[1] => {
                colors[1] = true;
                Some(Slot::SecondaryColor)
            }
            kind => take(&mut numbers, kind.dims()),
        };
        let Some(slot) = slot else {
            return Err(GraphError::new(format!(
                "Too many properties: '{}' doesn't fit. A ShaderMaterial holds 2 colors, 8 numbers (params, extra_params) and 16 groups of 4 more (property_block; a Vector3 or a Color takes one group's 3 or 4)",
                p.name
            )));
        };
        out.push(PropertySlot { reference: p.reference.clone(), slot });
    }
    Ok(out)
}

/// How many `property_block` entries the slots use (0 = none).
pub fn block_len(slots: &[PropertySlot]) -> usize {
    slots
        .iter()
        .filter_map(|s| match s.slot {
            Slot::Block { index, .. } => Some(index as usize + 1),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

/// A float as a WGSL literal ("1.0", "(-0.5)").
pub fn float_literal(x: f32) -> String {
    // (No "-0.0": the sign of zero means nothing here.)
    let x = if x.is_finite() && x != 0.0 { x } else { 0.0 };
    let s = format!("{x:?}");
    if x < 0.0 { format!("({s})") } else { s }
}

/// A value of `dims` components as WGSL. A lone number gets the `f` suffix
/// ("0.5f"): a built-in fed only untyped literals (`mix(0.0, 1.0, 0.5)`, an
/// unwired Lerp) has no concrete type for naga otherwise.
pub fn literal(v: [f32; 4], dims: u8) -> String {
    match dims {
        1 => {
            let s = float_literal(v[0]);
            match s.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
                Some(negative) => format!("({negative}f)"),
                None => format!("{s}f"),
            }
        }
        n => {
            let parts: Vec<String> = v[..n as usize].iter().map(|x| float_literal(*x)).collect();
            format!("vec{n}<f32>({})", parts.join(", "))
        }
    }
}

/// `expr` (a value of `from` components) as `to` components.
pub fn coerce(expr: &str, from: u8, to: u8) -> String {
    if from == to || to == 0 || from == 0 {
        return expr.to_string();
    }
    if from == 1 {
        return format!("vec{to}<f32>({expr})");
    }
    if to < from {
        return format!("({expr}).{}", LETTERS[..to as usize].concat());
    }
    format!("vec{to}<f32>({expr}{})", ", 0.0".repeat((to - from) as usize))
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// The inline value an input without a wire uses (`dims` components shown):
/// the node's own, else the port's default (a Dynamic port's default fills
/// every component, like Unity's).
pub fn inline_value(node: &GraphNode, port: &PortDef) -> [f32; 4] {
    if let Some(v) = node.values.get(port.id) {
        return *v;
    }
    match port.default {
        PortDefault::Value(v) if matches!(port.ty, PortType::Dynamic | PortType::DynamicVector) => [v[0]; 4],
        PortDefault::Value(v) => v,
        _ => [0.0; 4],
    }
}

// ---------------------------------------------------------------------------
// Graph checks and types
// ---------------------------------------------------------------------------

/// Sizes of a node's ports once the wires are known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeTypes {
    /// The size its Dynamic ports take.
    pub dynamic: u8,
    /// Each input's size (0 = texture), by port id.
    pub inputs: HashMap<&'static str, u8>,
    /// Each output's size (0 = texture), by port id.
    pub outputs: HashMap<&'static str, u8>,
}

fn def_of(node: &GraphNode) -> Result<&'static NodeDef, GraphError> {
    nodes::find(&node.kind).ok_or_else(|| GraphError::at(&node.id, format!("unknown node kind '{}'", node.kind)))
}

/// Structure problems: unknown kinds or ports, duplicate ids, two wires into
/// one input, wires the wrong way round.
fn check(graph: &ShaderGraph) -> Result<(), GraphError> {
    let mut ids = HashSet::new();
    for n in &graph.nodes {
        if !super::valid_node_id(&n.id) {
            return Err(GraphError::at(&n.id, "a node id is letters, digits and single '_'"));
        }
        if !ids.insert(n.id.as_str()) {
            return Err(GraphError::at(&n.id, "two nodes have this id"));
        }
        def_of(n)?;
    }
    if graph.node(OUTPUT_ID).is_none_or(|n| n.kind != nodes::OUTPUT_KIND)
        || graph.nodes.iter().filter(|n| n.kind == nodes::OUTPUT_KIND).count() != 1
    {
        return Err(GraphError::new("the graph needs exactly one Output node, with id 'output'"));
    }
    let mut into = HashSet::new();
    for e in &graph.edges {
        let (Some(from), Some(to)) = (graph.node(&e.from), graph.node(&e.to)) else {
            return Err(GraphError::new(format!("a wire joins a missing node ({} -> {})", e.from, e.to)));
        };
        if def_of(from)?.output(&e.from_port).is_none_or(|o| o.id != e.from_port) {
            return Err(GraphError::at(&e.from, format!("{} has no output '{}'", from.kind, e.from_port)));
        }
        if def_of(to)?.input(&e.to_port).is_none_or(|p| p.id != e.to_port) {
            return Err(GraphError::at(&e.to, format!("{} has no input '{}'", to.kind, e.to_port)));
        }
        if !into.insert((e.to.as_str(), e.to_port.as_str())) {
            return Err(GraphError::at(&e.to, format!("two wires go into its input {}", e.to_port)));
        }
    }
    Ok(())
}

/// The nodes in an order where every node comes after the nodes it reads.
pub fn topo_order(graph: &ShaderGraph) -> Result<Vec<usize>, GraphError> {
    let index: HashMap<&str, usize> = graph.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    let mut incoming = vec![0usize; graph.nodes.len()];
    let mut after: Vec<Vec<usize>> = vec![Vec::new(); graph.nodes.len()];
    for e in &graph.edges {
        if let (Some(&a), Some(&b)) = (index.get(e.from.as_str()), index.get(e.to.as_str())) {
            incoming[b] += 1;
            after[a].push(b);
        }
    }
    let mut ready: Vec<usize> = (0..graph.nodes.len()).filter(|i| incoming[*i] == 0).rev().collect();
    let mut order = Vec::with_capacity(graph.nodes.len());
    while let Some(i) = ready.pop() {
        order.push(i);
        for &j in after[i].iter().rev() {
            incoming[j] -= 1;
            if incoming[j] == 0 {
                ready.push(j);
            }
        }
    }
    if order.len() < graph.nodes.len() {
        let stuck = (0..graph.nodes.len()).find(|i| incoming[*i] > 0).unwrap_or(0);
        return Err(GraphError::at(&graph.nodes[stuck].id, "the wires make a loop through this node"));
    }
    Ok(order)
}

/// Whether a wire from `from` to `to` would close a loop (`to` already feeds `from`).
pub fn would_loop(graph: &ShaderGraph, from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    let mut stack = vec![to];
    let mut seen = HashSet::new();
    while let Some(n) = stack.pop() {
        if n == from {
            return true;
        }
        if seen.insert(n) {
            stack.extend(graph.edges.iter().filter(|e| e.from == n).map(|e| e.to.as_str()));
        }
    }
    false
}

fn property_dims(graph: &ShaderGraph, node: &GraphNode) -> Result<u8, GraphError> {
    let reference = node.option("property");
    graph
        .property(&reference)
        .map(|p| p.kind.dims())
        .ok_or_else(|| GraphError::at(&node.id, format!("no property '{reference}' on the Blackboard")))
}

/// The port sizes of every node, in topological order `order`.
pub fn resolve_types(graph: &ShaderGraph, order: &[usize]) -> Result<HashMap<String, NodeTypes>, GraphError> {
    let mut types: HashMap<String, NodeTypes> = HashMap::new();
    for &i in order {
        let node = &graph.nodes[i];
        let def = def_of(node)?;
        let source = |port: &str| -> Option<u8> {
            let e = graph.edge_into(&node.id, port)?;
            types.get(&e.from).and_then(|t| t.outputs.get(e.from_port.as_str()).copied())
        };
        let mut dynamic = 1u8;
        for p in def.inputs.iter().filter(|p| matches!(p.ty, PortType::Dynamic | PortType::DynamicVector)) {
            if let Some(s) = source(p.id) {
                dynamic = dynamic.max(s);
            }
        }
        let dynamic_vector = if dynamic < 2 { 3 } else { dynamic };
        let mut t = NodeTypes { dynamic, ..Default::default() };
        for p in def.inputs {
            let dims = match p.ty {
                PortType::Dynamic => dynamic,
                PortType::DynamicVector => dynamic_vector,
                PortType::Texture => 0,
                other => other.dims().unwrap_or(1),
            };
            match (source(p.id), dims) {
                (Some(0), d) if d > 0 => {
                    return Err(GraphError::at(
                        &node.id,
                        format!("a Texture2D goes only into Sample Texture 2D's Texture, not into {}", p.label),
                    ));
                }
                (Some(s), 0) if s > 0 => {
                    return Err(GraphError::at(&node.id, "Texture takes a Texture2D property"));
                }
                _ => {}
            }
            t.inputs.insert(p.id, dims);
        }
        for o in def.outputs {
            let dims = match o.ty {
                PortType::Dynamic => dynamic,
                PortType::DynamicVector => dynamic_vector,
                PortType::FromMask => {
                    nodes::swizzle_mask(&node.option("mask")).map_err(|e| GraphError::at(&node.id, e))?.len() as u8
                }
                PortType::FromProperty => property_dims(graph, node)?,
                PortType::Texture => 0,
                other => other.dims().unwrap_or(1),
            };
            t.outputs.insert(o.id, dims);
        }
        types.insert(node.id.clone(), t);
    }
    Ok(types)
}

// ---------------------------------------------------------------------------
// Emitting
// ---------------------------------------------------------------------------

/// What an [`Emit::Code`] function gets.
pub struct EmitCtx<'a> {
    pub node: &'a GraphNode,
    pub graph: &'a ShaderGraph,
    inputs: HashMap<&'static str, String>,
    slots: &'a [PropertySlot],
    stage: Stage,
}

impl EmitCtx<'_> {
    /// The WGSL of an input port (wire or inline value).
    pub fn input(&self, id: &str) -> String {
        self.inputs.get(id).cloned().unwrap_or_else(|| "0.0".into())
    }

    /// The WGSL that reads a property (None if there is no such property).
    pub fn property_wgsl(&self, reference: &str) -> Option<String> {
        self.slots.iter().find(|s| s.reference == reference).map(|s| s.slot.wgsl())
    }

    /// The code is for the vertex stage (no derivatives there).
    pub fn vertex_stage(&self) -> bool {
        self.stage == Stage::Vertex
    }

    /// The texture slot this node's Texture input reads (see [`texture_index_of`]).
    pub fn texture_index(&self) -> u8 {
        texture_index_of(self.graph, self.slots, &self.node.id)
    }
}

/// The texture slot a Sample Texture 2D node reads: the slot of the Texture2D
/// property wired into its Texture input, else 0 (the object's `texture`).
pub fn texture_index_of(graph: &ShaderGraph, slots: &[PropertySlot], node: &str) -> u8 {
    let Some(e) = graph.edge_into(node, "Texture") else { return 0 };
    let Some(from) = graph.node(&e.from) else { return 0 };
    let reference = from.option("property");
    match slots.iter().find(|s| s.reference == reference).map(|s| s.slot) {
        Some(Slot::Texture(index)) => index,
        _ => 0,
    }
}

/// The helper that samples texture slot `index` (`lod`: the vertex stage's,
/// full size), e.g. `sg_sample_texture_2`.
pub fn texture_helper_name(index: u8, lod: bool) -> String {
    let mut name = String::from("sg_sample_texture");
    if index > 0 {
        name.push_str(&format!("_{}", index + 1));
    }
    if lod {
        name.push_str("_lod");
    }
    name
}

/// The code of [`texture_helper_name`]'s function.
fn texture_helper_code(index: u8, lod: bool) -> String {
    let name = texture_helper_name(index, lod);
    let (texture, sampler) = texture_bindings(index);
    let field = texture_field(index);
    if lod {
        format!(
            "// The ShaderMaterial's {field} in the vertex stage (no mipmap choice there: the full-size one).
fn {name}(uv: vec2<f32>) -> vec4<f32> {{
    return textureSampleLevel({texture}, {sampler}, uv, 0.0);
}}"
        )
    } else {
        format!(
            "// The ShaderMaterial's {field} (white when none).
fn {name}(uv: vec2<f32>) -> vec4<f32> {{
    return textureSample({texture}, {sampler}, uv);
}}"
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Fragment,
    Vertex,
}

/// The WGSL variable of a node's output.
pub fn var_name(node: &str, port: &str) -> String {
    format!("v_{node}_{}", port.to_ascii_lowercase())
}

struct Emitter<'a> {
    graph: &'a ShaderGraph,
    types: &'a HashMap<String, NodeTypes>,
    slots: &'a [PropertySlot],
}

impl Emitter<'_> {
    /// The WGSL for input `port` of `node`, as `dims` components.
    fn input(&self, node: &GraphNode, port: &PortDef, dims: u8) -> String {
        if let Some(e) = self.graph.edge_into(&node.id, port.id) {
            let from = self.types.get(&e.from).and_then(|t| t.outputs.get(e.from_port.as_str())).copied().unwrap_or(1);
            if from == 0 {
                return String::new();
            }
            return coerce(&var_name(&e.from, &e.from_port), from, dims);
        }
        match port.default {
            PortDefault::Value(_) => {
                let mut v = inline_value(node, port);
                if port.color {
                    for c in v.iter_mut().take(3) {
                        *c = srgb_to_linear(*c);
                    }
                }
                literal(v, dims)
            }
            PortDefault::Input(expr, from) => coerce(expr, from, dims),
            PortDefault::None => String::new(),
        }
    }

    /// The `let`s of one node (with its comment line first).
    fn node_lines(&self, node: &GraphNode, stage: Stage) -> Result<Vec<String>, GraphError> {
        let def = def_of(node)?;
        let types = self.types.get(&node.id).cloned().unwrap_or_default();
        let inputs: HashMap<&'static str, String> =
            def.inputs.iter().map(|p| (p.id, self.input(node, p, types.inputs.get(p.id).copied().unwrap_or(1)))).collect();
        let ctx = EmitCtx { node, graph: self.graph, inputs, slots: self.slots, stage };
        let mut lines = vec![format!("    // {} ({})", def.name, node.id)];
        for o in def.outputs {
            let dims = types.outputs.get(o.id).copied().unwrap_or(1);
            if dims == 0 {
                // A texture is not a value: Sample Texture 2D reads the property's texture slot.
                continue;
            }
            let expr = match o.emit {
                Emit::Template(t) => fill(t, node, &ctx).map_err(|e| GraphError::at(&node.id, e))?,
                Emit::Code(f) => f(&ctx).map_err(|e| GraphError::at(&node.id, e))?,
            };
            lines.push(format!("    let {} = {expr};", var_name(&node.id, o.id)));
        }
        Ok(lines)
    }
}

/// Fill a template: `{A}` = input A, `{@X}` = this node's output X.
fn fill(template: &str, node: &GraphNode, ctx: &EmitCtx) -> Result<String, String> {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let close = rest[open..].find('}').ok_or("unclosed { in a node template")? + open;
        let key = &rest[open + 1..close];
        match key.strip_prefix('@') {
            Some(own) => out.push_str(&var_name(&node.id, own)),
            None if ctx.inputs.contains_key(key) => out.push_str(&ctx.input(key)),
            None => return Err(format!("template names an unknown port {{{key}}}")),
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The nodes a stage needs: everything the given output ports read, transitively.
fn needed(graph: &ShaderGraph, ports: &[&str]) -> HashSet<String> {
    let mut stack: Vec<&str> =
        graph.edges.iter().filter(|e| e.to == OUTPUT_ID && ports.contains(&e.to_port.as_str())).map(|e| e.from.as_str()).collect();
    let mut seen = HashSet::new();
    while let Some(n) = stack.pop() {
        if seen.insert(n.to_string()) {
            stack.extend(graph.edges.iter().filter(|e| e.to == n).map(|e| e.from.as_str()));
        }
    }
    seen
}

/// Output ports of the fragment stage and their `GraphOutputs` fields.
const FRAGMENT_OUTPUTS: [(&str, &str); 8] = [
    ("BaseColor", "base_color"),
    ("Alpha", "alpha"),
    ("AlphaClipThreshold", "alpha_clip_threshold"),
    ("Emission", "emission"),
    ("Metallic", "metallic"),
    ("Smoothness", "smoothness"),
    ("NormalTS", "normal_ts"),
    ("Occlusion", "occlusion"),
];

pub const GRAPH_STRUCTS: &str = "\
// What the graph reads (filled by the entry points below).
struct GraphInputs {
    uv: vec2<f32>,
    object_position: vec3<f32>,
    position_world: vec3<f32>,
    normal_world: vec3<f32>,
    view_direction: vec3<f32>,
    vertex_rgba: vec4<f32>,
    position_screen: vec4<f32>,
    seconds: f32,
    delta_seconds: f32,
};

// What the Output node's Fragment ports receive.
struct GraphOutputs {
    base_color: vec3<f32>,
    alpha: f32,
    alpha_clip_threshold: f32,
    emission: vec3<f32>,
    metallic: f32,
    smoothness: f32,
    normal_ts: vec3<f32>,
    occlusion: f32,
};
";

/// The `sg_*` helper functions nodes call, by name, in dependency order.
pub const HELPERS: &[(&str, &str)] = &[
    (
        "sg_hash",
        "// A pseudo-random number in 0..1 for a 2D point.
fn sg_hash(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}",
    ),
    (
        "sg_value_noise",
        "// Smooth value noise in 0..1.
fn sg_value_noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = sg_hash(cell);
    let b = sg_hash(cell + vec2<f32>(1.0, 0.0));
    let c = sg_hash(cell + vec2<f32>(0.0, 1.0));
    let d = sg_hash(cell + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}",
    ),
    (
        "sg_simple_noise",
        "// Unity's Simple Noise: three octaves of value noise.
fn sg_simple_noise(uv: vec2<f32>, scale: f32) -> f32 {
    var t = 0.0;
    t += sg_value_noise(uv * scale) * 0.125;
    t += sg_value_noise(uv * scale * 0.5) * 0.25;
    t += sg_value_noise(uv * scale * 0.25) * 0.5;
    return t;
}",
    ),
    (
        "sg_gradient_dir",
        "// A random unit vector per lattice point.
fn sg_gradient_dir(p: vec2<f32>) -> vec2<f32> {
    let angle = sg_hash(p) * 6.2831853;
    return vec2<f32>(cos(angle), sin(angle));
}",
    ),
    (
        "sg_gradient_noise",
        "// Gradient (Perlin-style) noise, about 0..1.
fn sg_gradient_noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let da = dot(sg_gradient_dir(cell), f);
    let db = dot(sg_gradient_dir(cell + vec2<f32>(0.0, 1.0)), f - vec2<f32>(0.0, 1.0));
    let dc = dot(sg_gradient_dir(cell + vec2<f32>(1.0, 0.0)), f - vec2<f32>(1.0, 0.0));
    let dd = dot(sg_gradient_dir(cell + vec2<f32>(1.0, 1.0)), f - vec2<f32>(1.0, 1.0));
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    return mix(mix(da, db, u.y), mix(dc, dd, u.y), u.x) + 0.5;
}",
    ),
    (
        "sg_voronoi_offset",
        "// Where a Voronoi cell's point sits, moving with the angle offset.
fn sg_voronoi_offset(uv: vec2<f32>, angle_offset: f32) -> vec2<f32> {
    let m = mat2x2<f32>(15.27, 47.63, 99.41, 89.98);
    let r = fract(sin(m * uv) * 46839.32);
    return vec2<f32>(sin(r.y * angle_offset) * 0.5 + 0.5, cos(r.x * angle_offset) * 0.5 + 0.5);
}",
    ),
    (
        "sg_voronoi",
        "// Voronoi cells: x = distance to the nearest cell point, y = a random value of that cell.
fn sg_voronoi(uv: vec2<f32>, angle_offset: f32, cell_density: f32) -> vec2<f32> {
    let g = floor(uv * cell_density);
    let f = fract(uv * cell_density);
    var best = vec2<f32>(8.0, 0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let lattice = vec2<f32>(f32(x), f32(y));
            let offset = sg_voronoi_offset(lattice + g, angle_offset);
            let d = distance(lattice + offset, f);
            if d < best.x {
                best = vec2<f32>(d, offset.x);
            }
        }
    }
    return best;
}",
    ),
    (
        "sg_rotate",
        "// UV turned about a center by an angle in radians.
fn sg_rotate(uv: vec2<f32>, center: vec2<f32>, rotation: f32) -> vec2<f32> {
    let p = uv - center;
    let s = sin(rotation);
    let c = cos(rotation);
    return vec2<f32>(p.x * c - p.y * s, p.x * s + p.y * c) + center;
}",
    ),
    (
        "sg_checkerboard",
        "// Squares of two colors.
fn sg_checkerboard(uv: vec2<f32>, color_a: vec3<f32>, color_b: vec3<f32>, frequency: vec2<f32>) -> vec3<f32> {
    let c = floor(uv * frequency);
    let odd = (c.x + c.y) - 2.0 * floor((c.x + c.y) * 0.5);
    return mix(color_a, color_b, odd);
}",
    ),
    // (The texture samplers, one per texture slot and stage, are written by
    // `texture_helper_code`.)
];

/// The graph as WGSL.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Generated {
    /// The whole shader file.
    pub wgsl: String,
    /// The self-contained graph part (structs, helpers, graph functions).
    pub graph_code: String,
    /// The line of `wgsl` where `graph_code` starts (1-based).
    pub graph_line: u32,
    /// Where each node's code starts in `wgsl` (1-based line, node id), per stage.
    pub node_lines: Vec<(u32, String)>,
    /// Each property's slot, in Blackboard order.
    pub slots: Vec<PropertySlot>,
    /// It has a vertex stage (Position Offset is used).
    pub has_vertex: bool,
    /// Each node's port sizes (for wire colors and the API).
    pub types: HashMap<String, NodeTypes>,
    /// The shader of the depth prepass and shadow maps: with Alpha Clipping
    /// its `fragment` entry point discards what the main pass discards
    /// (`graph_clip`); without, a stub nothing uses.
    pub prepass_wgsl: String,
}

impl Generated {
    /// The node whose code holds line `line` of the WGSL (1-based).
    pub fn node_at_line(&self, line: u32) -> Option<&str> {
        self.node_lines.iter().filter(|(l, _)| *l <= line).max_by_key(|(l, _)| *l).map(|(_, n)| n.as_str()).filter(|_| {
            // Past the graph functions there are no nodes.
            line < self.graph_line + self.graph_code.lines().count() as u32
        })
    }
}

/// Whether the Output node's port has a wire or a value other than its default.
fn output_used(graph: &ShaderGraph, port: &str) -> bool {
    if graph.edge_into(OUTPUT_ID, port).is_some() {
        return true;
    }
    let Some(def) = nodes::OUTPUT.input(port) else { return false };
    match (graph.node(OUTPUT_ID).and_then(|n| n.values.get(port)), def.default) {
        (Some(v), PortDefault::Value(d)) => v[..3] != d[..3],
        _ => false,
    }
}

/// Write the shader for `graph`; `source` names the file in the header.
pub fn generate(graph: &ShaderGraph, source: &str) -> Result<Generated, GraphError> {
    check(graph)?;
    let order = topo_order(graph)?;
    let slots = allocate_slots(&graph.properties)?;
    let types = resolve_types(graph, &order)?;
    let emitter = Emitter { graph, types: &types, slots: &slots };
    let output = graph.node(OUTPUT_ID).ok_or_else(|| GraphError::new("no Output node"))?;
    let fragment_ports: Vec<&str> = FRAGMENT_OUTPUTS.iter().map(|(p, _)| *p).collect();
    let fragment_nodes = needed(graph, &fragment_ports);
    let has_vertex = output_used(graph, "PositionOffset");
    let vertex_nodes = if has_vertex { needed(graph, &["PositionOffset"]) } else { HashSet::new() };
    let lit = graph.settings.lighting == Lighting::Lit;
    let uses_normal = lit && output_used(graph, "NormalTS");
    let clips = graph.settings.alpha_clip;
    let clip_nodes = if clips { needed(graph, &["Alpha", "AlphaClipThreshold"]) } else { HashSet::new() };

    // Helpers the used nodes call; the texture samplers per slot and stage.
    let mut helper_names: HashSet<&str> = HashSet::new();
    let mut texture_helpers: BTreeSet<(u8, bool)> = BTreeSet::new();
    for n in graph.nodes.iter() {
        let (fragment, vertex) = (fragment_nodes.contains(&n.id) || clip_nodes.contains(&n.id), vertex_nodes.contains(&n.id));
        if !fragment && !vertex {
            continue;
        }
        helper_names.extend(def_of(n)?.helpers.iter().copied());
        if n.kind == "SampleTexture2D" {
            let index = texture_index_of(graph, &slots, &n.id);
            if fragment {
                texture_helpers.insert((index, false));
            }
            if vertex {
                texture_helpers.insert((index, true));
            }
        }
    }

    let mut lines: Vec<String> = Vec::new();
    let mut node_lines: Vec<(u32, String)> = Vec::new();

    // 1. Header.
    let file = source.rsplit('/').next().unwrap_or(source);
    lines.push(format!("// Generated by the Shader Graph from {file}. Don't edit this text: open the"));
    lines.push("// graph (double-click it in the Assets panel), change it and Save.".into());
    if !graph.properties.is_empty() {
        lines.push("//".into());
        lines.push("// Properties (set per object on its ShaderMaterial):".into());
        for (p, s) in graph.properties.iter().zip(&slots) {
            let what = match p.kind {
                PropertyType::Range { min, max } => format!("Range {min}..{max}"),
                k => k.name().to_string(),
            };
            lines.push(format!("//   {}  {} ({what} property {})", s.slot.field(), clean_label(&p.name), p.reference));
        }
    }
    let s = &graph.settings;
    lines.push(format!(
        "// shader_graph: {} {} {}{}",
        if s.surface == SurfaceType::Transparent { "transparent" } else { "opaque" },
        if lit { "lit" } else { "unlit" },
        if s.two_sided { "two_sided" } else { "one_sided" },
        if clips { " alpha_clip" } else { "" },
    ));
    lines.push(String::new());
    lines.push("#import bevy_pbr::forward_io::{Vertex, VertexOutput}".into());
    let mut imports: Vec<&str> = vec!["material"];
    imports.extend(MATERIAL_TEXTURE_NAMES);
    imports.extend([
        "time", "delta_time", "mesh_uv", "world_position", "local_position", "world_normal", "view_dir", "vertex_color", "screen_position",
    ]);
    if lit {
        imports.extend(["shade_graph", "perturb_normal"]);
    } else {
        imports.push("finish");
    }
    if has_vertex {
        imports.extend([
            "vertex_uv",
            "vertex_local_position",
            "vertex_world_position",
            "vertex_world_normal",
            "vertex_color_of",
            "view_dir_from",
            "vertex_screen_position",
            "displaced",
        ]);
    }
    lines.push(format!("#import editor::shader_material::{{{}}}", imports.join(", ")));
    lines.push(String::new());

    // 2. The graph (self-contained).
    let graph_start = lines.len();
    lines.push("// ---- The graph ----------------------------------------------------------".into());
    lines.push(String::new());
    lines.extend(GRAPH_STRUCTS.lines().map(str::to_string));
    for (name, code) in HELPERS {
        if helper_names.contains(name) {
            lines.push(String::new());
            lines.extend(code.lines().map(str::to_string));
        }
    }
    for (index, lod) in &texture_helpers {
        lines.push(String::new());
        lines.extend(texture_helper_code(*index, *lod).lines().map(str::to_string));
    }
    lines.push(String::new());
    lines.push("// The Fragment stage: one `let` per node output, in the order they are needed.".into());
    lines.push("fn graph_surface(i: GraphInputs) -> GraphOutputs {".into());
    for &k in &order {
        let n = &graph.nodes[k];
        if fragment_nodes.contains(&n.id) {
            node_lines.push((lines.len() as u32 + 1, n.id.clone()));
            lines.extend(emitter.node_lines(n, Stage::Fragment)?);
        }
    }
    node_lines.push((lines.len() as u32 + 1, OUTPUT_ID.to_string()));
    lines.push("    // Output".into());
    lines.push("    var o: GraphOutputs;".into());
    for (port, field) in FRAGMENT_OUTPUTS {
        let def = nodes::OUTPUT.input(port).ok_or_else(|| GraphError::new(format!("Output has no {port}")))?;
        let dims = def.ty.dims().unwrap_or(1);
        lines.push(format!("    o.{field} = {};", emitter.input(output, def, dims)));
    }
    lines.push("    return o;".into());
    lines.push("}".into());
    if has_vertex {
        lines.push(String::new());
        lines.push("// The Vertex stage: how far each vertex moves, in object space.".into());
        lines.push("fn graph_vertex(i: GraphInputs) -> vec3<f32> {".into());
        for &k in &order {
            let n = &graph.nodes[k];
            if vertex_nodes.contains(&n.id) {
                node_lines.push((lines.len() as u32 + 1, n.id.clone()));
                lines.extend(emitter.node_lines(n, Stage::Vertex)?);
            }
        }
        let def = nodes::OUTPUT.input("PositionOffset").ok_or_else(|| GraphError::new("Output has no Position Offset"))?;
        node_lines.push((lines.len() as u32 + 1, OUTPUT_ID.to_string()));
        lines.push(format!("    return {};", emitter.input(output, def, 3)));
        lines.push("}".into());
    }
    if clips {
        lines.push(String::new());
        lines.push("// Alpha Clipping alone (alpha, threshold): the depth prepass and shadows discard with it.".into());
        lines.push("fn graph_clip(i: GraphInputs) -> vec2<f32> {".into());
        for &k in &order {
            let n = &graph.nodes[k];
            if clip_nodes.contains(&n.id) {
                node_lines.push((lines.len() as u32 + 1, n.id.clone()));
                lines.extend(emitter.node_lines(n, Stage::Fragment)?);
            }
        }
        let port = |id: &str| nodes::OUTPUT.input(id).ok_or_else(|| GraphError::new(format!("Output has no {id}")));
        node_lines.push((lines.len() as u32 + 1, OUTPUT_ID.to_string()));
        lines.push(format!(
            "    return vec2<f32>({}, {});",
            emitter.input(output, port("Alpha")?, 1),
            emitter.input(output, port("AlphaClipThreshold")?, 1)
        ));
        lines.push("}".into());
    }
    let graph_end = lines.len();

    // 3. Entry points.
    lines.push(String::new());
    lines.push("// ---- Entry points ---------------------------------------------------------".into());
    if has_vertex {
        lines.push(String::new());
        lines.extend(
            "@vertex
fn vertex(v: Vertex) -> VertexOutput {
    var i: GraphInputs;
    i.uv = vertex_uv(v);
    i.object_position = vertex_local_position(v);
    i.position_world = vertex_world_position(v);
    i.normal_world = vertex_world_normal(v);
    i.view_direction = view_dir_from(i.position_world);
    i.vertex_rgba = vertex_color_of(v);
    i.position_screen = vertex_screen_position(i.position_world);
    i.seconds = time();
    i.delta_seconds = delta_time();
    return displaced(v, graph_vertex(i));
}"
            .lines()
            .map(str::to_string),
        );
    }
    lines.push(String::new());
    lines.extend(
        "@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    var i: GraphInputs;
    i.uv = mesh_uv(in);
    i.object_position = local_position(in);
    i.position_world = world_position(in);
    i.normal_world = world_normal(in, is_front);
    i.view_direction = view_dir(in);
    i.vertex_rgba = vertex_color(in);
    i.position_screen = screen_position(in);
    i.seconds = time();
    i.delta_seconds = delta_time();
    let o = graph_surface(i);"
            .lines()
            .map(str::to_string),
    );
    if lit {
        if uses_normal {
            lines.push("    let normal = perturb_normal(in, is_front, o.normal_ts);".into());
        } else {
            lines.push("    let normal = i.normal_world;".into());
        }
        lines.push(
            "    let color = shade_graph(in, is_front, vec4<f32>(o.base_color, o.alpha), o.emission, normal, o.metallic, 1.0 - o.smoothness, o.occlusion);"
                .into(),
        );
    } else {
        lines.push("    let color = finish(in, vec4<f32>(o.base_color + o.emission, o.alpha));".into());
    }
    if s.alpha_clip {
        lines.push("    if o.alpha < o.alpha_clip_threshold {".into());
        lines.push("        discard;".into());
        lines.push("    }".into());
    }
    lines.push("    return color;".into());
    lines.push("}".into());

    let graph_code = lines[graph_start..graph_end].join("\n") + "\n";
    let mut wgsl = lines.join("\n");
    wgsl.push('\n');
    let prepass_wgsl = if clips { prepass_shader(file, &graph_code) } else { prepass_stub(file) };
    Ok(Generated { wgsl, graph_code, graph_line: graph_start as u32 + 1, node_lines, slots, has_vertex, types, prepass_wgsl })
}

/// The texture and sampler names both preludes export.
const MATERIAL_TEXTURE_NAMES: [&str; 8] = [
    "material_texture",
    "material_sampler",
    "material_texture_2",
    "material_sampler_2",
    "material_texture_3",
    "material_sampler_3",
    "material_texture_4",
    "material_sampler_4",
];

/// What the prepass shader imports from `editor::shader_material_prepass`
/// (none equals a field of Bevy's prepass VertexOutput: naga_oil renames
/// imported names in the whole text).
const PREPASS_IMPORTS: [&str; 9] = [
    "clip_time",
    "clip_delta_time",
    "clip_uv",
    "clip_world_position",
    "clip_local_position",
    "clip_world_normal",
    "clip_view_dir",
    "clip_vertex_color",
    "clip_screen_position",
];

/// The prepass shader of a graph with Alpha Clipping: the graph code, its
/// inputs filled from Bevy's prepass vertex data, and a `fragment` entry
/// point that discards like the main pass and writes what the prepass
/// writes (normals, motion vectors; nothing in a shadow map).
fn prepass_shader(file: &str, graph_code: &str) -> String {
    let mut imports: Vec<&str> = vec!["material"];
    imports.extend(MATERIAL_TEXTURE_NAMES);
    imports.extend(PREPASS_IMPORTS);
    let mut out = format!(
        "// Generated by the Shader Graph from {file}: its Alpha Clipping in the depth
// prepass and the shadow maps (the graph's #prepass shader). Don't edit.

#import bevy_pbr::prepass_io::VertexOutput
#import bevy_pbr::prepass_bindings::previous_view_uniforms
#import bevy_pbr::mesh_view_bindings::view
#import editor::shader_material_prepass::{{{}}}

",
        imports.join(", ")
    );
    out.push_str(graph_code);
    out.push_str(PREPASS_ENTRY);
    out
}

/// The `#prepass` shader of a graph without Alpha Clipping (nothing uses it;
/// the label exists so loading it never fails).
fn prepass_stub(file: &str) -> String {
    format!(
        "// Generated by the Shader Graph from {file}: no Alpha Clipping, so the
// depth prepass and shadows use Bevy's own shader and this is not used.

@fragment
fn fragment() {{
}}
"
    )
}

/// The prepass shader's inputs and entry points (see `prepass_shader`).
const PREPASS_ENTRY: &str = "
// ---- Entry points (depth prepass, shadow maps) ----------------------------

fn clip_inputs(in: VertexOutput, is_front: bool) -> GraphInputs {
    var i: GraphInputs;
    i.uv = clip_uv(in);
    i.object_position = clip_local_position(in);
    i.position_world = clip_world_position(in);
    i.normal_world = clip_world_normal(in, is_front);
    i.view_direction = clip_view_dir(in);
    i.vertex_rgba = clip_vertex_color(in);
    i.position_screen = clip_screen_position(in);
    i.seconds = clip_time();
    i.delta_seconds = clip_delta_time();
    return i;
}

#ifdef PREPASS_FRAGMENT
// What the prepass writes (Bevy's prepass_io::FragmentOutput).
struct ClipOutput {
#ifdef NORMAL_PREPASS
    @location(0) normal: vec4<f32>,
#endif
#ifdef MOTION_VECTOR_PREPASS
    @location(1) motion_vector: vec2<f32>,
#endif
#ifdef DEFERRED_PREPASS
    @location(2) deferred: vec4<u32>,
    @location(3) deferred_lighting_pass_id: u32,
#endif
#ifdef UNCLIPPED_DEPTH_ORTHO_EMULATION
    @builtin(frag_depth) frag_depth: f32,
#endif
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> ClipOutput {
    let clip = graph_clip(clip_inputs(in, is_front));
    if clip.x < clip.y {
        discard;
    }
    var out: ClipOutput;
#ifdef NORMAL_PREPASS
    out.normal = vec4<f32>(in.world_normal * 0.5 + vec3<f32>(0.5), 1.0);
#endif
#ifdef UNCLIPPED_DEPTH_ORTHO_EMULATION
    out.frag_depth = in.unclipped_depth;
#endif
#ifdef MOTION_VECTOR_PREPASS
    let clip_position_t = view.unjittered_clip_from_world * in.world_position;
    let clip_position = clip_position_t.xy / clip_position_t.w;
    let previous_clip_position_t = previous_view_uniforms.clip_from_world * in.previous_world_position;
    let previous_clip_position = previous_clip_position_t.xy / previous_clip_position_t.w;
    out.motion_vector = (clip_position - previous_clip_position) * vec2<f32>(0.5, -0.5);
#endif
#ifdef DEFERRED_PREPASS
    // (A ShaderMaterial is drawn forward: never deferred.)
    out.deferred_lighting_pass_id = 1u;
#endif
    return out;
}
#else
@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) {
    let clip = graph_clip(clip_inputs(in, is_front));
    if clip.x < clip.y {
        discard;
    }
}
#endif
";

/// A property name as a header label: the Inspector cuts labels at `(`, `,` and `;`.
fn clean_label(name: &str) -> String {
    let s: String = name.chars().map(|c| if matches!(c, '(' | ')' | ',' | ';') { ' ' } else { c }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() { "property".into() } else { s }
}

// ---------------------------------------------------------------------------
// Checking the WGSL with naga
// ---------------------------------------------------------------------------

/// Stand-ins for the prelude's material bindings, so the graph part compiles
/// on its own.
pub const MATERIAL_STUBS: &str = "\
struct ShaderMaterial {
    color: vec4<f32>,
    secondary_color: vec4<f32>,
    params: vec4<f32>,
    extra_params: vec4<f32>,
    roughness: f32,
    metallic: f32,
    flags: u32,
    property_block: array<vec4<f32>, 16>,
};
@group(2) @binding(100) var<uniform> material: ShaderMaterial;
@group(2) @binding(101) var material_texture: texture_2d<f32>;
@group(2) @binding(102) var material_sampler: sampler;
@group(2) @binding(103) var material_texture_2: texture_2d<f32>;
@group(2) @binding(104) var material_sampler_2: sampler;
@group(2) @binding(105) var material_texture_3: texture_2d<f32>;
@group(2) @binding(106) var material_sampler_3: sampler;
@group(2) @binding(107) var material_texture_4: texture_2d<f32>;
@group(2) @binding(108) var material_sampler_4: sampler;
";

/// Parse and validate WGSL with naga: Ok, or the message and its line.
pub fn naga_check(source: &str) -> Result<(), (String, Option<u32>)> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| (e.message().to_string(), e.location(source).map(|l| l.line_number)))?;
    let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::default());
    validator.validate(&module).map_err(|e| {
        let text = e.emit_to_string(source);
        let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("validation error").trim().to_string();
        (first.trim_start_matches("error:").trim().to_string(), e.location(source).map(|l| l.line_number))
    })?;
    Ok(())
}

/// The graph part with stubs and test entry points, as one WGSL module.
pub fn check_module(generated: &Generated) -> (String, u32) {
    let mut src = String::from(MATERIAL_STUBS);
    let offset = src.lines().count() as u32;
    src.push_str(&generated.graph_code);
    src.push_str(
        "
@fragment
fn sg_check_fragment(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    var i: GraphInputs;
    let o = graph_surface(i);
    return vec4<f32>(o.base_color + o.emission, o.alpha);
}
",
    );
    if generated.has_vertex {
        src.push_str(
            "
@vertex
fn sg_check_vertex() -> @builtin(position) vec4<f32> {
    var i: GraphInputs;
    return vec4<f32>(graph_vertex(i), 1.0);
}
",
        );
    }
    if generated.graph_code.contains("fn graph_clip(") {
        src.push_str(
            "
@fragment
fn sg_check_clip(@builtin(position) p: vec4<f32>) {
    var i: GraphInputs;
    let clip = graph_clip(i);
    if clip.x < clip.y {
        discard;
    }
}
",
        );
    }
    (src, offset)
}

/// Check the generated graph code with naga (no GPU needed). An error names
/// the line of [`Generated::wgsl`] and the node whose code it is.
pub fn validate(generated: &Generated) -> Result<(), GraphError> {
    let (src, offset) = check_module(generated);
    naga_check(&src).map_err(|(message, line)| {
        let line = line.and_then(|l| l.checked_sub(offset)).filter(|l| *l >= 1).map(|l| l - 1 + generated.graph_line);
        GraphError { message, node: line.and_then(|l| generated.node_at_line(l)).map(str::to_string), line }
    })
}

#[cfg(test)]
mod tests {
    use super::super::{GraphEdge, GraphSettings, ops};
    use super::*;

    /// The prelude functions the entry points call, as stubs, so whole
    /// generated files can be checked with naga too.
    const PRELUDE_STUBS: &str = "
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};
struct Vertex {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};
fn time() -> f32 { return 0.0; }
fn delta_time() -> f32 { return 0.0; }
fn mesh_uv(in: VertexOutput) -> vec2<f32> { return in.uv; }
fn world_position(in: VertexOutput) -> vec3<f32> { return in.world_position.xyz; }
fn local_position(in: VertexOutput) -> vec3<f32> { return in.world_position.xyz; }
fn world_normal(in: VertexOutput, is_front: bool) -> vec3<f32> { return normalize(in.world_normal); }
fn view_dir(in: VertexOutput) -> vec3<f32> { return vec3<f32>(0.0, 0.0, 1.0); }
fn vertex_color(in: VertexOutput) -> vec4<f32> { return vec4<f32>(1.0); }
fn screen_position(in: VertexOutput) -> vec4<f32> { return in.position; }
fn perturb_normal(in: VertexOutput, is_front: bool, n: vec3<f32>) -> vec3<f32> { return n; }
fn shade_graph(in: VertexOutput, is_front: bool, color: vec4<f32>, emissive: vec3<f32>, normal: vec3<f32>, metallic: f32, roughness: f32, occlusion: f32) -> vec4<f32> { return color; }
fn finish(in: VertexOutput, color: vec4<f32>) -> vec4<f32> { return color; }
fn vertex_uv(v: Vertex) -> vec2<f32> { return v.uv; }
fn vertex_local_position(v: Vertex) -> vec3<f32> { return v.position; }
fn vertex_world_position(v: Vertex) -> vec3<f32> { return v.position; }
fn vertex_world_normal(v: Vertex) -> vec3<f32> { return v.normal; }
fn vertex_color_of(v: Vertex) -> vec4<f32> { return vec4<f32>(1.0); }
fn view_dir_from(p: vec3<f32>) -> vec3<f32> { return normalize(-p); }
fn vertex_screen_position(p: vec3<f32>) -> vec4<f32> { return vec4<f32>(p, 1.0); }
fn displaced(v: Vertex, offset: vec3<f32>) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(v.position + offset, 1.0);
    out.world_position = vec4<f32>(v.position + offset, 1.0);
    out.world_normal = v.normal;
    out.uv = v.uv;
    return out;
}
";

    /// Bevy's shader imports (naga_oil) rename every imported name in the
    /// text, field accesses too: `i.world_normal` broke once a function
    /// `world_normal` was imported. No field may share an imported name.
    fn check_imported_names(wgsl: &str, body: &str) {
        for line in wgsl.lines().filter(|l| l.starts_with("#import")) {
            let names: Vec<&str> = match (line.find('{'), line.rfind('}')) {
                (Some(a), Some(b)) => line[a + 1..b].split(',').map(str::trim).filter(|n| !n.is_empty()).collect(),
                _ => line.rsplit("::").next().map(str::trim).into_iter().collect(),
            };
            for name in names {
                let needle = format!(".{name}");
                for (k, _) in body.match_indices(&needle) {
                    let next = body[k + needle.len()..].chars().next();
                    let whole = !next.is_some_and(|c| c.is_alphanumeric() || c == '_');
                    assert!(!whole, "`{needle}` reads a field named like the imported `{name}` (naga_oil renames it)\n{body}");
                }
            }
        }
    }

    /// The whole generated file (imports dropped) with stubs: must validate.
    fn check_whole(g: &Generated) {
        let body: String = g.wgsl.lines().filter(|l| !l.starts_with("#import")).collect::<Vec<_>>().join("\n");
        let src = format!("{MATERIAL_STUBS}{PRELUDE_STUBS}{body}\n");
        if let Err((msg, line)) = naga_check(&src) {
            panic!("generated shader doesn't validate: {msg} (line {line:?})\n{src}");
        }
        check_imported_names(&g.wgsl, &body);
        check_prepass(g);
    }

    /// Bevy's prepass I/O and the `editor::shader_material_prepass` functions, as stubs.
    const PREPASS_STUBS: &str = "
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(2) world_normal: vec3<f32>,
    @location(4) world_position: vec4<f32>,
    @location(5) previous_world_position: vec4<f32>,
    @location(6) unclipped_depth: f32,
    @location(7) @interpolate(flat) instance_index: u32,
};
struct View {
    unjittered_clip_from_world: mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> view: View;
struct PreviousViewUniforms {
    clip_from_world: mat4x4<f32>,
};
@group(0) @binding(2) var<uniform> previous_view_uniforms: PreviousViewUniforms;
fn clip_time() -> f32 { return 0.0; }
fn clip_delta_time() -> f32 { return 0.0; }
fn clip_uv(in: VertexOutput) -> vec2<f32> { return in.uv; }
fn clip_world_position(in: VertexOutput) -> vec3<f32> { return in.world_position.xyz; }
fn clip_local_position(in: VertexOutput) -> vec3<f32> { return in.world_position.xyz; }
fn clip_world_normal(in: VertexOutput, is_front: bool) -> vec3<f32> { return normalize(in.world_normal); }
fn clip_view_dir(in: VertexOutput) -> vec3<f32> { return vec3<f32>(0.0, 0.0, 1.0); }
fn clip_vertex_color(in: VertexOutput) -> vec4<f32> { return vec4<f32>(1.0); }
fn clip_screen_position(in: VertexOutput) -> vec4<f32> { return in.position; }
";

    /// `#ifdef` / `#else` / `#endif` with these shader defs (naga_oil's, for the test).
    fn preprocess(src: &str, defs: &[&str]) -> String {
        let mut stack: Vec<(bool, bool)> = Vec::new(); // (this branch on, the parent on)
        let mut out = Vec::new();
        for line in src.lines() {
            let t = line.trim();
            let on = stack.last().is_none_or(|(a, _)| *a);
            if let Some(def) = t.strip_prefix("#ifdef ") {
                stack.push((on && defs.contains(&def.trim()), on));
            } else if t == "#else" {
                let (a, parent) = stack.pop().expect("#else without #ifdef");
                stack.push((parent && !a, parent));
            } else if t.starts_with("#endif") {
                stack.pop().expect("#endif without #ifdef");
            } else if on && !t.starts_with("#import") {
                out.push(line);
            }
        }
        assert!(stack.is_empty(), "an #ifdef is not closed");
        out.join("\n")
    }

    /// The `#prepass` shader validates in a shadow pass (no defs), a normal +
    /// motion vector prepass and with emulated unclipped depth.
    fn check_prepass(g: &Generated) {
        for defs in [&[][..], &["PREPASS_FRAGMENT", "NORMAL_PREPASS", "MOTION_VECTOR_PREPASS"][..], &["PREPASS_FRAGMENT", "UNCLIPPED_DEPTH_ORTHO_EMULATION"][..]] {
            let body = preprocess(&g.prepass_wgsl, defs);
            let src = format!("{MATERIAL_STUBS}{PREPASS_STUBS}{body}\n");
            if let Err((msg, line)) = naga_check(&src) {
                panic!("the prepass shader doesn't validate with {defs:?}: {msg} (line {line:?})\n{src}");
            }
            check_imported_names(&g.prepass_wgsl, &body);
        }
    }

    fn generate_ok(g: &ShaderGraph) -> Generated {
        let out = generate(g, "shaders/test.shadergraph.ron").unwrap_or_else(|e| panic!("{e}\n{g:#?}"));
        if let Err(e) = validate(&out) {
            panic!("{e} (line {:?})\n{}", e.line, out.wgsl);
        }
        check_whole(&out);
        out
    }

    fn graph() -> ShaderGraph {
        let mut g = ShaderGraph::default();
        g.ensure_output();
        g
    }

    fn add(g: &mut ShaderGraph, kind: &str) -> String {
        ops::apply(g, &GraphOp::add(kind, [0.0, 0.0])).unwrap().remove(0)
    }

    fn wire(g: &mut ShaderGraph, from: &str, from_port: &str, to: &str, to_port: &str) {
        ops::apply(g, &GraphOp::Connect { from: from.into(), from_port: from_port.into(), to: to.into(), to_port: to_port.into() })
            .unwrap_or_else(|e| panic!("{from}.{from_port} -> {to}.{to_port}: {e}"));
    }

    use super::super::GraphOp;

    #[test]
    fn coercion_like_unity() {
        assert_eq!(coerce("a", 1, 3), "vec3<f32>(a)");
        assert_eq!(coerce("a", 4, 2), "(a).xy");
        assert_eq!(coerce("a", 3, 1), "(a).x");
        assert_eq!(coerce("a", 2, 4), "vec4<f32>(a, 0.0, 0.0)");
        assert_eq!(coerce("a", 3, 3), "a");
        assert_eq!(literal([1.0, -2.5, 0.0, 0.0], 2), "vec2<f32>(1.0, (-2.5))");
        assert_eq!(literal([0.25, 0.0, 0.0, 0.0], 1), "0.25f");
        assert_eq!(literal([-3.0, 0.0, 0.0, 0.0], 1), "(-3.0f)");
        assert_eq!(float_literal(f32::NAN), "0.0");
    }

    #[test]
    fn dynamic_ports_take_the_widest_wire() {
        let mut g = graph();
        let uv = add(&mut g, "UV");
        let t = add(&mut g, "Time");
        let a = add(&mut g, "Add");
        wire(&mut g, &uv, "Out", &a, "A");
        wire(&mut g, &t, "Time", &a, "B");
        let sw = add(&mut g, "Swizzle");
        ops::apply(&mut g, &GraphOp::SetOption { node: sw.clone(), option: "mask".into(), value: "xyx".into() }).unwrap();
        wire(&mut g, &a, "Out", &sw, "In");
        wire(&mut g, &sw, "Out", OUTPUT_ID, "BaseColor");
        let out = generate_ok(&g);
        let types = &out.types[&a];
        assert_eq!(types.outputs["Out"], 2, "UV (2) + Time (1) = Vector2");
        assert!(out.wgsl.contains(&format!("let {} = {} + vec2<f32>({});", var_name(&a, "Out"), var_name(&uv, "Out"), var_name(&t, "Time"))), "{}", out.wgsl);
        assert_eq!(out.types[&sw].outputs["Out"], 3);
        assert!(out.wgsl.contains(&format!("vec4<f32>({}, 0.0, 0.0)", var_name(&a, "Out"))), "Swizzle pads to vec4: {}", out.wgsl);
    }

    /// Every node kind, wired into the outputs it can feed, generates WGSL
    /// that validates (fragment and vertex stage).
    #[test]
    fn every_node_kind_validates() {
        for def in nodes::NODES {
            for vertex in [false, true] {
                let mut g = graph();
                g.properties.push(GraphProperty {
                    name: "Tint".into(),
                    reference: "_Tint".into(),
                    kind: PropertyType::Color,
                    default: [1.0, 0.5, 0.2, 1.0],
                    texture: String::new(),
                });
                let id = add(&mut g, def.kind);
                if def.kind == "Property" {
                    ops::apply(&mut g, &GraphOp::SetOption { node: id.clone(), option: "property".into(), value: "_Tint".into() }).unwrap();
                }
                let target = if vertex { "PositionOffset" } else { "BaseColor" };
                for (k, o) in def.visible_outputs().enumerate() {
                    let port = if k == 0 { target } else { ["Emission", "Alpha", "Metallic", "Smoothness", "Occlusion"][(k - 1) % 5] };
                    let port = if vertex && k > 0 { continue } else { port };
                    wire(&mut g, &id, o.id, OUTPUT_ID, port);
                }
                let out = generate(&g, "t.shadergraph.ron").unwrap_or_else(|e| panic!("{}: {e}", def.kind));
                if let Err(e) = validate(&out) {
                    panic!("{} ({}): {e} (line {:?})\n{}", def.kind, if vertex { "vertex" } else { "fragment" }, e.line, out.wgsl);
                }
                check_whole(&out);
                assert!(out.wgsl.contains(&format!("// {} ({id})", def.name)), "{}: node comment", def.kind);
            }
        }
    }

    /// Inputs of every kind fed by a Vector4 and by a Float (truncate / broadcast).
    #[test]
    fn every_input_takes_floats_and_vectors() {
        for def in nodes::NODES.iter().filter(|d| !d.inputs.is_empty()) {
            for source in ["Float", "Vector4"] {
                let mut g = graph();
                let id = add(&mut g, def.kind);
                let src = add(&mut g, source);
                for p in def.inputs.iter().filter(|p| p.ty != PortType::Texture) {
                    wire(&mut g, &src, "Out", &id, p.id);
                }
                if let Some(o) = def.visible_outputs().next() {
                    wire(&mut g, &id, o.id, OUTPUT_ID, "Emission");
                }
                let out = generate(&g, "t.shadergraph.ron").unwrap_or_else(|e| panic!("{} from {source}: {e}", def.kind));
                if let Err(e) = validate(&out) {
                    panic!("{} from {source}: {e}\n{}", def.kind, out.wgsl);
                }
            }
        }
    }

    #[test]
    fn hologram_like_graph() {
        // Fresnel x color + scrolling lines + a time pulse, transparent, two-sided, unlit.
        let mut g = graph();
        g.settings = GraphSettings { surface: SurfaceType::Transparent, lighting: Lighting::Unlit, two_sided: true, alpha_clip: false };
        ops::apply(&mut g, &GraphOp::AddProperty { name: "Rim Color".into(), reference: None, kind: PropertyType::Color, default: Some([0.2, 0.9, 1.0, 1.0]), texture: None }).unwrap();
        ops::apply(&mut g, &GraphOp::AddProperty { name: "Speed".into(), reference: None, kind: PropertyType::Range { min: 0.0, max: 5.0 }, default: Some([1.0; 4]), texture: None }).unwrap();
        let fresnel = add(&mut g, "FresnelEffect");
        ops::apply(&mut g, &GraphOp::SetValue { node: fresnel.clone(), port: "Power".into(), value: [3.0, 0.0, 0.0, 0.0] }).unwrap();
        let rim = add(&mut g, "Property");
        ops::apply(&mut g, &GraphOp::SetOption { node: rim.clone(), option: "property".into(), value: "_RimColor".into() }).unwrap();
        let mul = add(&mut g, "Multiply");
        wire(&mut g, &fresnel, "Out", &mul, "A");
        wire(&mut g, &rim, "Out", &mul, "B");
        let pos = add(&mut g, "Position");
        ops::apply(&mut g, &GraphOp::SetOption { node: pos.clone(), option: "space".into(), value: "World".into() }).unwrap();
        let split = add(&mut g, "Split");
        wire(&mut g, &pos, "Out", &split, "In");
        let time = add(&mut g, "Time");
        let speed = add(&mut g, "Property");
        ops::apply(&mut g, &GraphOp::SetOption { node: speed.clone(), option: "property".into(), value: "_Speed".into() }).unwrap();
        let scroll = add(&mut g, "Multiply");
        wire(&mut g, &time, "Time", &scroll, "A");
        wire(&mut g, &speed, "Out", &scroll, "B");
        let lines = add(&mut g, "Add");
        wire(&mut g, &split, "G", &lines, "A");
        wire(&mut g, &scroll, "Out", &lines, "B");
        let frac = add(&mut g, "Fraction");
        wire(&mut g, &lines, "Out", &frac, "In");
        let step = add(&mut g, "Step");
        wire(&mut g, &frac, "Out", &step, "In");
        let alpha = add(&mut g, "Add");
        wire(&mut g, &step, "Out", &alpha, "A");
        wire(&mut g, &fresnel, "Out", &alpha, "B");
        wire(&mut g, &mul, "Out", OUTPUT_ID, "BaseColor");
        wire(&mut g, &alpha, "Out", OUTPUT_ID, "Alpha");
        let out = generate_ok(&g);
        assert!(out.wgsl.contains("// shader_graph: transparent unlit two_sided"));
        assert!(out.wgsl.contains("//   color  Rim Color (Color property _RimColor)"), "{}", out.wgsl);
        assert!(out.wgsl.contains("//   params.x  Speed (Range 0..5 property _Speed)"), "{}", out.wgsl);
        assert!(out.wgsl.contains("material.params.x") && out.wgsl.contains("finish(in"));
        assert!(!out.has_vertex && !out.wgsl.contains("@vertex"));
        // The Inspector reads the header like a hand-written shader's.
        let rows = crate::docs::parse(&out.wgsl);
        assert_eq!(rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["Rim Color", "Speed"]);
        assert_eq!(
            crate::docs::surface(&out.wgsl),
            Some(crate::docs::SurfaceOptions { transparent: true, unlit: true, double_sided: true, alpha_clip: false })
        );
        assert!(!out.graph_code.contains("graph_clip") && out.prepass_wgsl.contains("not used"));
    }

    #[test]
    fn lit_graph_with_normal_clip_and_vertex() {
        let mut g = graph();
        g.settings.alpha_clip = true;
        ops::apply(&mut g, &GraphOp::AddProperty { name: "Main Tex".into(), reference: None, kind: PropertyType::Texture2D, default: None, texture: Some("textures/a.png".into()) }).unwrap();
        let tex = add(&mut g, "Property");
        ops::apply(&mut g, &GraphOp::SetOption { node: tex.clone(), option: "property".into(), value: "_MainTex".into() }).unwrap();
        let sample = add(&mut g, "SampleTexture2D");
        wire(&mut g, &tex, "Out", &sample, "Texture");
        wire(&mut g, &sample, "RGBA", OUTPUT_ID, "BaseColor");
        wire(&mut g, &sample, "A", OUTPUT_ID, "Alpha");
        let n = add(&mut g, "Vector3");
        ops::apply(&mut g, &GraphOp::SetValue { node: n.clone(), port: "Z".into(), value: [1.0, 0.0, 0.0, 0.0] }).unwrap();
        wire(&mut g, &n, "Out", OUTPUT_ID, "NormalTS");
        // Vertices move with noise sampled from the texture (vertex stage: textureSampleLevel).
        let noise = add(&mut g, "GradientNoise");
        let up = add(&mut g, "Vector3");
        wire(&mut g, &noise, "Out", &up, "Y");
        wire(&mut g, &up, "Out", OUTPUT_ID, "PositionOffset");
        let vs = add(&mut g, "SampleTexture2D");
        let add_ = add(&mut g, "Add");
        wire(&mut g, &vs, "R", &add_, "A");
        wire(&mut g, &noise, "Out", &add_, "B");
        wire(&mut g, &add_, "Out", &up, "X");
        let out = generate_ok(&g);
        assert!(out.has_vertex && out.wgsl.contains("@vertex") && out.wgsl.contains("displaced(v, graph_vertex(i))"));
        assert!(out.wgsl.contains("sg_sample_texture_lod(") && out.wgsl.contains("textureSampleLevel"));
        assert!(out.wgsl.contains("perturb_normal(") && out.wgsl.contains("discard;"));
        assert!(out.wgsl.contains("//   texture  Main Tex (Texture2D property _MainTex)"), "{}", out.wgsl);
        // Alpha Clipping: the clip test alone, and a prepass shader using it.
        assert!(out.wgsl.contains("// shader_graph: opaque lit one_sided alpha_clip"));
        let clip = &out.graph_code[out.graph_code.find("fn graph_clip(").expect("graph_clip")..];
        assert!(clip.contains("sg_sample_texture(") && !clip.contains("v_n4_out"), "only the alpha path:\n{clip}");
        assert!(out.prepass_wgsl.contains("editor::shader_material_prepass") && out.prepass_wgsl.contains("graph_clip(clip_inputs(in, is_front))"));
        let info = crate::docs::surface(&out.wgsl).unwrap();
        assert!(info.alpha_clip && info.alpha_mode() == bevy::prelude::AlphaMode::Mask(0.5));
    }

    /// Up to 4 textures, and numbers past params / extra_params go into the
    /// property block: 3 textures and 12 floats generate and validate.
    #[test]
    fn three_textures_and_twelve_floats() {
        let mut g = graph();
        let mut floats = Vec::new();
        for k in 0..12 {
            let r = ops::apply(&mut g, &GraphOp::AddProperty { name: format!("F{k}"), reference: None, kind: PropertyType::Float, default: Some([k as f32; 4]), texture: None }).unwrap();
            floats.push(r[0].clone());
        }
        let mut textures = Vec::new();
        for k in 0..3 {
            let r = ops::apply(&mut g, &GraphOp::AddProperty { name: format!("Tex{k}"), reference: None, kind: PropertyType::Texture2D, default: None, texture: Some(format!("t{k}.png")) }).unwrap();
            textures.push(r[0].clone());
        }
        let out_sum = add(&mut g, "Add");
        let mut last = out_sum.clone();
        // Every float summed (the last ones live in the property block).
        for (k, f) in floats.iter().enumerate() {
            let p = add(&mut g, "Property");
            ops::apply(&mut g, &GraphOp::SetOption { node: p.clone(), option: "property".into(), value: f.clone() }).unwrap();
            if k == 0 {
                wire(&mut g, &p, "Out", &last, "A");
            } else {
                let a = add(&mut g, "Add");
                wire(&mut g, &last, "Out", &a, "A");
                wire(&mut g, &p, "Out", &a, "B");
                last = a;
            }
        }
        // Each texture sampled; the third one also in the vertex stage.
        let mut color = last.clone();
        for (k, t) in textures.iter().enumerate() {
            let p = add(&mut g, "Property");
            ops::apply(&mut g, &GraphOp::SetOption { node: p.clone(), option: "property".into(), value: t.clone() }).unwrap();
            let s = add(&mut g, "SampleTexture2D");
            wire(&mut g, &p, "Out", &s, "Texture");
            let m = add(&mut g, "Multiply");
            wire(&mut g, &color, "Out", &m, "A");
            wire(&mut g, &s, "RGBA", &m, "B");
            color = m;
            if k == 2 {
                wire(&mut g, &s, "R", OUTPUT_ID, "PositionOffset");
            }
        }
        wire(&mut g, &color, "Out", OUTPUT_ID, "BaseColor");
        let out = generate_ok(&g);
        let fields: Vec<String> = out.slots.iter().map(|s| s.slot.field()).collect();
        assert_eq!(&fields[..9], ["params.x", "params.y", "params.z", "params.w", "extra_params.x", "extra_params.y", "extra_params.z", "extra_params.w", "property_block[0].x"]);
        assert_eq!(&fields[11..], ["property_block[0].w", "texture", "texture_2", "texture_3"]);
        assert_eq!(block_len(&out.slots), 1);
        assert!(out.wgsl.contains("material.property_block[0].w"), "{}", out.wgsl);
        for name in ["sg_sample_texture(", "sg_sample_texture_2(", "sg_sample_texture_3(", "sg_sample_texture_3_lod(", "material_texture_3, material_sampler_3"] {
            assert!(out.wgsl.contains(name), "{name}\n{}", out.wgsl);
        }
        assert!(!out.wgsl.contains("sg_sample_texture_2_lod"), "only the vertex stage's texture gets a lod sampler");
        // The Inspector reads every row, textures too.
        let rows = crate::docs::parse(&out.wgsl);
        assert_eq!(rows.len(), 15);
        assert_eq!(rows[14].paths, ["texture_3"]);
        assert_eq!(rows[11].paths, ["property_block[0].w"]);
        // A fifth texture doesn't fit.
        ops::apply(&mut g, &GraphOp::AddProperty { name: "Tex3".into(), reference: None, kind: PropertyType::Texture2D, default: None, texture: None }).unwrap();
        assert!(ops::apply(&mut g, &GraphOp::AddProperty { name: "Tex4".into(), reference: None, kind: PropertyType::Texture2D, default: None, texture: None }).is_err());
    }

    #[test]
    fn errors_name_the_node() {
        let mut g = graph();
        let p = add(&mut g, "Property");
        wire(&mut g, &p, "Out", OUTPUT_ID, "BaseColor");
        let e = generate(&g, "t").unwrap_err();
        assert_eq!(e.node.as_deref(), Some(p.as_str()), "{e}");
        // A loop can't be wired.
        let mut g = graph();
        let a = add(&mut g, "Add");
        let b = add(&mut g, "Add");
        wire(&mut g, &a, "Out", &b, "A");
        assert!(ops::apply(&mut g, &GraphOp::Connect { from: b.clone(), from_port: "Out".into(), to: a.clone(), to_port: "A".into() }).is_err());
        // …nor would a file with one generate.
        g.edges.push(GraphEdge { from: b.clone(), from_port: "Out".into(), to: a.clone(), to_port: "A".into() });
        assert!(generate(&g, "t").unwrap_err().message.contains("loop"));
    }

    #[test]
    fn slots_fill_in_order_and_overflow() {
        let p = |kind: PropertyType| GraphProperty { name: kind.name().into(), reference: format!("_{}", kind.name()), kind, default: [0.0; 4], texture: String::new() };
        let slots = allocate_slots(&[
            p(PropertyType::Color),
            p(PropertyType::Vector3),
            p(PropertyType::Float),
            p(PropertyType::Color),
            p(PropertyType::Color),
            p(PropertyType::Texture2D),
        ])
        .unwrap();
        let s: Vec<String> = slots.iter().map(|s| s.slot.field()).collect();
        assert_eq!(s, ["color", "params.xyz", "params.w", "secondary_color", "extra_params.xyzw", "texture"]);
        assert_eq!(slots[1].slot.wgsl(), "material.params.xyz");
        assert_eq!(slots[4].slot.wgsl(), "material.extra_params");
        // Two Vector2 share a vec4; a Float takes the first free number.
        let slots = allocate_slots(&[p(PropertyType::Vector2), p(PropertyType::Float), p(PropertyType::Vector2)]).unwrap();
        let s: Vec<String> = slots.iter().map(|s| s.slot.field()).collect();
        assert_eq!(s, ["params.xy", "params.z", "extra_params.xy"]);
        // Past params / extra_params: the property block (colors too, a whole vec4).
        let slots = allocate_slots(&[
            p(PropertyType::Vector3),
            p(PropertyType::Vector3),
            p(PropertyType::Vector3),
            p(PropertyType::Color),
            p(PropertyType::Color),
            p(PropertyType::Color),
            p(PropertyType::Float),
        ])
        .unwrap();
        let s: Vec<String> = slots.iter().map(|s| s.slot.field()).collect();
        assert_eq!(s, ["params.xyz", "extra_params.xyz", "property_block[0].xyz", "color", "secondary_color", "property_block[1].xyzw", "params.w"]);
        assert_eq!(slots[5].slot.wgsl(), "material.property_block[1]");
        assert_eq!(slots[2].slot.wgsl(), "material.property_block[0].xyz");
        assert_eq!(block_len(&slots), 2);
        // Four textures, not five; 2 + 16 vec4s of numbers, not more.
        let four = allocate_slots(&[p(PropertyType::Texture2D), p(PropertyType::Texture2D), p(PropertyType::Texture2D), p(PropertyType::Texture2D)]).unwrap();
        assert_eq!(four.iter().map(|s| s.slot.field()).collect::<Vec<_>>(), ["texture", "texture_2", "texture_3", "texture_4"]);
        assert!(allocate_slots(&vec![p(PropertyType::Texture2D); 5]).is_err());
        assert!(allocate_slots(&vec![p(PropertyType::Vector4); 18]).is_ok());
        assert!(allocate_slots(&vec![p(PropertyType::Vector4); 19]).is_err());
    }

    /// The sample project's demo graph reads, generates and validates.
    #[test]
    fn sample_hologram_graph() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../sample_project/assets/shaders/hologram.shadergraph.ron");
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let g = ShaderGraph::from_ron(&text).unwrap_or_else(|e| panic!("hologram.shadergraph.ron: {e}"));
        let out = generate_ok(&g);
        assert!(out.wgsl.contains("// shader_graph: transparent unlit two_sided"));
        assert_eq!(out.slots.iter().map(|s| s.slot.field()).collect::<Vec<_>>(), ["color", "params.x", "params.y", "params.z", "params.w"]);
        // And it survives a save.
        assert_eq!(ShaderGraph::from_ron(&g.to_ron()).unwrap(), g);
    }

    #[test]
    fn line_map_finds_nodes() {
        let mut g = graph();
        let t = add(&mut g, "Time");
        let s = add(&mut g, "Sine");
        wire(&mut g, &t, "Time", &s, "In");
        wire(&mut g, &s, "Out", OUTPUT_ID, "Emission");
        let out = generate_ok(&g);
        let line = out.wgsl.lines().position(|l| l.contains("sin(v_")).unwrap() as u32 + 1;
        assert_eq!(out.node_at_line(line), Some(s.as_str()));
        let last = out.wgsl.lines().count() as u32;
        assert_eq!(out.node_at_line(last), None, "entry points belong to no node");
    }
}
