//! Copy / paste of nodes between graphs (Unity's Ctrl+C / Ctrl+V in Shader
//! Graph). The clipboard is plain RON text, so it goes through the system
//! clipboard: from one graph window to another, into a text editor and back.
//!
//! Copy takes the nodes (not the Output node), the wires between them and
//! the Blackboard properties their Property nodes read. Paste
//! ([`super::GraphOp::Paste`]) gives the nodes new ids, keeps their wires,
//! puts them at a point and adds the properties the target graph lacks (as
//! Unity does); a property of the same reference and type is reused.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use super::{GraphEdge, GraphNode, GraphProperty, OUTPUT_ID, ShaderGraph};

/// The first line of copied text (a RON comment, so the text reads back).
const HEADER: &str = "// Shader Graph nodes (Bevy Engine Editor): paste them into a graph with Ctrl+V.";

/// Nodes on the clipboard.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct GraphClipboard {
    pub nodes: Vec<GraphNode>,
    /// The wires between the copied nodes.
    pub edges: Vec<GraphEdge>,
    /// The properties the copied Property nodes read.
    pub properties: Vec<GraphProperty>,
}

impl GraphClipboard {
    /// The nodes `ids` of `graph` (the Output node is never copied). None
    /// when that leaves nothing.
    pub fn copy(graph: &ShaderGraph, ids: &[String]) -> Option<GraphClipboard> {
        let nodes: Vec<GraphNode> = graph.nodes.iter().filter(|n| n.id != OUTPUT_ID && ids.contains(&n.id)).cloned().collect();
        if nodes.is_empty() {
            return None;
        }
        let inside = |id: &str| nodes.iter().any(|n| n.id == id);
        let edges = graph.edges.iter().filter(|e| inside(&e.from) && inside(&e.to)).cloned().collect();
        let used: BTreeSet<String> = nodes.iter().filter(|n| n.kind == "Property").map(|n| n.option("property")).collect();
        let properties = graph.properties.iter().filter(|p| used.contains(&p.reference)).cloned().collect();
        Some(GraphClipboard { nodes, edges, properties })
    }

    /// The clipboard text.
    pub fn to_text(&self) -> String {
        let config = ron::ser::PrettyConfig::default().struct_names(false);
        let body = ron::ser::to_string_pretty(self, config).unwrap_or_default();
        format!("{HEADER}\n{body}\n")
    }

    /// Read clipboard text (what [`Self::to_text`] wrote).
    pub fn from_text(text: &str) -> Result<GraphClipboard, String> {
        let clip: GraphClipboard = ron::from_str(text.trim()).map_err(|_| "the clipboard holds no Shader Graph nodes".to_string())?;
        if clip.nodes.is_empty() {
            return Err("the clipboard holds no Shader Graph nodes".into());
        }
        Ok(clip)
    }

    /// The top-left corner of the copied nodes (graph units).
    pub fn origin(&self) -> [f32; 2] {
        let x = self.nodes.iter().map(|n| n.position[0]).fold(f32::INFINITY, f32::min);
        let y = self.nodes.iter().map(|n| n.position[1]).fold(f32::INFINITY, f32::min);
        if x.is_finite() && y.is_finite() { [x, y] } else { [0.0, 0.0] }
    }
}

/// The properties a paste into `graph` adds, and what each copied reference
/// becomes: the graph's own property of that reference and type, else one of
/// that name and type (an earlier paste's), else the copied one (its
/// reference renamed when taken).
pub(super) fn property_plan(graph: &ShaderGraph, clip: &GraphClipboard) -> (Vec<GraphProperty>, HashMap<String, String>) {
    let mut added: Vec<GraphProperty> = Vec::new();
    let mut map = HashMap::new();
    let same_kind = |a: &GraphProperty, b: &GraphProperty| std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind);
    for p in &clip.properties {
        let existing = graph
            .property(&p.reference)
            .filter(|q| same_kind(q, p))
            .or_else(|| graph.properties.iter().find(|q| q.name == p.name && same_kind(q, p)));
        if let Some(q) = existing {
            map.insert(p.reference.clone(), q.reference.clone());
            continue;
        }
        let taken = |r: &str| graph.property(r).is_some() || added.iter().any(|a| a.reference == r);
        let reference = if taken(&p.reference) {
            (1..).map(|n| format!("{}{n}", p.reference)).find(|r| !taken(r)).unwrap_or_else(|| p.reference.clone())
        } else {
            p.reference.clone()
        };
        map.insert(p.reference.clone(), reference.clone());
        added.push(GraphProperty { reference, ..p.clone() });
    }
    (added, map)
}
