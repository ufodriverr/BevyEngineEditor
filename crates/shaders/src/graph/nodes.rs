//! The Shader Graph node library: one [`NodeDef`] per node kind, all in
//! [`NODES`]. Adding a node is one entry: its ports (with the default used
//! when an input has no wire), and for each output the WGSL expression it
//! becomes.
//!
//! An output's expression is a template: `{A}` is the input port `A`
//! (converted to the port's type), `{@RGBA}` another output of the same node
//! (outputs are written in order). Helper functions it calls (`sg_*`) are
//! listed in `helpers` and written once into the shader (see
//! [`super::codegen::HELPERS`]). The few nodes whose code depends on a
//! setting (Position's space, Swizzle's mask, Property) have an [`Emit::Code`]
//! function instead.

use super::codegen::EmitCtx;

/// A port's value type. `Dynamic` ports take the size of the widest wire
/// connected to the node's dynamic inputs (Unity's Dynamic Vector); a
/// `DynamicVector` is the same but at least a Vector2 (Dot, Normalize).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortType {
    Float,
    Vec2,
    Vec3,
    Vec4,
    Dynamic,
    DynamicVector,
    /// A Texture2D property (only into Sample Texture 2D's Texture).
    Texture,
    /// Swizzle's output: as many numbers as its mask has letters.
    FromMask,
    /// Property's output: the property's type.
    FromProperty,
}

impl PortType {
    /// Fixed size (1..4), None for the resolved ones.
    pub fn dims(self) -> Option<u8> {
        match self {
            PortType::Float => Some(1),
            PortType::Vec2 => Some(2),
            PortType::Vec3 => Some(3),
            PortType::Vec4 => Some(4),
            _ => None,
        }
    }
}

/// The type name of a size (0 = texture), as the UI and the API show it.
pub fn type_name(dims: u8) -> &'static str {
    match dims {
        0 => "Texture2D",
        1 => "Float",
        2 => "Vector2",
        3 => "Vector3",
        _ => "Vector4",
    }
}

/// What an input without a wire uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PortDefault {
    /// A value, editable on the node (only as many numbers as the port has).
    Value([f32; 4]),
    /// A graph input (as Unity's UV ports use the mesh UVs): its WGSL and size.
    Input(&'static str, u8),
    /// Nothing (a Texture port: the object's texture).
    None,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PortDef {
    /// The id used in the file and the API ("A", "UV", "BaseColor").
    pub id: &'static str,
    /// What the node shows ("Base Color").
    pub label: &'static str,
    pub ty: PortType,
    pub default: PortDefault,
    /// The inline value is a color (sRGB on the node, linear in the shader).
    pub color: bool,
    /// Output node: the port belongs to the vertex stage.
    pub vertex: bool,
}

/// How an output becomes WGSL.
#[derive(Clone, Copy)]
pub enum Emit {
    Template(&'static str),
    Code(fn(&EmitCtx) -> Result<String, String>),
}

#[derive(Clone, Copy)]
pub struct OutputDef {
    pub id: &'static str,
    pub label: &'static str,
    pub ty: PortType,
    pub emit: Emit,
    /// An intermediate value other outputs use (not a port).
    pub hidden: bool,
}

/// A node setting (a dropdown, or free text when `choices` is empty).
#[derive(Clone, Copy, Debug)]
pub struct OptionDef {
    pub id: &'static str,
    pub label: &'static str,
    pub choices: &'static [&'static str],
    pub default: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Input,
    Constant,
    Math,
    Channel,
    Uv,
    Procedural,
    Texture,
    Artistic,
    Output,
}

impl Category {
    pub const ALL: [Category; 8] = [
        Category::Input,
        Category::Constant,
        Category::Math,
        Category::Channel,
        Category::Uv,
        Category::Procedural,
        Category::Texture,
        Category::Artistic,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Category::Input => "Input",
            Category::Constant => "Constant",
            Category::Math => "Math",
            Category::Channel => "Channel",
            Category::Uv => "UV",
            Category::Procedural => "Procedural",
            Category::Texture => "Texture",
            Category::Artistic => "Artistic",
            Category::Output => "Output",
        }
    }

    /// The node header color (sRGB), one per category.
    pub fn color(self) -> [u8; 3] {
        match self {
            Category::Input => [170, 70, 70],
            Category::Constant => [120, 80, 160],
            Category::Math => [60, 100, 170],
            Category::Channel => [40, 130, 125],
            Category::Uv => [190, 115, 40],
            Category::Procedural => [150, 135, 40],
            Category::Texture => [175, 70, 130],
            Category::Artistic => [95, 140, 60],
            Category::Output => [70, 70, 78],
        }
    }
}

pub struct NodeDef {
    /// The kind id saved in the file ("FresnelEffect").
    pub kind: &'static str,
    /// The title on the node ("Fresnel Effect").
    pub name: &'static str,
    pub category: Category,
    /// One line for the Create Node menu and the API.
    pub description: &'static str,
    pub inputs: &'static [PortDef],
    pub outputs: &'static [OutputDef],
    pub options: &'static [OptionDef],
    /// Helper functions (by name) its WGSL calls.
    pub helpers: &'static [&'static str],
}

impl NodeDef {
    pub fn input(&self, port: &str) -> Option<&'static PortDef> {
        find_port(self.inputs, port)
    }

    pub fn output(&self, port: &str) -> Option<&'static OutputDef> {
        let wanted = norm(port);
        self.outputs.iter().find(|o| !o.hidden && (norm(o.id) == wanted || norm(o.label) == wanted))
    }

    /// The outputs shown as ports.
    pub fn visible_outputs(&self) -> impl Iterator<Item = &'static OutputDef> {
        self.outputs.iter().filter(|o| !o.hidden)
    }
}

fn find_port(ports: &'static [PortDef], port: &str) -> Option<&'static PortDef> {
    let wanted = norm(port);
    ports.iter().find(|p| norm(p.id) == wanted || norm(p.label) == wanted)
}

/// Lower case without spaces, underscores and parentheses, for loose matching.
pub fn norm(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, ' ' | '_' | '(' | ')' | '-')).flat_map(char::to_lowercase).collect()
}

/// The node kind for a name or kind id ("Fresnel Effect", "fresnel_effect", "FresnelEffect").
pub fn find(kind: &str) -> Option<&'static NodeDef> {
    let wanted = norm(kind);
    NODES.iter().chain([&OUTPUT]).find(|d| norm(d.kind) == wanted || norm(d.name) == wanted)
}

// ---------------------------------------------------------------------------
// Table helpers
// ---------------------------------------------------------------------------

const fn value(id: &'static str, ty: PortType, v: [f32; 4]) -> PortDef {
    PortDef { id, label: id, ty, default: PortDefault::Value(v), color: false, vertex: false }
}

const fn named(id: &'static str, label: &'static str, ty: PortType, v: [f32; 4]) -> PortDef {
    PortDef { id, label, ty, default: PortDefault::Value(v), color: false, vertex: false }
}

const fn color(id: &'static str, label: &'static str, ty: PortType, v: [f32; 4]) -> PortDef {
    PortDef { id, label, ty, default: PortDefault::Value(v), color: true, vertex: false }
}

const fn bound(id: &'static str, label: &'static str, ty: PortType, input: &'static str, dims: u8) -> PortDef {
    PortDef { id, label, ty, default: PortDefault::Input(input, dims), color: false, vertex: false }
}

const fn out(id: &'static str, ty: PortType, template: &'static str) -> OutputDef {
    OutputDef { id, label: id, ty, emit: Emit::Template(template), hidden: false }
}

const fn out_named(id: &'static str, label: &'static str, ty: PortType, template: &'static str) -> OutputDef {
    OutputDef { id, label, ty, emit: Emit::Template(template), hidden: false }
}

const fn hidden(id: &'static str, ty: PortType, template: &'static str) -> OutputDef {
    OutputDef { id, label: id, ty, emit: Emit::Template(template), hidden: true }
}

const fn code(id: &'static str, ty: PortType, f: fn(&EmitCtx) -> Result<String, String>) -> OutputDef {
    OutputDef { id, label: id, ty, emit: Emit::Code(f), hidden: false }
}

const ZERO: [f32; 4] = [0.0; 4];
const ONE: [f32; 4] = [1.0; 4];
const fn v1(x: f32) -> [f32; 4] {
    [x, 0.0, 0.0, 0.0]
}
const fn v2(x: f32, y: f32) -> [f32; 4] {
    [x, y, 0.0, 0.0]
}

use Category as C;
use PortType::{Dynamic as D, DynamicVector as DV, Float as F, Vec2 as V2, Vec3 as V3, Vec4 as V4};

/// A node with inputs A and B and one dynamic output.
macro_rules! binary {
    ($kind:literal, $name:literal, $desc:literal, $b:expr, $t:literal) => {
        NodeDef {
            kind: $kind,
            name: $name,
            category: C::Math,
            description: $desc,
            inputs: &[value("A", D, ZERO), value("B", D, $b)],
            outputs: &[out("Out", D, $t)],
            options: &[],
            helpers: &[],
        }
    };
}

/// A node with one dynamic input In and one dynamic output.
macro_rules! unary {
    ($kind:literal, $name:literal, $desc:literal, $t:literal) => {
        NodeDef {
            kind: $kind,
            name: $name,
            category: C::Math,
            description: $desc,
            inputs: &[value("In", D, ZERO)],
            outputs: &[out("Out", D, $t)],
            options: &[],
            helpers: &[],
        }
    };
}

// ---------------------------------------------------------------------------
// Code for the nodes with settings
// ---------------------------------------------------------------------------

fn position_code(ctx: &EmitCtx) -> Result<String, String> {
    Ok(match ctx.node.option("space").as_str() {
        "World" => "i.position_world".into(),
        _ => "i.object_position".into(),
    })
}

fn swizzle_code(ctx: &EmitCtx) -> Result<String, String> {
    let mask = swizzle_mask(&ctx.node.option("mask"))?;
    Ok(format!("({}).{mask}", ctx.input("In")))
}

/// A Swizzle mask as WGSL letters: 1 to 4 of x y z w (or r g b a).
pub fn swizzle_mask(mask: &str) -> Result<String, String> {
    let m: String = mask
        .trim()
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            'r' => 'x',
            'g' => 'y',
            'b' => 'z',
            'a' => 'w',
            other => other,
        })
        .collect();
    if m.is_empty() || m.len() > 4 || !m.chars().all(|c| matches!(c, 'x' | 'y' | 'z' | 'w')) {
        return Err(format!("Swizzle mask '{mask}': use 1 to 4 of x, y, z, w (or r, g, b, a)"));
    }
    Ok(m)
}

/// Sample Texture 2D: the sampler of its texture slot (the vertex stage's
/// samples the full-size mip: no derivatives there).
fn sample_code(ctx: &EmitCtx) -> Result<String, String> {
    let helper = super::codegen::texture_helper_name(ctx.texture_index(), ctx.vertex_stage());
    Ok(format!("{helper}({})", ctx.input("UV")))
}

fn property_code(ctx: &EmitCtx) -> Result<String, String> {
    let reference = ctx.node.option("property");
    match ctx.property_wgsl(&reference) {
        Some(expr) => Ok(expr),
        None if reference.is_empty() => Err("this Property node names no property".into()),
        None => Err(format!("no property '{reference}' on the Blackboard")),
    }
}

// ---------------------------------------------------------------------------
// The library
// ---------------------------------------------------------------------------

/// The master node: what the graph's fragment (and vertex) stage outputs.
pub const OUTPUT_KIND: &str = "Output";

pub static OUTPUT: NodeDef = NodeDef {
    kind: OUTPUT_KIND,
    name: "Output",
    category: C::Output,
    description: "The master node: what the shader draws (Fragment) and how far it moves vertices (Vertex).",
    inputs: &[
        PortDef {
            id: "PositionOffset",
            label: "Position Offset",
            ty: V3,
            default: PortDefault::Value(ZERO),
            color: false,
            vertex: true,
        },
        color("BaseColor", "Base Color", V3, [0.5, 0.5, 0.5, 1.0]),
        named("Alpha", "Alpha", F, v1(1.0)),
        named("AlphaClipThreshold", "Alpha Clip Threshold", F, v1(0.5)),
        color("Emission", "Emission", V3, [0.0, 0.0, 0.0, 1.0]),
        named("Metallic", "Metallic", F, v1(0.0)),
        named("Smoothness", "Smoothness", F, v1(0.5)),
        named("NormalTS", "Normal (Tangent Space)", V3, [0.0, 0.0, 1.0, 0.0]),
        named("Occlusion", "Ambient Occlusion", F, v1(1.0)),
    ],
    outputs: &[],
    options: &[],
    helpers: &[],
};

/// Every node kind the Create Node menu offers, by category.
pub static NODES: &[NodeDef] = &[
    // --- Input -------------------------------------------------------------
    NodeDef {
        kind: "Time",
        name: "Time",
        category: C::Input,
        description: "Seconds since start (freezes while paused), its sine and cosine, and the frame time.",
        inputs: &[],
        outputs: &[
            out("Time", F, "i.seconds"),
            out_named("SineTime", "Sine Time", F, "sin(i.seconds)"),
            out_named("CosineTime", "Cosine Time", F, "cos(i.seconds)"),
            out_named("DeltaTime", "Delta Time", F, "i.delta_seconds"),
        ],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "UV",
        name: "UV",
        category: C::Input,
        description: "The mesh's texture coordinates (world XZ when it has none).",
        inputs: &[],
        outputs: &[out("Out", V2, "i.uv")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Position",
        name: "Position",
        category: C::Input,
        description: "The pixel's (or vertex's) position: Object space (a default cube spans -0.5..0.5) or World.",
        inputs: &[],
        outputs: &[code("Out", V3, position_code)],
        options: &[OptionDef { id: "space", label: "Space", choices: &["Object", "World"], default: "Object" }],
        helpers: &[],
    },
    NodeDef {
        kind: "NormalVector",
        name: "Normal Vector",
        category: C::Input,
        description: "The surface normal in world space (unit length).",
        inputs: &[],
        outputs: &[out("Out", V3, "i.normal_world")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "ViewDirection",
        name: "View Direction",
        category: C::Input,
        description: "Unit vector from the surface towards the camera, in world space.",
        inputs: &[],
        outputs: &[out("Out", V3, "i.view_direction")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "VertexColor",
        name: "Vertex Color",
        category: C::Input,
        description: "The mesh's vertex color (white when it has none).",
        inputs: &[],
        outputs: &[out("Out", V4, "i.vertex_rgba")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "ScreenPosition",
        name: "Screen Position",
        category: C::Input,
        description: "Where the pixel is on the screen: xy 0..1 from the top-left corner, z depth.",
        inputs: &[],
        outputs: &[out("Out", V4, "i.position_screen")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Property",
        name: "Property",
        category: C::Input,
        description: "An exposed property of the Blackboard (set per object on its ShaderMaterial). Drag one from the Blackboard.",
        inputs: &[],
        outputs: &[code("Out", PortType::FromProperty, property_code)],
        options: &[OptionDef { id: "property", label: "Property", choices: &[], default: "" }],
        helpers: &[],
    },
    // --- Constant ----------------------------------------------------------
    NodeDef {
        kind: "Float",
        name: "Float",
        category: C::Constant,
        description: "A number.",
        inputs: &[value("X", F, ZERO)],
        outputs: &[out("Out", F, "{X}")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Vector2",
        name: "Vector 2",
        category: C::Constant,
        description: "Two numbers.",
        inputs: &[value("X", F, ZERO), value("Y", F, ZERO)],
        outputs: &[out("Out", V2, "vec2<f32>({X}, {Y})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Vector3",
        name: "Vector 3",
        category: C::Constant,
        description: "Three numbers.",
        inputs: &[value("X", F, ZERO), value("Y", F, ZERO), value("Z", F, ZERO)],
        outputs: &[out("Out", V3, "vec3<f32>({X}, {Y}, {Z})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Vector4",
        name: "Vector 4",
        category: C::Constant,
        description: "Four numbers.",
        inputs: &[value("X", F, ZERO), value("Y", F, ZERO), value("Z", F, ZERO), value("W", F, ZERO)],
        outputs: &[out("Out", V4, "vec4<f32>({X}, {Y}, {Z}, {W})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Color",
        name: "Color",
        category: C::Constant,
        description: "A color (picked in sRGB, linear in the shader); alpha in w.",
        inputs: &[color("Color", "Color", V4, ONE)],
        outputs: &[out("Out", V4, "{Color}")],
        options: &[],
        helpers: &[],
    },
    // --- Math --------------------------------------------------------------
    binary!("Add", "Add", "A + B.", ZERO, "{A} + {B}"),
    binary!("Subtract", "Subtract", "A - B.", ZERO, "{A} - {B}"),
    binary!("Multiply", "Multiply", "A x B (per component).", ONE, "{A} * {B}"),
    binary!("Divide", "Divide", "A / B (per component).", ONE, "{A} / {B}"),
    binary!("Power", "Power", "A to the power of B.", ONE, "pow({A}, {B})"),
    binary!("Minimum", "Minimum", "The smaller of A and B (per component).", ZERO, "min({A}, {B})"),
    binary!("Maximum", "Maximum", "The larger of A and B (per component).", ZERO, "max({A}, {B})"),
    binary!("Modulo", "Modulo", "The remainder of A / B (for repeating patterns).", ONE, "{A} % {B}"),
    unary!("Absolute", "Absolute", "Drops the sign: |In|.", "abs({In})"),
    unary!("Negate", "Negate", "-In.", "-({In})"),
    unary!("OneMinus", "One Minus", "1 - In (inverts a 0..1 value).", "1.0 - {In}"),
    unary!("Saturate", "Saturate", "Clamps In to 0..1.", "saturate({In})"),
    unary!("Fraction", "Fraction", "The part after the decimal point (0..1, repeats).", "fract({In})"),
    unary!("Floor", "Floor", "Rounds down.", "floor({In})"),
    unary!("Sine", "Sine", "sin(In), In in radians.", "sin({In})"),
    unary!("Cosine", "Cosine", "cos(In), In in radians.", "cos({In})"),
    NodeDef {
        kind: "Clamp",
        name: "Clamp",
        category: C::Math,
        description: "In kept between Min and Max.",
        inputs: &[value("In", D, ZERO), value("Min", D, ZERO), value("Max", D, ONE)],
        outputs: &[out("Out", D, "clamp({In}, {Min}, {Max})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Lerp",
        name: "Lerp",
        category: C::Math,
        description: "Blends from A (T = 0) to B (T = 1).",
        inputs: &[value("A", D, ZERO), value("B", D, ONE), value("T", D, v1(0.5))],
        outputs: &[out("Out", D, "mix({A}, {B}, {T})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Step",
        name: "Step",
        category: C::Math,
        description: "1 where In >= Edge, else 0 (a hard edge).",
        inputs: &[value("Edge", D, v1(0.5)), value("In", D, ZERO)],
        outputs: &[out("Out", D, "step({Edge}, {In})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Smoothstep",
        name: "Smoothstep",
        category: C::Math,
        description: "0 below Edge1, 1 above Edge2, a smooth curve between (a soft edge).",
        inputs: &[value("Edge1", D, ZERO), value("Edge2", D, ONE), value("In", D, ZERO)],
        outputs: &[out("Out", D, "smoothstep({Edge1}, {Edge2}, {In})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Remap",
        name: "Remap",
        category: C::Math,
        description: "Maps In from the range InMinMax (x..y) to OutMinMax (x..y).",
        inputs: &[
            value("In", D, ZERO),
            named("InMinMax", "In Min Max", V2, v2(-1.0, 1.0)),
            named("OutMinMax", "Out Min Max", V2, v2(0.0, 1.0)),
        ],
        outputs: &[out(
            "Out",
            D,
            "{OutMinMax}.x + ({In} - {InMinMax}.x) * ({OutMinMax}.y - {OutMinMax}.x) / ({InMinMax}.y - {InMinMax}.x)",
        )],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "DotProduct",
        name: "Dot Product",
        category: C::Math,
        description: "A . B: 1 for the same direction, 0 at right angles, -1 opposite (unit vectors).",
        inputs: &[value("A", DV, ZERO), value("B", DV, ZERO)],
        outputs: &[out("Out", F, "dot({A}, {B})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "CrossProduct",
        name: "Cross Product",
        category: C::Math,
        description: "A x B: a vector at right angles to both.",
        inputs: &[value("A", V3, ZERO), value("B", V3, ZERO)],
        outputs: &[out("Out", V3, "cross({A}, {B})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Normalize",
        name: "Normalize",
        category: C::Math,
        description: "In scaled to length 1.",
        // (Not zero: normalize of a zero constant is NaN, which naga refuses.)
        inputs: &[value("In", DV, ONE)],
        outputs: &[out("Out", DV, "normalize({In})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Length",
        name: "Length",
        category: C::Math,
        description: "The length of In.",
        inputs: &[value("In", D, ZERO)],
        outputs: &[out("Out", F, "length({In})")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Distance",
        name: "Distance",
        category: C::Math,
        description: "How far A is from B.",
        inputs: &[value("A", D, ZERO), value("B", D, ZERO)],
        outputs: &[out("Out", F, "distance({A}, {B})")],
        options: &[],
        helpers: &[],
    },
    // --- Channel -----------------------------------------------------------
    NodeDef {
        kind: "Split",
        name: "Split",
        category: C::Channel,
        description: "The components of In as four numbers (missing ones are 0).",
        inputs: &[value("In", V4, ZERO)],
        outputs: &[out("R", F, "{In}.x"), out("G", F, "{In}.y"), out("B", F, "{In}.z"), out("A", F, "{In}.w")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Combine",
        name: "Combine",
        category: C::Channel,
        description: "Four numbers into a vector (RGBA, RGB and RG).",
        inputs: &[value("R", F, ZERO), value("G", F, ZERO), value("B", F, ZERO), value("A", F, ZERO)],
        outputs: &[
            out("RGBA", V4, "vec4<f32>({R}, {G}, {B}, {A})"),
            out("RGB", V3, "vec3<f32>({R}, {G}, {B})"),
            out("RG", V2, "vec2<f32>({R}, {G})"),
        ],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Swizzle",
        name: "Swizzle",
        category: C::Channel,
        description: "Reorders or picks components with a mask, e.g. 'xy', 'zyx', 'rrr'.",
        inputs: &[value("In", V4, ZERO)],
        outputs: &[code("Out", PortType::FromMask, swizzle_code)],
        options: &[OptionDef { id: "mask", label: "Mask", choices: &[], default: "xyz" }],
        helpers: &[],
    },
    // --- UV ----------------------------------------------------------------
    NodeDef {
        kind: "TilingAndOffset",
        name: "Tiling And Offset",
        category: C::Uv,
        description: "UV x Tiling + Offset (repeat and scroll a texture or pattern).",
        inputs: &[bound("UV", "UV", V2, "i.uv", 2), value("Tiling", V2, ONE), value("Offset", V2, ZERO)],
        outputs: &[out("Out", V2, "{UV} * {Tiling} + {Offset}")],
        options: &[],
        helpers: &[],
    },
    NodeDef {
        kind: "Rotate",
        name: "Rotate",
        category: C::Uv,
        description: "Turns UV about Center by Rotation (radians).",
        inputs: &[bound("UV", "UV", V2, "i.uv", 2), value("Center", V2, v2(0.5, 0.5)), value("Rotation", F, ZERO)],
        outputs: &[out("Out", V2, "sg_rotate({UV}, {Center}, {Rotation})")],
        options: &[],
        helpers: &["sg_rotate"],
    },
    // --- Procedural --------------------------------------------------------
    NodeDef {
        kind: "SimpleNoise",
        name: "Simple Noise",
        category: C::Procedural,
        description: "Smooth value noise (3 octaves), about 0..0.9.",
        inputs: &[bound("UV", "UV", V2, "i.uv", 2), value("Scale", F, v1(500.0))],
        outputs: &[out("Out", F, "sg_simple_noise({UV}, {Scale})")],
        options: &[],
        helpers: &["sg_hash", "sg_value_noise", "sg_simple_noise"],
    },
    NodeDef {
        kind: "GradientNoise",
        name: "Gradient Noise",
        category: C::Procedural,
        description: "Perlin-style gradient noise, about 0..1.",
        inputs: &[bound("UV", "UV", V2, "i.uv", 2), value("Scale", F, v1(10.0))],
        outputs: &[out("Out", F, "sg_gradient_noise({UV} * {Scale})")],
        options: &[],
        helpers: &["sg_hash", "sg_gradient_dir", "sg_gradient_noise"],
    },
    NodeDef {
        kind: "Voronoi",
        name: "Voronoi",
        category: C::Procedural,
        description: "Cells: Out is the distance to the nearest cell point, Cells a random value per cell.",
        inputs: &[
            bound("UV", "UV", V2, "i.uv", 2),
            named("AngleOffset", "Angle Offset", F, v1(2.0)),
            named("CellDensity", "Cell Density", F, v1(5.0)),
        ],
        outputs: &[
            hidden("Raw", V2, "sg_voronoi({UV}, {AngleOffset}, {CellDensity})"),
            out("Out", F, "{@Raw}.x"),
            out("Cells", F, "{@Raw}.y"),
        ],
        options: &[],
        helpers: &["sg_voronoi_offset", "sg_voronoi"],
    },
    NodeDef {
        kind: "Checkerboard",
        name: "Checkerboard",
        category: C::Procedural,
        description: "A checkerboard of Color A and Color B, Frequency squares per UV unit.",
        inputs: &[
            bound("UV", "UV", V2, "i.uv", 2),
            color("ColorA", "Color A", V3, [0.2, 0.2, 0.2, 1.0]),
            color("ColorB", "Color B", V3, [0.7, 0.7, 0.7, 1.0]),
            value("Frequency", V2, ONE),
        ],
        outputs: &[out("Out", V3, "sg_checkerboard({UV}, {ColorA}, {ColorB}, {Frequency})")],
        options: &[],
        helpers: &["sg_checkerboard"],
    },
    // --- Texture -----------------------------------------------------------
    NodeDef {
        kind: "SampleTexture2D",
        name: "Sample Texture 2D",
        category: C::Texture,
        description: "A texture at UV: the Texture2D property wired into Texture (up to 4 per graph), else the object's texture (ShaderMaterial texture).",
        inputs: &[
            PortDef { id: "Texture", label: "Texture", ty: PortType::Texture, default: PortDefault::None, color: false, vertex: false },
            bound("UV", "UV", V2, "i.uv", 2),
        ],
        outputs: &[
            code("RGBA", V4, sample_code),
            out("R", F, "{@RGBA}.x"),
            out("G", F, "{@RGBA}.y"),
            out("B", F, "{@RGBA}.z"),
            out("A", F, "{@RGBA}.w"),
        ],
        options: &[],
        // (Its sampler, one per texture slot and stage, is written by codegen.)
        helpers: &[],
    },
    // --- Artistic ----------------------------------------------------------
    NodeDef {
        kind: "FresnelEffect",
        name: "Fresnel Effect",
        category: C::Artistic,
        description: "0 where the surface faces the camera, 1 at the silhouette (rims, holograms). Higher Power = thinner.",
        inputs: &[
            bound("Normal", "Normal", V3, "i.normal_world", 3),
            bound("ViewDir", "View Dir", V3, "i.view_direction", 3),
            value("Power", F, v1(1.0)),
        ],
        outputs: &[out("Out", F, "pow(1.0 - saturate(dot(normalize({Normal}), normalize({ViewDir}))), {Power})")],
        options: &[],
        helpers: &[],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_unique_and_findable() {
        let mut seen = std::collections::HashSet::new();
        for d in NODES.iter().chain([&OUTPUT]) {
            assert!(seen.insert(norm(d.kind)), "duplicate kind {}", d.kind);
            assert_eq!(find(d.name).map(|f| f.kind), Some(d.kind));
            assert_eq!(find(&d.kind.to_lowercase()).map(|f| f.kind), Some(d.kind));
            // Port ids are WGSL-safe words without underscores (variables are `v_<node>_<port>`).
            for id in d.inputs.iter().map(|p| p.id).chain(d.outputs.iter().map(|o| o.id)) {
                assert!(id.chars().all(|c| c.is_ascii_alphanumeric()), "{}: port {id}", d.kind);
            }
        }
        assert!(NODES.len() >= 40, "{} nodes", NODES.len());
        assert_eq!(find("fresnel effect").map(|d| d.kind), Some("FresnelEffect"));
        assert!(find("nope").is_none());
    }

    #[test]
    fn swizzle_masks() {
        assert_eq!(swizzle_mask("rgb").unwrap(), "xyz");
        assert_eq!(swizzle_mask(" wx ").unwrap(), "wx");
        assert!(swizzle_mask("xyzwx").is_err() && swizzle_mask("q").is_err() && swizzle_mask("").is_err());
    }
}
