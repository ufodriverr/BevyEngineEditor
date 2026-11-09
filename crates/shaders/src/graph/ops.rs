//! Edits of a Shader Graph. The editor's window and its
//! `editor.shadergraph_edit` API both change graphs only through [`apply`],
//! so they check the same things (ports exist, wires go output → input with
//! matching kinds, no loops, properties fit the ShaderMaterial).

use super::clipboard::{GraphClipboard, property_plan};
use super::codegen::{allocate_slots, would_loop};
use super::nodes::{self, PortType};
use super::{GraphEdge, GraphNode, GraphProperty, Lighting, OUTPUT_ID, PropertyType, ShaderGraph, SurfaceType, reference_from, valid_node_id};

/// One edit.
#[derive(Clone, Debug, PartialEq)]
pub enum GraphOp {
    /// A node of `kind` at `position` (top-left, graph units). `id` is
    /// chosen when None. Returns its id.
    AddNode { kind: String, id: Option<String>, position: [f32; 2], values: Vec<(String, [f32; 4])>, options: Vec<(String, String)> },
    /// Nodes and their wires (not the Output node).
    RemoveNodes { ids: Vec<String> },
    /// A wire from an output port to an input port (replaces the input's wire).
    Connect { from: String, from_port: String, to: String, to_port: String },
    /// Removes the wire into an input port, or every wire from an output port.
    Disconnect { node: String, port: String },
    /// The inline value of an input port (used while it has no wire).
    SetValue { node: String, port: String, value: [f32; 4] },
    /// A node setting (Position's space, Swizzle's mask, Property's property).
    SetOption { node: String, option: String, value: String },
    /// New positions (top-left, graph units).
    MoveNodes { moves: Vec<(String, [f32; 2])> },
    /// Copies of nodes (and the wires between them), `offset` away. Returns the new ids.
    DuplicateNodes { ids: Vec<String>, offset: [f32; 2] },
    /// Copied nodes (from this graph or another): new ids, their wires, the
    /// top-left one at `at`; properties the graph lacks are added. Returns
    /// the new node ids.
    Paste { clipboard: GraphClipboard, at: [f32; 2] },
    /// An exposed property. Returns its reference name.
    AddProperty { name: String, reference: Option<String>, kind: PropertyType, default: Option<[f32; 4]>, texture: Option<String> },
    /// Change a property (rename, new reference, type, default).
    SetProperty {
        reference: String,
        name: Option<String>,
        new_reference: Option<String>,
        kind: Option<PropertyType>,
        default: Option<[f32; 4]>,
        texture: Option<String>,
    },
    /// A property and its Property nodes.
    RemoveProperty { reference: String },
    /// Move a property to another place in the Blackboard (and slot order).
    MoveProperty { reference: String, index: usize },
    /// Graph Settings (only the given ones change).
    SetSettings { surface: Option<SurfaceType>, lighting: Option<Lighting>, two_sided: Option<bool>, alpha_clip: Option<bool> },
}

impl GraphOp {
    /// A plain node of `kind` at `position`.
    pub fn add(kind: &str, position: [f32; 2]) -> Self {
        GraphOp::AddNode { kind: kind.to_string(), id: None, position, values: Vec::new(), options: Vec::new() }
    }

    /// What the edit is called (undo menu, logs).
    pub fn label(&self) -> &'static str {
        match self {
            GraphOp::AddNode { .. } => "Create Node",
            GraphOp::RemoveNodes { .. } => "Delete Nodes",
            GraphOp::Connect { .. } => "Connect",
            GraphOp::Disconnect { .. } => "Disconnect",
            GraphOp::SetValue { .. } => "Change Value",
            GraphOp::SetOption { .. } => "Change Setting",
            GraphOp::MoveNodes { .. } => "Move Nodes",
            GraphOp::DuplicateNodes { .. } => "Duplicate Nodes",
            GraphOp::Paste { .. } => "Paste",
            GraphOp::AddProperty { .. } => "Add Property",
            GraphOp::SetProperty { .. } => "Change Property",
            GraphOp::RemoveProperty { .. } => "Delete Property",
            GraphOp::MoveProperty { .. } => "Move Property",
            GraphOp::SetSettings { .. } => "Graph Settings",
        }
    }
}

/// The default value of a new property of `kind`.
pub fn default_value(kind: PropertyType) -> [f32; 4] {
    match kind {
        PropertyType::Color => [1.0, 1.0, 1.0, 1.0],
        PropertyType::Range { min, max } => [(min + max) * 0.5, 0.0, 0.0, 0.0],
        _ => [0.0; 4],
    }
}

fn node_def<'a>(graph: &'a ShaderGraph, id: &str) -> Result<(&'a GraphNode, &'static nodes::NodeDef), String> {
    let node = graph.node(id).ok_or_else(|| format!("no node '{id}'"))?;
    let def = node.def().ok_or_else(|| format!("node '{id}' has an unknown kind '{}'", node.kind))?;
    Ok((node, def))
}

/// The canonical id of an input port of `node` ("base color" → "BaseColor").
pub fn input_port(graph: &ShaderGraph, node: &str, port: &str) -> Result<&'static str, String> {
    let (n, def) = node_def(graph, node)?;
    def.input(port).map(|p| p.id).ok_or_else(|| {
        let names: Vec<&str> = def.inputs.iter().map(|p| p.id).collect();
        format!("{} '{}' has no input '{port}' (inputs: {})", n.kind, n.id, names.join(", "))
    })
}

/// The canonical id of an output port of `node`.
pub fn output_port(graph: &ShaderGraph, node: &str, port: &str) -> Result<&'static str, String> {
    let (n, def) = node_def(graph, node)?;
    def.output(port).map(|o| o.id).ok_or_else(|| {
        let names: Vec<&str> = def.visible_outputs().map(|o| o.id).collect();
        if names.is_empty() {
            format!("{} '{}' has no outputs", n.kind, n.id)
        } else {
            format!("{} '{}' has no output '{port}' (outputs: {})", n.kind, n.id, names.join(", "))
        }
    })
}

/// Whether an output gives a texture (a Texture2D Property).
fn output_is_texture(graph: &ShaderGraph, node: &GraphNode, port: &str) -> bool {
    let Some(o) = node.def().and_then(|d| d.output(port)) else { return false };
    match o.ty {
        PortType::Texture => true,
        PortType::FromProperty => graph.property(&node.option("property")).is_some_and(|p| p.kind == PropertyType::Texture2D),
        _ => false,
    }
}

fn check_option(def: &nodes::NodeDef, graph: &ShaderGraph, option: &str, value: &str) -> Result<(&'static str, String), String> {
    let o = def
        .options
        .iter()
        .find(|o| nodes::norm(o.id) == nodes::norm(option))
        .ok_or_else(|| format!("{} has no setting '{option}'", def.name))?;
    let value = if o.choices.is_empty() {
        value.trim().to_string()
    } else {
        o.choices
            .iter()
            .find(|c| c.eq_ignore_ascii_case(value.trim()))
            .map(|c| c.to_string())
            .ok_or_else(|| format!("{} {}: '{value}' is not one of {}", def.name, o.label, o.choices.join(", ")))?
    };
    match o.id {
        "mask" => {
            nodes::swizzle_mask(&value)?;
        }
        "property" if graph.property(&value).is_none() => {
            let names: Vec<&str> = graph.properties.iter().map(|p| p.reference.as_str()).collect();
            return Err(format!("no property '{value}' (properties: {})", if names.is_empty() { "none".into() } else { names.join(", ") }));
        }
        _ => {}
    }
    Ok((o.id, value))
}

fn check_reference(graph: &ShaderGraph, reference: &str) -> Result<(), String> {
    let ok = reference.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && reference.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
    if !ok {
        return Err(format!("reference '{reference}': letters, digits and '_', not starting with a digit (e.g. _RimColor)"));
    }
    if graph.property(reference).is_some() {
        return Err(format!("a property is already called '{reference}'"));
    }
    Ok(())
}

/// Apply one edit. Returns the ids it created (a node, a property's
/// reference). On an error the graph is left as it was.
pub fn apply(graph: &mut ShaderGraph, op: &GraphOp) -> Result<Vec<String>, String> {
    let mut edited = graph.clone();
    let created = apply_in_place(&mut edited, op)?;
    *graph = edited;
    Ok(created)
}

/// Apply several edits, all or none. Returns what each created.
pub fn apply_all(graph: &mut ShaderGraph, ops: &[GraphOp]) -> Result<Vec<Vec<String>>, String> {
    let mut edited = graph.clone();
    let mut created = Vec::new();
    for (k, op) in ops.iter().enumerate() {
        created.push(apply_in_place(&mut edited, op).map_err(|e| if ops.len() > 1 { format!("op {k} ({}): {e}", op.label()) } else { e })?);
    }
    *graph = edited;
    Ok(created)
}

fn apply_in_place(graph: &mut ShaderGraph, op: &GraphOp) -> Result<Vec<String>, String> {
    match op {
        GraphOp::AddNode { kind, id, position, values, options } => {
            let def = nodes::find(kind).ok_or_else(|| format!("unknown node kind '{kind}' (editor.shadergraph_nodes lists them)"))?;
            if def.kind == nodes::OUTPUT_KIND {
                return Err("a graph has one Output node already".into());
            }
            let id = match id {
                Some(id) if !valid_node_id(id) => return Err(format!("node id '{id}': letters, digits and single '_', not starting with a digit")),
                Some(id) if graph.node(id).is_some() => return Err(format!("a node '{id}' exists already")),
                Some(id) => id.clone(),
                None => graph.next_node_id(),
            };
            let mut node = GraphNode::new(id.clone(), def.kind, *position);
            for (port, v) in values {
                let p = def.input(port).ok_or_else(|| format!("{} has no input '{port}'", def.name))?;
                node.values.insert(p.id.to_string(), *v);
            }
            for (option, v) in options {
                let (o, v) = check_option(def, graph, option, v)?;
                node.options.insert(o.to_string(), v);
            }
            graph.nodes.push(node);
            Ok(vec![id])
        }
        GraphOp::RemoveNodes { ids } => {
            if ids.iter().any(|i| i == OUTPUT_ID) {
                return Err("the Output node can't be deleted".into());
            }
            for id in ids {
                if graph.node(id).is_none() {
                    return Err(format!("no node '{id}'"));
                }
            }
            graph.nodes.retain(|n| !ids.contains(&n.id));
            graph.edges.retain(|e| !ids.contains(&e.from) && !ids.contains(&e.to));
            Ok(Vec::new())
        }
        GraphOp::Connect { from, from_port, to, to_port } => {
            let from_port = output_port(graph, from, from_port)?;
            let to_port = input_port(graph, to, to_port)?;
            if would_loop(graph, from, to) {
                return Err(format!("{from} -> {to} would make a loop (the shader can't read its own result)"));
            }
            let (from_node, _) = node_def(graph, from)?;
            let (_, to_def) = node_def(graph, to)?;
            let into_texture = to_def.input(to_port).is_some_and(|p| p.ty == PortType::Texture);
            let texture = output_is_texture(graph, from_node, from_port);
            if texture != into_texture {
                return Err(if texture {
                    "a Texture2D goes only into Sample Texture 2D's Texture".into()
                } else {
                    "Texture takes a Texture2D property".into()
                });
            }
            graph.edges.retain(|e| !(e.to == *to && e.to_port == to_port));
            graph.edges.push(GraphEdge { from: from.clone(), from_port: from_port.into(), to: to.clone(), to_port: to_port.into() });
            Ok(Vec::new())
        }
        GraphOp::Disconnect { node, port } => {
            let (_, def) = node_def(graph, node)?;
            if let Some(p) = def.input(port) {
                graph.edges.retain(|e| !(e.to == *node && e.to_port == p.id));
            } else if let Some(o) = def.output(port) {
                graph.edges.retain(|e| !(e.from == *node && e.from_port == o.id));
            } else {
                return Err(format!("{} has no port '{port}'", def.name));
            }
            Ok(Vec::new())
        }
        GraphOp::SetValue { node, port, value } => {
            let port = input_port(graph, node, port)?;
            if let Some(n) = graph.node_mut(node) {
                n.values.insert(port.to_string(), *value);
            }
            Ok(Vec::new())
        }
        GraphOp::SetOption { node, option, value } => {
            let (_, def) = node_def(graph, node)?;
            let (o, v) = check_option(def, graph, option, value)?;
            if o == "property" {
                // Wires that no longer fit (a texture where a number was) go.
                let texture_now = graph.property(&v).is_some_and(|p| p.kind == PropertyType::Texture2D);
                let was = graph.node(node).map(|n| graph.property(&n.option("property")).is_some_and(|p| p.kind == PropertyType::Texture2D));
                if was != Some(texture_now) {
                    graph.edges.retain(|e| e.from != *node);
                }
            }
            if let Some(n) = graph.node_mut(node) {
                n.options.insert(o.to_string(), v);
            }
            Ok(Vec::new())
        }
        GraphOp::MoveNodes { moves } => {
            for (id, p) in moves {
                graph.node_mut(id).ok_or_else(|| format!("no node '{id}'"))?.position = *p;
            }
            Ok(Vec::new())
        }
        GraphOp::DuplicateNodes { ids, offset } => {
            let mut map: Vec<(String, String)> = Vec::new();
            for id in ids.iter().filter(|i| *i != OUTPUT_ID) {
                let mut copy = graph.node(id).ok_or_else(|| format!("no node '{id}'"))?.clone();
                let new_id = graph.next_node_id();
                copy.id = new_id.clone();
                copy.position = [copy.position[0] + offset[0], copy.position[1] + offset[1]];
                graph.nodes.push(copy);
                map.push((id.clone(), new_id));
            }
            let renamed = |id: &str| map.iter().find(|(old, _)| old == id).map(|(_, new)| new.clone());
            let copies: Vec<GraphEdge> = graph
                .edges
                .iter()
                .filter_map(|e| Some(GraphEdge { from: renamed(&e.from)?, from_port: e.from_port.clone(), to: renamed(&e.to)?, to_port: e.to_port.clone() }))
                .collect();
            graph.edges.extend(copies);
            Ok(map.into_iter().map(|(_, new)| new).collect())
        }
        GraphOp::Paste { clipboard, at } => {
            let copied: Vec<&GraphNode> = clipboard.nodes.iter().filter(|n| n.id != OUTPUT_ID).collect();
            if copied.is_empty() {
                return Err("nothing to paste".into());
            }
            if let Some(n) = copied.iter().find(|n| nodes::find(&n.kind).is_none()) {
                return Err(format!("unknown node kind '{}' on the clipboard", n.kind));
            }
            // Properties first (Property nodes name them), then the nodes, then their wires.
            let (added, references) = property_plan(graph, clipboard);
            graph.properties.extend(added);
            allocate_slots(&graph.properties).map_err(|e| format!("the pasted properties don't fit: {}", e.message))?;
            let origin = clipboard.origin();
            let mut ids: Vec<(String, String)> = Vec::new();
            for n in copied {
                let mut copy = n.clone();
                copy.id = graph.next_node_id();
                copy.position = [at[0] + n.position[0] - origin[0], at[1] + n.position[1] - origin[1]];
                if copy.kind == "Property"
                    && let Some(r) = references.get(&n.option("property"))
                {
                    copy.options.insert("property".into(), r.clone());
                }
                ids.push((n.id.clone(), copy.id.clone()));
                graph.nodes.push(copy);
            }
            let renamed = |id: &str| ids.iter().find(|(old, _)| old == id).map(|(_, new)| new.clone());
            for e in &clipboard.edges {
                let (Some(from), Some(to)) = (renamed(&e.from), renamed(&e.to)) else { continue };
                // (Checked like a wire drawn by hand: ports, types, loops.)
                apply_in_place(graph, &GraphOp::Connect { from, from_port: e.from_port.clone(), to, to_port: e.to_port.clone() })?;
            }
            Ok(ids.into_iter().map(|(_, new)| new).collect())
        }
        GraphOp::AddProperty { name, reference, kind, default, texture } => {
            let name = if name.trim().is_empty() { kind.name().to_string() } else { name.trim().to_string() };
            let reference = match reference {
                Some(r) => {
                    check_reference(graph, r)?;
                    r.clone()
                }
                None => graph.free_reference(&reference_from(&name)),
            };
            graph.properties.push(GraphProperty {
                name,
                reference: reference.clone(),
                kind: *kind,
                default: default.unwrap_or_else(|| default_value(*kind)),
                texture: texture.clone().unwrap_or_default(),
            });
            allocate_slots(&graph.properties).map_err(|e| e.message)?;
            Ok(vec![reference])
        }
        GraphOp::SetProperty { reference, name, new_reference, kind, default, texture } => {
            let index = graph.properties.iter().position(|p| p.reference == *reference).ok_or_else(|| format!("no property '{reference}'"))?;
            if let Some(r) = new_reference.as_ref().filter(|r| *r != reference) {
                check_reference(graph, r)?;
                for n in graph.nodes.iter_mut().filter(|n| n.kind == "Property" && n.options.get("property") == Some(reference)) {
                    n.options.insert("property".into(), r.clone());
                }
                graph.properties[index].reference = r.clone();
            }
            let reference = graph.properties[index].reference.clone();
            if let Some(n) = name.as_ref().map(|n| n.trim()).filter(|n| !n.is_empty()) {
                graph.properties[index].name = n.to_string();
            }
            if let Some(k) = kind {
                let old = graph.properties[index].kind;
                if (old == PropertyType::Texture2D) != (*k == PropertyType::Texture2D) {
                    // Its wires no longer fit.
                    let users: Vec<String> = graph
                        .nodes
                        .iter()
                        .filter(|n| n.kind == "Property" && n.options.get("property") == Some(&reference))
                        .map(|n| n.id.clone())
                        .collect();
                    graph.edges.retain(|e| !users.contains(&e.from));
                }
                if std::mem::discriminant(&old) != std::mem::discriminant(k) && default.is_none() {
                    graph.properties[index].default = default_value(*k);
                }
                graph.properties[index].kind = *k;
            }
            if let Some(d) = default {
                graph.properties[index].default = *d;
            }
            if let Some(t) = texture {
                graph.properties[index].texture = t.trim().replace('\\', "/");
            }
            allocate_slots(&graph.properties).map_err(|e| e.message)?;
            Ok(Vec::new())
        }
        GraphOp::RemoveProperty { reference } => {
            if graph.property(reference).is_none() {
                return Err(format!("no property '{reference}'"));
            }
            let users: Vec<String> = graph
                .nodes
                .iter()
                .filter(|n| n.kind == "Property" && n.options.get("property") == Some(reference))
                .map(|n| n.id.clone())
                .collect();
            graph.nodes.retain(|n| !users.contains(&n.id));
            graph.edges.retain(|e| !users.contains(&e.from) && !users.contains(&e.to));
            graph.properties.retain(|p| p.reference != *reference);
            Ok(Vec::new())
        }
        GraphOp::MoveProperty { reference, index } => {
            let from = graph.properties.iter().position(|p| p.reference == *reference).ok_or_else(|| format!("no property '{reference}'"))?;
            let p = graph.properties.remove(from);
            let to = (*index).min(graph.properties.len());
            graph.properties.insert(to, p);
            allocate_slots(&graph.properties).map_err(|e| e.message)?;
            Ok(Vec::new())
        }
        GraphOp::SetSettings { surface, lighting, two_sided, alpha_clip } => {
            let s = &mut graph.settings;
            if let Some(v) = surface {
                s.surface = *v;
            }
            if let Some(v) = lighting {
                s.lighting = *v;
            }
            if let Some(v) = two_sided {
                s.two_sided = *v;
            }
            if let Some(v) = alpha_clip {
                s.alpha_clip = *v;
            }
            Ok(Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g() -> ShaderGraph {
        let mut g = ShaderGraph::default();
        g.ensure_output();
        g
    }

    #[test]
    fn add_connect_and_replace() {
        let mut graph = g();
        let a = apply(&mut graph, &GraphOp::add("fresnel effect", [0.0, 0.0])).unwrap().remove(0);
        let b = apply(&mut graph, &GraphOp::add("Time", [0.0, 0.0])).unwrap().remove(0);
        assert_eq!(graph.node(&a).unwrap().kind, "FresnelEffect");
        // Loose port names; the second wire into an input replaces the first.
        apply(&mut graph, &GraphOp::Connect { from: a.clone(), from_port: "out".into(), to: OUTPUT_ID.into(), to_port: "emission".into() }).unwrap();
        apply(&mut graph, &GraphOp::Connect { from: b.clone(), from_port: "Sine Time".into(), to: OUTPUT_ID.into(), to_port: "Emission".into() }).unwrap();
        assert_eq!(graph.edges, vec![GraphEdge { from: b.clone(), from_port: "SineTime".into(), to: OUTPUT_ID.into(), to_port: "Emission".into() }]);
        // Wrong direction, unknown port.
        assert!(apply(&mut graph, &GraphOp::Connect { from: OUTPUT_ID.into(), from_port: "Emission".into(), to: a.clone(), to_port: "Power".into() }).is_err());
        assert!(apply(&mut graph, &GraphOp::Connect { from: a.clone(), from_port: "Nope".into(), to: OUTPUT_ID.into(), to_port: "Alpha".into() }).unwrap_err().contains("outputs: Out"));
        // Disconnect by the input port.
        apply(&mut graph, &GraphOp::Disconnect { node: OUTPUT_ID.into(), port: "Emission".into() }).unwrap();
        assert!(graph.edges.is_empty());
        // Ids given by the caller.
        let c = apply(&mut graph, &GraphOp::AddNode { kind: "Add".into(), id: Some("sum".into()), position: [1.0, 2.0], values: vec![("B".into(), [2.0; 4])], options: vec![] }).unwrap();
        assert_eq!(c, ["sum"]);
        assert_eq!(graph.node("sum").unwrap().values["B"], [2.0; 4]);
        assert!(apply(&mut graph, &GraphOp::AddNode { kind: "Add".into(), id: Some("sum".into()), position: [0.0; 2], values: vec![], options: vec![] }).is_err());
        assert!(apply(&mut graph, &GraphOp::add("Output", [0.0; 2])).is_err());
    }

    #[test]
    fn remove_and_duplicate() {
        let mut graph = g();
        let a = apply(&mut graph, &GraphOp::add("UV", [0.0, 0.0])).unwrap().remove(0);
        let b = apply(&mut graph, &GraphOp::add("Fraction", [100.0, 0.0])).unwrap().remove(0);
        apply(&mut graph, &GraphOp::Connect { from: a.clone(), from_port: "Out".into(), to: b.clone(), to_port: "In".into() }).unwrap();
        let copies = apply(&mut graph, &GraphOp::DuplicateNodes { ids: vec![a.clone(), b.clone()], offset: [20.0, 20.0] }).unwrap();
        assert_eq!(copies.len(), 2);
        assert_eq!(graph.edges.len(), 2, "the wire between the copies is copied");
        assert_eq!(graph.node(&copies[1]).unwrap().position, [120.0, 20.0]);
        assert!(apply(&mut graph, &GraphOp::RemoveNodes { ids: vec![OUTPUT_ID.into()] }).is_err());
        apply(&mut graph, &GraphOp::RemoveNodes { ids: vec![a.clone()] }).unwrap();
        assert_eq!(graph.edges.len(), 1);
        assert!(graph.node(&a).is_none());
    }

    #[test]
    fn properties_and_their_nodes() {
        let mut graph = g();
        let r = apply(&mut graph, &GraphOp::AddProperty { name: "Rim Color".into(), reference: None, kind: PropertyType::Color, default: None, texture: None }).unwrap();
        assert_eq!(r, ["_RimColor"]);
        assert_eq!(graph.properties[0].default, [1.0; 4]);
        let n = apply(&mut graph, &GraphOp::AddNode { kind: "Property".into(), id: None, position: [0.0; 2], values: vec![], options: vec![("property".into(), "_RimColor".into())] }).unwrap().remove(0);
        apply(&mut graph, &GraphOp::Connect { from: n.clone(), from_port: "Out".into(), to: OUTPUT_ID.into(), to_port: "BaseColor".into() }).unwrap();
        // Rename the reference: the node follows.
        apply(&mut graph, &GraphOp::SetProperty { reference: "_RimColor".into(), name: Some("Rim".into()), new_reference: Some("_Rim".into()), kind: None, default: None, texture: None }).unwrap();
        assert_eq!(graph.node(&n).unwrap().options["property"], "_Rim");
        assert_eq!(graph.properties[0].name, "Rim");
        // A texture can't go into Base Color: changing the type drops the wire.
        apply(&mut graph, &GraphOp::SetProperty { reference: "_Rim".into(), name: None, new_reference: None, kind: Some(PropertyType::Texture2D), default: None, texture: Some("t.png".into()) }).unwrap();
        assert!(graph.edges.is_empty());
        assert!(apply(&mut graph, &GraphOp::Connect { from: n.clone(), from_port: "Out".into(), to: OUTPUT_ID.into(), to_port: "BaseColor".into() }).is_err());
        // A ShaderMaterial has 4 textures: a fifth doesn't fit.
        for name in ["B", "C", "D"] {
            apply(&mut graph, &GraphOp::AddProperty { name: name.into(), reference: None, kind: PropertyType::Texture2D, default: None, texture: None }).unwrap();
        }
        assert!(apply(&mut graph, &GraphOp::AddProperty { name: "E".into(), reference: None, kind: PropertyType::Texture2D, default: None, texture: None }).is_err());
        assert_eq!(graph.properties.len(), 4, "a failed edit changes nothing");
        for r in ["_B", "_C", "_D"] {
            apply(&mut graph, &GraphOp::RemoveProperty { reference: r.into() }).unwrap();
        }
        // Removing the property removes its nodes.
        apply(&mut graph, &GraphOp::RemoveProperty { reference: "_Rim".into() }).unwrap();
        assert!(graph.node(&n).is_none() && graph.properties.is_empty());
        // An unknown property can't be picked.
        let p = apply(&mut graph, &GraphOp::add("Property", [0.0; 2])).unwrap().remove(0);
        assert!(apply(&mut graph, &GraphOp::SetOption { node: p, option: "property".into(), value: "_Nope".into() }).is_err());
    }

    #[test]
    fn options_and_settings() {
        let mut graph = g();
        let p = apply(&mut graph, &GraphOp::add("Position", [0.0; 2])).unwrap().remove(0);
        apply(&mut graph, &GraphOp::SetOption { node: p.clone(), option: "Space".into(), value: "world".into() }).unwrap();
        assert_eq!(graph.node(&p).unwrap().option("space"), "World");
        assert!(apply(&mut graph, &GraphOp::SetOption { node: p.clone(), option: "space".into(), value: "tangent".into() }).is_err());
        let s = apply(&mut graph, &GraphOp::add("Swizzle", [0.0; 2])).unwrap().remove(0);
        assert!(apply(&mut graph, &GraphOp::SetOption { node: s, option: "mask".into(), value: "xq".into() }).is_err());
        apply(&mut graph, &GraphOp::SetSettings { surface: Some(SurfaceType::Transparent), lighting: None, two_sided: Some(true), alpha_clip: None }).unwrap();
        assert_eq!(graph.settings.surface, SurfaceType::Transparent);
        assert!(graph.settings.two_sided && graph.settings.lighting == Lighting::Lit);
    }

    /// Copy in one graph, paste in another: new ids, the inner wire kept, the
    /// wire from outside dropped, at the given point; a missing property is
    /// added, one of the same reference and type reused, a clash renamed.
    #[test]
    fn copy_and_paste_between_graphs() {
        let mut a = g();
        apply(&mut a, &GraphOp::AddProperty { name: "Rim".into(), reference: None, kind: PropertyType::Color, default: Some([0.1, 0.2, 0.3, 1.0]), texture: None }).unwrap();
        apply(&mut a, &GraphOp::AddProperty { name: "Speed".into(), reference: None, kind: PropertyType::Float, default: Some([2.0; 4]), texture: None }).unwrap();
        let t = apply(&mut a, &GraphOp::add("Time", [0.0, 0.0])).unwrap().remove(0);
        let rim = apply(&mut a, &GraphOp::AddNode { kind: "Property".into(), id: None, position: [100.0, 50.0], values: vec![], options: vec![("property".into(), "_Rim".into())] }).unwrap().remove(0);
        let speed = apply(&mut a, &GraphOp::AddNode { kind: "Property".into(), id: None, position: [100.0, 150.0], values: vec![], options: vec![("property".into(), "_Speed".into())] }).unwrap().remove(0);
        let mul = apply(&mut a, &GraphOp::add("Multiply", [300.0, 80.0])).unwrap().remove(0);
        apply(&mut a, &GraphOp::Connect { from: rim.clone(), from_port: "Out".into(), to: mul.clone(), to_port: "A".into() }).unwrap();
        apply(&mut a, &GraphOp::Connect { from: t.clone(), from_port: "Time".into(), to: mul.clone(), to_port: "B".into() }).unwrap();
        let clip = GraphClipboard::copy(&a, &[rim.clone(), speed.clone(), mul.clone(), OUTPUT_ID.into()]).unwrap();
        assert_eq!(clip.nodes.len(), 3, "the Output node is never copied");
        assert_eq!(clip.edges.len(), 1, "only the wire between copied nodes");
        assert_eq!(clip.properties.len(), 2);
        let text = clip.to_text();
        let back = GraphClipboard::from_text(&text).unwrap();
        assert_eq!(back, clip, "{text}");
        assert!(GraphClipboard::from_text("hello").is_err() && GraphClipboard::from_text("()").is_err());

        // The target has _Speed as a Float already and _Rim as a Vector2 (a clash).
        let mut b = g();
        apply(&mut b, &GraphOp::AddProperty { name: "Speed".into(), reference: None, kind: PropertyType::Float, default: None, texture: None }).unwrap();
        apply(&mut b, &GraphOp::AddProperty { name: "Rim".into(), reference: None, kind: PropertyType::Vector2, default: None, texture: None }).unwrap();
        let before = b.nodes.len();
        let created = apply(&mut b, &GraphOp::Paste { clipboard: back.clone(), at: [-500.0, -500.0] }).unwrap();
        assert_eq!(created.len(), 3);
        assert_eq!(b.nodes.len(), before + 3);
        let pasted_rim = b.node(&created[0]).unwrap();
        assert_eq!(pasted_rim.position, [-500.0, -500.0], "the top-left of the copied nodes lands at the point");
        assert_eq!(b.node(&created[2]).unwrap().position, [-300.0, -470.0], "and the others keep their places around it");
        assert_eq!(pasted_rim.options["property"], "_Rim1", "a clash gets a new reference");
        assert_eq!(b.property("_Rim1").map(|p| p.kind), Some(PropertyType::Color));
        assert_eq!(b.node(&created[1]).unwrap().options["property"], "_Speed", "same reference and type: reused");
        assert_eq!(b.properties.len(), 3);
        assert_eq!(b.edges, vec![GraphEdge { from: created[0].clone(), from_port: "Out".into(), to: created[2].clone(), to_port: "A".into() }]);
        // Pasting again: new ids again; the first paste's _Rim1 (same name and type) is reused.
        let again = apply(&mut b, &GraphOp::Paste { clipboard: back, at: [0.0, 0.0] }).unwrap();
        assert!(again.iter().all(|id| !created.contains(id)));
        assert_eq!(b.properties.len(), 3);
        assert_eq!(b.node(&again[0]).unwrap().options["property"], "_Rim1");
        assert!(apply(&mut b, &GraphOp::Paste { clipboard: GraphClipboard::default(), at: [0.0; 2] }).is_err());
    }

    #[test]
    fn apply_all_is_all_or_nothing() {
        let mut graph = g();
        let before = graph.clone();
        let r = apply_all(&mut graph, &[GraphOp::add("UV", [0.0; 2]), GraphOp::add("Nope", [0.0; 2])]);
        assert!(r.unwrap_err().starts_with("op 1"));
        assert_eq!(graph, before);
    }
}
