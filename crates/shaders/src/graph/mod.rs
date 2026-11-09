//! Shader Graph (Unity's): a node graph saved as `*.shadergraph.ron` that
//! turns into a WGSL shader for [`crate::ShaderMaterial`].
//!
//! * [`ShaderGraph`] is the file: nodes (with inline values for inputs that
//!   have no wire), edges (output port to input port), exposed properties
//!   (edited per object on its ShaderMaterial) and the surface settings. The
//!   master node is the node with id [`OUTPUT_ID`].
//! * [`nodes`] is the node library: one table entry per node kind (ports,
//!   defaults, the WGSL each output becomes).
//! * [`codegen`] writes the WGSL: one `let` per node output, in a
//!   self-contained `graph_surface` (and `graph_vertex`) function, wrapped by
//!   entry points that use the `editor::shader_material` prelude.
//! * [`ops`] are the edits (add a node, connect, set a value, …), shared by the
//!   editor's window and its `editor.shadergraph_edit` API.
//! * [`ShaderGraphLoader`] loads the file *as a [`bevy::shader::Shader`]*, so
//!   `ShaderMaterial::shader = "shaders/x.shadergraph.ron"` works like a
//!   `.wgsl` path, hot reload included, in the editor and in a built game.
//!
//! See `docs/SHADERS.md` ("Shader Graph").

use std::collections::BTreeMap;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::prelude::*;
use bevy::shader::Shader;
use serde::{Deserialize, Serialize};

pub mod clipboard;
pub mod codegen;
pub mod nodes;
pub mod ops;
pub mod preview;

pub use clipboard::GraphClipboard;
pub use codegen::{Generated, GraphError, PropertySlot, Slot, generate};
pub use ops::GraphOp;

/// File extension of Shader Graph files (without the leading dot).
pub const GRAPH_EXTENSION: &str = "shadergraph.ron";
/// The id of the master (output) node; every graph has exactly one.
pub const OUTPUT_ID: &str = "output";
/// The label of a graph file's second shader, its Alpha Clipping in the
/// depth prepass and shadows (`shaders/x.shadergraph.ron#prepass`).
pub const PREPASS_LABEL: &str = "prepass";

pub fn is_graph_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".shadergraph.ron")
}

// ---------------------------------------------------------------------------
// The file
// ---------------------------------------------------------------------------

/// A Shader Graph file.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ShaderGraph {
    pub settings: GraphSettings,
    /// Exposed properties (Unity's Blackboard), in order.
    pub properties: Vec<GraphProperty>,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

/// Opaque or see-through (Unity's Surface Type).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SurfaceType {
    #[default]
    Opaque,
    Transparent,
}

/// Lit (Bevy PBR lighting, shadows, fog) or Unlit (the color as it is).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Lighting {
    #[default]
    Lit,
    Unlit,
}

/// Graph Settings (Unity's Graph Inspector ▸ Graph Settings).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(default)]
pub struct GraphSettings {
    pub surface: SurfaceType,
    pub lighting: Lighting,
    /// Render back faces too.
    pub two_sided: bool,
    /// Discard pixels whose Alpha is below Alpha Clip Threshold.
    pub alpha_clip: bool,
}

/// The type of an exposed property.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum PropertyType {
    Float,
    /// A Float shown as a slider from `min` to `max`.
    Range { min: f32, max: f32 },
    Color,
    Vector2,
    Vector3,
    Vector4,
    /// A texture of the object: ShaderMaterial `texture`, then `texture_2`
    /// .. `texture_4` (up to 4 per graph).
    Texture2D,
    /// 0 or 1 (a Float in the shader: test it with Step or Comparison).
    Boolean,
}

impl PropertyType {
    /// Every type, for menus.
    pub const ALL: [PropertyType; 8] = [
        PropertyType::Float,
        PropertyType::Range { min: 0.0, max: 1.0 },
        PropertyType::Color,
        PropertyType::Vector2,
        PropertyType::Vector3,
        PropertyType::Vector4,
        PropertyType::Texture2D,
        PropertyType::Boolean,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            PropertyType::Float => "Float",
            PropertyType::Range { .. } => "Range",
            PropertyType::Color => "Color",
            PropertyType::Vector2 => "Vector2",
            PropertyType::Vector3 => "Vector3",
            PropertyType::Vector4 => "Vector4",
            PropertyType::Texture2D => "Texture2D",
            PropertyType::Boolean => "Boolean",
        }
    }

    /// A type by name ("float", "Range", "color", "vector3", "texture2d", "bool"…).
    pub fn parse(name: &str) -> Option<PropertyType> {
        let n = name.trim().to_ascii_lowercase().replace([' ', '_'], "");
        Some(match n.as_str() {
            "float" | "vector1" => PropertyType::Float,
            "range" | "slider" => PropertyType::Range { min: 0.0, max: 1.0 },
            "color" | "colour" => PropertyType::Color,
            "vector2" | "vec2" => PropertyType::Vector2,
            "vector3" | "vec3" => PropertyType::Vector3,
            "vector4" | "vec4" => PropertyType::Vector4,
            "texture2d" | "texture" => PropertyType::Texture2D,
            "boolean" | "bool" => PropertyType::Boolean,
            _ => return None,
        })
    }

    /// Numbers the property takes in the shader (0 for a texture).
    pub fn dims(&self) -> u8 {
        match self {
            PropertyType::Float | PropertyType::Range { .. } | PropertyType::Boolean => 1,
            PropertyType::Vector2 => 2,
            PropertyType::Vector3 => 3,
            PropertyType::Vector4 | PropertyType::Color => 4,
            PropertyType::Texture2D => 0,
        }
    }
}

/// An exposed property: one value per object (its ShaderMaterial).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GraphProperty {
    /// The name shown in the Blackboard and the Inspector, e.g. "Rim Color".
    pub name: String,
    /// Unity's reference name, e.g. "_RimColor": what Property nodes and the
    /// API use; stays when the name changes.
    pub reference: String,
    pub kind: PropertyType,
    /// The value a new object gets (a color in sRGB 0..1, alpha last; a
    /// Float in `x`; a Boolean 0 or 1).
    #[serde(default)]
    pub default: [f32; 4],
    /// Texture2D: the default image, relative to assets/ ("" = plain white).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub texture: String,
}

/// A node of the graph.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GraphNode {
    /// Unique in the graph, e.g. "n3" (letters, digits and single `_`).
    pub id: String,
    /// The node kind, e.g. "Add", "FresnelEffect" (see [`nodes::NODES`]).
    pub kind: String,
    /// Top-left corner on the canvas (graph units = points at zoom 1).
    pub position: [f32; 2],
    /// Inline values of input ports without a wire, by port id (only the
    /// ones set; the others use the port's default).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, [f32; 4]>,
    /// Node settings, e.g. `"space": "World"` (Position), `"mask": "xy"`
    /// (Swizzle), `"property": "_Tint"` (Property).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
}

/// A wire from an output port to an input port.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct GraphEdge {
    pub from: String,
    pub from_port: String,
    pub to: String,
    pub to_port: String,
}

impl GraphNode {
    pub fn new(id: impl Into<String>, kind: impl Into<String>, position: [f32; 2]) -> Self {
        Self { id: id.into(), kind: kind.into(), position, values: BTreeMap::new(), options: BTreeMap::new() }
    }

    pub fn def(&self) -> Option<&'static nodes::NodeDef> {
        nodes::find(&self.kind)
    }

    /// A node setting (or its default).
    pub fn option(&self, id: &str) -> String {
        if let Some(v) = self.options.get(id) {
            return v.clone();
        }
        self.def().and_then(|d| d.options.iter().find(|o| o.id == id)).map(|o| o.default.to_string()).unwrap_or_default()
    }
}

impl ShaderGraph {
    pub fn from_ron(text: &str) -> Result<ShaderGraph, String> {
        let mut graph: ShaderGraph = ron::from_str(text).map_err(|e| e.to_string())?;
        graph.ensure_output();
        Ok(graph)
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::default().struct_names(false);
        let mut text = ron::ser::to_string_pretty(self, config).unwrap_or_default();
        text.push('\n');
        text
    }

    /// Every graph has its master node (a file without one gets it back).
    pub fn ensure_output(&mut self) {
        if !self.nodes.iter().any(|n| n.id == OUTPUT_ID) {
            self.nodes.push(GraphNode::new(OUTPUT_ID, nodes::OUTPUT_KIND, [320.0, -120.0]));
        }
    }

    pub fn node(&self, id: &str) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: &str) -> Option<&mut GraphNode> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn property(&self, reference: &str) -> Option<&GraphProperty> {
        self.properties.iter().find(|p| p.reference == reference)
    }

    /// The edge into an input port, if any.
    pub fn edge_into(&self, node: &str, port: &str) -> Option<&GraphEdge> {
        self.edges.iter().find(|e| e.to == node && e.to_port == port)
    }

    /// A free node id: "n1", "n2", …
    pub fn next_node_id(&self) -> String {
        let max = self.nodes.iter().filter_map(|n| n.id.strip_prefix('n')?.parse::<u32>().ok()).max().unwrap_or(0);
        format!("n{}", max + 1)
    }

    /// A reference name not used yet, from `wanted` ("_Color", "_Color1", …).
    pub fn free_reference(&self, wanted: &str) -> String {
        let base = reference_from(wanted);
        if self.property(&base).is_none() {
            return base;
        }
        (1..).map(|n| format!("{base}{n}")).find(|r| self.property(r).is_none()).unwrap_or(base)
    }

    /// The new graph Assets ▸ Create ▸ Shader Graph writes: a Color property
    /// into Base Color, Lit or Unlit.
    pub fn template(lighting: Lighting) -> ShaderGraph {
        let mut prop = GraphNode::new("n1", "Property", [-40.0, -40.0]);
        prop.options.insert("property".into(), "_BaseColor".into());
        ShaderGraph {
            settings: GraphSettings { lighting, ..default() },
            properties: vec![GraphProperty {
                name: "Base Color".into(),
                reference: "_BaseColor".into(),
                kind: PropertyType::Color,
                default: [0.8, 0.8, 0.8, 1.0],
                texture: String::new(),
            }],
            nodes: vec![prop, GraphNode::new(OUTPUT_ID, nodes::OUTPUT_KIND, [240.0, -120.0])],
            edges: vec![GraphEdge { from: "n1".into(), from_port: "Out".into(), to: OUTPUT_ID.into(), to_port: "BaseColor".into() }],
        }
    }
}

/// "Rim Color" → "_RimColor"; "_x" stays.
pub fn reference_from(name: &str) -> String {
    let body: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let body = body.trim_start_matches('_');
    if body.is_empty() { "_Property".to_string() } else { format!("_{body}") }
}

/// Whether `id` can be a node id: letters, digits and single underscores,
/// not starting with a digit (it becomes part of WGSL names).
pub fn valid_node_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !id.starts_with(|c: char| c.is_ascii_digit())
        && !id.contains("__")
        && !id.ends_with('_')
}

// ---------------------------------------------------------------------------
// Property values on a ShaderMaterial
// ---------------------------------------------------------------------------

/// Put the graph's property defaults into the slots of `sm` (a ShaderMaterial
/// that just got this graph). Unknown slots (the graph doesn't generate) are
/// left alone.
pub fn apply_defaults(graph: &ShaderGraph, sm: &mut crate::ShaderMaterial) {
    let Ok(slots) = codegen::allocate_slots(&graph.properties) else { return };
    for (prop, slot) in graph.properties.iter().zip(&slots) {
        write_slot(sm, prop, &slot.slot, prop.default);
    }
}

/// Write one property value into its slot of `sm` (a texture slot gets the
/// property's default texture: [`write_texture`] sets another).
pub fn write_slot(sm: &mut crate::ShaderMaterial, prop: &GraphProperty, slot: &Slot, value: [f32; 4]) {
    let [r, g, b, a] = value;
    // A color in a number slot: the shader reads it as it is, so linear.
    let numbers = if prop.kind == PropertyType::Color {
        let l = Color::srgba(r, g, b, a).to_linear();
        [l.red, l.green, l.blue, l.alpha]
    } else {
        value
    };
    let (target, start, len): (&mut Vec4, u8, u8) = match *slot {
        Slot::Color => {
            sm.color = Color::srgba(r, g, b, a);
            return;
        }
        Slot::SecondaryColor => {
            sm.secondary_color = Color::srgba(r, g, b, a);
            return;
        }
        Slot::Texture(index) => {
            write_texture(sm, index, &prop.texture);
            return;
        }
        Slot::Params { start, len } => (&mut sm.params, start, len),
        Slot::ExtraParams { start, len } => (&mut sm.extra_params, start, len),
        Slot::Block { index, start, len } => match sm.block_entry_mut(index as usize) {
            Some(entry) => (entry, start, len),
            None => return,
        },
    };
    for k in 0..len as usize {
        target[start as usize + k] = numbers[k];
    }
}

/// Set texture slot `index` of `sm` to `path` (relative to assets/).
pub fn write_texture(sm: &mut crate::ShaderMaterial, index: u8, path: &str) {
    if let Some(slot) = sm.texture_slot_mut(index as usize) {
        *slot = path.trim().replace('\\', "/");
    }
}

/// The texture path in texture slot `index` of `sm` ("" when none).
pub fn read_texture(sm: &crate::ShaderMaterial, index: u8) -> String {
    sm.texture_slot(index as usize).cloned().unwrap_or_default()
}

/// Read one property value from its slot of `sm` (inverse of [`write_slot`];
/// zeros for a texture, see [`read_texture`]).
pub fn read_slot(sm: &crate::ShaderMaterial, prop: &GraphProperty, slot: &Slot) -> [f32; 4] {
    let (source, start, len) = match *slot {
        Slot::Color => return sm.color.to_srgba().to_f32_array(),
        Slot::SecondaryColor => return sm.secondary_color.to_srgba().to_f32_array(),
        Slot::Texture(_) => return [0.0; 4],
        Slot::Params { start, len } => (sm.params, start, len),
        Slot::ExtraParams { start, len } => (sm.extra_params, start, len),
        // (An entry the block doesn't have yet reads as zeros, as on the GPU.)
        Slot::Block { index, start, len } => (sm.property_block.get(index as usize).copied().unwrap_or(Vec4::ZERO), start, len),
    };
    let mut v = [0.0; 4];
    for k in 0..len as usize {
        v[k] = source[start as usize + k];
    }
    if prop.kind == PropertyType::Color {
        let s = Color::linear_rgba(v[0], v[1], v[2], v[3]).to_srgba();
        return [s.red, s.green, s.blue, s.alpha];
    }
    v
}

// ---------------------------------------------------------------------------
// The loader: a .shadergraph.ron file is a Shader
// ---------------------------------------------------------------------------

/// Loads `*.shadergraph.ron` as a [`Shader`] (the generated WGSL), next to
/// Bevy's own shader loader (Bevy picks a loader by the asset type and then
/// by the longest matching extension).
#[derive(Default, TypePath)]
pub struct ShaderGraphLoader;

impl AssetLoader for ShaderGraphLoader {
    type Asset = Shader;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), load_context: &mut LoadContext<'_>) -> Result<Shader, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
        // (As Bevy's shader loader names its shaders: the asset path with `/`.)
        let path = load_context.path().to_string().replace(std::path::MAIN_SEPARATOR, "/");
        let graph = ShaderGraph::from_ron(text).map_err(|e| std::io::Error::other(format!("{path}: {e}")))?;
        let generated = codegen::generate(&graph, &path).map_err(|e| std::io::Error::other(format!("{path}: {e}")))?;
        // Alpha Clipping's shader for the depth prepass and shadows, as
        // `<path>#prepass` (always there, so loading it never fails).
        let prepass_path = format!("{path}#{PREPASS_LABEL}");
        load_context.add_labeled_asset(PREPASS_LABEL, Shader::from_wgsl(generated.prepass_wgsl, prepass_path));
        Ok(Shader::from_wgsl(generated.wgsl, path))
    }

    fn extensions(&self) -> &[&str] {
        &[GRAPH_EXTENSION]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ron_round_trip() {
        let mut g = ShaderGraph::template(Lighting::Lit);
        g.settings.surface = SurfaceType::Transparent;
        g.properties.push(GraphProperty {
            name: "Speed".into(),
            reference: "_Speed".into(),
            kind: PropertyType::Range { min: 0.0, max: 5.0 },
            default: [2.0, 0.0, 0.0, 0.0],
            texture: String::new(),
        });
        let mut n = GraphNode::new("n2", "Swizzle", [10.0, 20.0]);
        n.options.insert("mask".into(), "xy".into());
        n.values.insert("In".into(), [1.0, 2.0, 3.0, 4.0]);
        g.nodes.push(n);
        let text = g.to_ron();
        let back = ShaderGraph::from_ron(&text).expect("parses");
        assert_eq!(back, g, "{text}");
    }

    #[test]
    fn missing_fields_default_and_output_comes_back() {
        let g = ShaderGraph::from_ron("(nodes: [(id: \"n1\", kind: \"Time\", position: (0.0, 0.0))])").unwrap();
        assert_eq!(g.settings, GraphSettings::default());
        assert!(g.node(OUTPUT_ID).is_some(), "the master node is added");
        assert!(g.edges.is_empty() && g.properties.is_empty());
    }

    #[test]
    fn references_and_ids() {
        assert_eq!(reference_from("Rim Color"), "_RimColor");
        assert_eq!(reference_from("_Speed"), "_Speed");
        assert_eq!(reference_from("!!"), "_Property");
        let g = ShaderGraph::template(Lighting::Lit);
        assert_eq!(g.free_reference("Base Color"), "_BaseColor1");
        assert_eq!(g.next_node_id(), "n2");
        assert!(valid_node_id("fresnel_2") && valid_node_id("n3"));
        assert!(!valid_node_id("2n") && !valid_node_id("a__b") && !valid_node_id("a-b") && !valid_node_id("a_"));
    }

    #[test]
    fn defaults_go_into_slots_and_read_back() {
        let mut g = ShaderGraph::template(Lighting::Lit);
        g.properties.push(GraphProperty {
            name: "Tiling".into(),
            reference: "_Tiling".into(),
            kind: PropertyType::Vector2,
            default: [3.0, 4.0, 0.0, 0.0],
            texture: String::new(),
        });
        g.properties.push(GraphProperty {
            name: "Main".into(),
            reference: "_Main".into(),
            kind: PropertyType::Texture2D,
            default: [0.0; 4],
            texture: "textures/a.png".into(),
        });
        let mut sm = crate::ShaderMaterial::default();
        apply_defaults(&g, &mut sm);
        assert_eq!(sm.params.x, 3.0);
        assert_eq!(sm.params.y, 4.0);
        assert_eq!(sm.texture, "textures/a.png");
        let c = sm.color.to_srgba();
        assert!((c.red - 0.8).abs() < 1e-5);
        let slots = codegen::allocate_slots(&g.properties).unwrap();
        assert_eq!(read_slot(&sm, &g.properties[1], &slots[1].slot), [3.0, 4.0, 0.0, 0.0]);
    }

    #[test]
    fn defaults_fill_the_property_block_and_the_extra_textures() {
        let mut g = ShaderGraph::template(Lighting::Lit);
        let prop = |name: &str, kind: PropertyType, default: [f32; 4], texture: &str| GraphProperty {
            name: name.into(),
            reference: reference_from(name),
            kind,
            default,
            texture: texture.into(),
        };
        for k in 0..3 {
            g.properties.push(prop(&format!("V{k}"), PropertyType::Vector4, [k as f32 + 1.0; 4], ""));
        }
        g.properties.push(prop("Tint", PropertyType::Color, [1.0, 0.0, 0.0, 1.0], ""));
        g.properties.push(prop("Glow", PropertyType::Color, [0.0, 0.5, 0.0, 1.0], ""));
        g.properties.push(prop("A", PropertyType::Texture2D, [0.0; 4], "a.png"));
        g.properties.push(prop("B", PropertyType::Texture2D, [0.0; 4], "b.png"));
        let mut sm = crate::ShaderMaterial::default();
        apply_defaults(&g, &mut sm);
        let slots = codegen::allocate_slots(&g.properties).unwrap();
        // V0 params, V1 extra_params, V2 block[0]; Tint secondary_color; Glow block[1] (linear there).
        assert_eq!(sm.params, Vec4::splat(1.0));
        assert_eq!(sm.extra_params, Vec4::splat(2.0));
        assert_eq!(sm.property_block.len(), 2);
        assert_eq!(sm.property_block[0], Vec4::splat(3.0));
        assert!((sm.property_block[1].y - Color::srgb(0.0, 0.5, 0.0).to_linear().green).abs() < 1e-5);
        assert_eq!((sm.texture.as_str(), sm.texture_2.as_str()), ("a.png", "b.png"));
        for (p, s) in g.properties.iter().zip(&slots).filter(|(p, _)| p.kind != PropertyType::Texture2D) {
            let back = read_slot(&sm, p, &s.slot);
            let n = p.kind.dims() as usize;
            assert!(back[..n].iter().zip(&p.default[..n]).all(|(a, b)| (a - b).abs() < 1e-4), "{}: {back:?}", p.name);
        }
        assert_eq!(read_texture(&sm, 1), "b.png");
        // An object without the block yet reads zeros, as the GPU does.
        let fresh = crate::ShaderMaterial::default();
        assert_eq!(read_slot(&fresh, &g.properties[3], &slots[3].slot), [0.0; 4]);
    }
}
