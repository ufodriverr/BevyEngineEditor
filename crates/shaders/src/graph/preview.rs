//! Node previews (Unity's small preview under a node): the graph compiled
//! with one node's output as the color, unlit. A Float shows as grey, a
//! Vector2 as red / green, a Vector3 as RGB, a Vector4 as its RGB, a
//! Texture2D property as its texture. Nodes that read the surface in 3D
//! (position, normal, view direction) show on a sphere, the others on a quad.

use std::collections::HashSet;

use super::codegen::{self, GraphError};
use super::nodes::{self, PortType};
use super::ops::{self, GraphOp};
use super::{GraphSettings, Lighting, OUTPUT_ID, PropertyType, ShaderGraph, SurfaceType};

/// Node kinds whose value depends on where the surface is in 3D.
const SPHERE_KINDS: [&str; 4] = ["Position", "NormalVector", "ViewDirection", "FresnelEffect"];

/// One node's preview shader.
#[derive(Clone, Debug, PartialEq)]
pub struct NodePreview {
    /// The whole shader (it uses the `editor::shader_material` prelude like a graph's).
    pub wgsl: String,
    /// Show it on a sphere (the node reads the surface in 3D), else on a quad.
    pub sphere: bool,
    /// It changes with time (a Time node feeds it): redraw it every frame.
    pub animated: bool,
}

/// The nodes `node` reads, itself included.
pub fn upstream(graph: &ShaderGraph, node: &str) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut stack = vec![node.to_string()];
    while let Some(n) = stack.pop() {
        if seen.insert(n.clone()) {
            stack.extend(graph.edges.iter().filter(|e| e.to == n).map(|e| e.from.clone()));
        }
    }
    seen
}

/// `graph` with `node`'s first output wired into Base Color, unlit, opaque,
/// two-sided, without vertex stage or clipping.
pub fn preview_graph(graph: &ShaderGraph, node: &str) -> Result<ShaderGraph, String> {
    let n = graph.node(node).ok_or_else(|| format!("no node '{node}'"))?;
    let def = n.def().ok_or_else(|| format!("node '{node}' has an unknown kind '{}'", n.kind))?;
    if def.kind == nodes::OUTPUT_KIND {
        return Err("the Output node shows in the Main Preview".into());
    }
    let out = def.visible_outputs().next().ok_or_else(|| format!("{} has no output to preview", def.name))?;
    let texture = out.ty == PortType::Texture
        || (out.ty == PortType::FromProperty && graph.property(&n.option("property")).is_some_and(|p| p.kind == PropertyType::Texture2D));
    let mut g = graph.clone();
    g.settings = GraphSettings { surface: SurfaceType::Opaque, lighting: Lighting::Unlit, two_sided: true, alpha_clip: false };
    g.edges.retain(|e| e.to != OUTPUT_ID);
    if let Some(o) = g.node_mut(OUTPUT_ID) {
        o.values.clear();
    }
    let mut wire = vec![];
    if texture {
        // A texture is not a color: show it sampled.
        let sample = g.next_node_id();
        wire.push(GraphOp::AddNode { kind: "SampleTexture2D".into(), id: Some(sample.clone()), position: [0.0, 0.0], values: Vec::new(), options: Vec::new() });
        wire.push(GraphOp::Connect { from: node.into(), from_port: out.id.into(), to: sample.clone(), to_port: "Texture".into() });
        wire.push(GraphOp::Connect { from: sample, from_port: "RGBA".into(), to: OUTPUT_ID.into(), to_port: "BaseColor".into() });
    } else {
        wire.push(GraphOp::Connect { from: node.into(), from_port: out.id.into(), to: OUTPUT_ID.into(), to_port: "BaseColor".into() });
    }
    ops::apply_all(&mut g, &wire)?;
    Ok(g)
}

/// The preview shader of `node` (`source` names it in the header).
pub fn generate_preview(graph: &ShaderGraph, node: &str, source: &str) -> Result<NodePreview, GraphError> {
    let g = preview_graph(graph, node).map_err(|e| GraphError::at(node, e))?;
    let generated = codegen::generate(&g, source)?;
    let reads = upstream(graph, node);
    let kinds: Vec<&str> = graph.nodes.iter().filter(|n| reads.contains(&n.id)).map(|n| n.kind.as_str()).collect();
    Ok(NodePreview {
        wgsl: generated.wgsl,
        sphere: kinds.iter().any(|k| SPHERE_KINDS.contains(k)),
        animated: kinds.contains(&"Time"),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{GraphProperty, Lighting};
    use super::*;

    fn add(g: &mut ShaderGraph, kind: &str) -> String {
        ops::apply(g, &GraphOp::add(kind, [0.0, 0.0])).unwrap().remove(0)
    }

    #[test]
    fn a_node_routed_into_the_color() {
        let mut g = ShaderGraph::template(Lighting::Lit);
        g.settings.alpha_clip = true;
        let t = add(&mut g, "Time");
        let s = add(&mut g, "Sine");
        ops::apply(&mut g, &GraphOp::Connect { from: t.clone(), from_port: "Time".into(), to: s.clone(), to_port: "In".into() }).unwrap();
        let f = add(&mut g, "FresnelEffect");
        let p = preview_graph(&g, &s).unwrap();
        assert_eq!(p.edges.iter().filter(|e| e.to == OUTPUT_ID).count(), 1);
        assert!(p.edge_into(OUTPUT_ID, "BaseColor").is_some_and(|e| e.from == s));
        assert_eq!(p.settings.lighting, Lighting::Unlit);
        let out = generate_preview(&g, &s, "preview").unwrap();
        assert!(out.animated && !out.sphere);
        assert!(out.wgsl.contains("finish(in") && !out.wgsl.contains("discard"), "{}", out.wgsl);
        // A float fills the color (grey).
        assert!(out.wgsl.contains(&format!("vec3<f32>({})", codegen::var_name(&s, "Out"))), "{}", out.wgsl);
        let fr = generate_preview(&g, &f, "preview").unwrap();
        assert!(fr.sphere && !fr.animated);
        assert!(preview_graph(&g, OUTPUT_ID).is_err());
        assert!(preview_graph(&g, "nope").is_err());
    }

    #[test]
    fn a_texture_property_is_sampled() {
        let mut g = ShaderGraph::template(Lighting::Lit);
        g.properties.push(GraphProperty {
            name: "Main".into(),
            reference: "_Main".into(),
            kind: PropertyType::Texture2D,
            default: [0.0; 4],
            texture: String::new(),
        });
        let n = ops::apply(
            &mut g,
            &GraphOp::AddNode { kind: "Property".into(), id: None, position: [0.0; 2], values: vec![], options: vec![("property".into(), "_Main".into())] },
        )
        .unwrap()
        .remove(0);
        let out = generate_preview(&g, &n, "preview").unwrap();
        assert!(out.wgsl.contains("sg_sample_texture("), "{}", out.wgsl);
    }
}
