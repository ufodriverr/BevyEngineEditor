//! Shader properties from the comment header of a WGSL file.
//!
//! The sample shaders document their inputs like this:
//!
//! ```text
//! //   secondary_color  color of the glowing burn edge, e.g. orange (1.0, 0.45, 0.05)
//! //   params.x  speed           (default 1 = one dissolve + re-form every ~6 s)
//! //   extra_params.xy  flow direction (default 0,0 = diagonal)
//! ```
//!
//! Each such line becomes a named property in the Inspector ("speed" edits
//! `params.x`). Recognised slots: `color`, `secondary_color`, `params.<xyzw>`,
//! `extra_params.<xyzw>` and `property_block[0..15].<xyzw>` (several letters =
//! several numbers in one row), and the textures `texture`, `texture_2`,
//! `texture_3`, `texture_4`.

use std::collections::HashMap;

use bevy::prelude::*;
use bevy::shader::Shader;
use editor_runtime::named_fields::{NamedField, NamedFields};

use crate::ShaderMaterial;

const MAX_LABEL: usize = 32;

/// Parse the documented properties of a shader source.
pub fn parse(source: &str) -> Vec<NamedField> {
    let mut out: Vec<NamedField> = Vec::new();
    for line in source.lines() {
        let Some(text) = line.trim_start().strip_prefix("//") else { continue };
        let text = text.trim_start();
        let Some((slot, rest)) = text.split_once(char::is_whitespace) else { continue };
        let description = rest.trim();
        let Some(paths) = slot_paths(slot) else { continue };
        if description.is_empty() || description.starts_with('=') || out.iter().any(|f| f.paths == paths) {
            continue;
        }
        out.push(NamedField { label: label_of(description, slot), paths, hint: format!("{description}  ({slot})") });
    }
    out
}

fn slot_paths(slot: &str) -> Option<Vec<String>> {
    if matches!(slot, "color" | "secondary_color" | "texture" | "texture_2" | "texture_3" | "texture_4") {
        return Some(vec![slot.to_string()]);
    }
    let (field, comps) = slot.split_once('.')?;
    let block_entry = field
        .strip_prefix("property_block[")
        .and_then(|rest| rest.strip_suffix(']'))
        .and_then(|n| n.parse::<usize>().ok())
        .is_some_and(|n| n < crate::PROPERTY_BLOCK_LEN);
    if (field != "params" && field != "extra_params" && !block_entry) || comps.is_empty() || comps.len() > 4 {
        return None;
    }
    if !comps.chars().all(|c| matches!(c, 'x' | 'y' | 'z' | 'w')) {
        return None;
    }
    Some(comps.chars().map(|c| format!("{field}.{c}")).collect())
}

/// A short label: the description up to the first `(`, `,`, `;` or " e.g.".
fn label_of(description: &str, slot: &str) -> String {
    let mut end = description.len();
    for stop in ["(", ",", ";", " e.g."] {
        if let Some(i) = description.find(stop) {
            end = end.min(i);
        }
    }
    let mut label = description[..end].trim().to_string();
    if label.chars().count() > MAX_LABEL {
        let cut: String = label.chars().take(MAX_LABEL).collect();
        label = match cut.rfind(' ') {
            Some(i) if i > 8 => format!("{}…", &cut[..i]),
            _ => format!("{cut}…"),
        };
    }
    if label.is_empty() { slot.to_string() } else { label }
}

/// What the editor reads from a shader file's source.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShaderInfo {
    /// The documented properties (named rows in the Inspector).
    pub fields: Vec<NamedField>,
    /// The name of its `@vertex` entry point, if it moves vertices itself.
    pub vertex_entry: Option<String>,
    /// It has a `@fragment` entry point (without one no pipeline can use it).
    pub has_fragment: bool,
    /// A Shader Graph's surface settings: they replace the component's
    /// `transparent` / `unlit` / `double_sided` (Unity: the graph decides).
    pub surface: Option<SurfaceOptions>,
    /// Alpha clipping in the depth prepass and shadows: the asset path of the
    /// shader whose `fragment` entry point discards there. A Shader Graph
    /// with Alpha Clipping has its own (`<graph>#prepass`); a `.wgsl` file
    /// names one in a `// alpha_clip_prepass: shaders/x_clip.wgsl` line.
    pub prepass: Option<String>,
}

/// Surface settings a generated Shader Graph declares in its header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurfaceOptions {
    pub transparent: bool,
    pub unlit: bool,
    pub double_sided: bool,
    /// Pixels are cut by an alpha threshold (shadows and depth too).
    pub alpha_clip: bool,
}

/// The `// shader_graph: transparent unlit two_sided alpha_clip` line of a
/// generated Shader Graph (None for other shaders).
pub fn surface(source: &str) -> Option<SurfaceOptions> {
    let line = source.lines().find_map(|l| l.trim_start().strip_prefix("// shader_graph:"))?;
    let words: Vec<&str> = line.split_whitespace().collect();
    Some(SurfaceOptions {
        transparent: words.contains(&"transparent"),
        unlit: words.contains(&"unlit"),
        double_sided: words.contains(&"two_sided"),
        alpha_clip: words.contains(&"alpha_clip"),
    })
}

/// The `// alpha_clip_prepass: shaders/x_clip.wgsl` line of a hand-written
/// shader: the file its alpha clipping uses in the prepass and shadows.
pub fn prepass_line(source: &str) -> Option<String> {
    let path = source.lines().find_map(|l| l.trim_start().strip_prefix("// alpha_clip_prepass:"))?;
    let path = path.trim().replace('\\', "/");
    (!path.is_empty()).then_some(path)
}

/// The asset path of a Shader Graph's alpha-clip prepass shader (a labeled
/// shader of the graph file, see `graph::ShaderGraphLoader`).
pub fn graph_prepass_path(graph_path: &str) -> String {
    format!("{}#{}", graph_path.trim().replace('\\', "/"), crate::graph::PREPASS_LABEL)
}

/// Per shader asset path (kept up to date on load / hot reload).
#[derive(Resource, Default)]
pub struct ShaderDocs(pub HashMap<String, ShaderInfo>);

impl ShaderDocs {
    /// The info for a `ShaderMaterial::shader` path.
    pub fn get(&self, path: &str) -> Option<&ShaderInfo> {
        self.0.get(&path.trim().replace('\\', "/"))
    }
}

/// The name of the `@vertex` entry point of a WGSL source (outside `//` comments).
pub fn vertex_entry(source: &str) -> Option<String> {
    entry(source, "@vertex")
}

/// The name of the `@fragment` entry point of a WGSL source (outside `//` comments).
pub fn fragment_entry(source: &str) -> Option<String> {
    entry(source, "@fragment")
}

fn entry(source: &str, attribute: &str) -> Option<String> {
    let code: Vec<&str> = source.lines().map(|l| l.split("//").next().unwrap_or("")).collect();
    let code = code.join("\n");
    let rest = &code[code.find(attribute)? + attribute.len()..];
    let rest = rest.trim_start().strip_prefix("fn")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let name: String = rest.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    (!name.is_empty()).then_some(name)
}

pub fn update_shader_docs(
    mut events: MessageReader<AssetEvent<Shader>>,
    shaders: Res<Assets<Shader>>,
    asset_server: Res<AssetServer>,
    mut docs: ResMut<ShaderDocs>,
) {
    for ev in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id }) = ev else {
            continue;
        };
        let Some(shader) = shaders.get(*id) else { continue };
        let Some(path) = asset_server.get_path(*id) else { continue };
        // (A labeled shader, a graph's alpha-clip prepass, is not what objects name.)
        if path.label().is_some() {
            continue;
        }
        let key = path.path().to_string_lossy().replace('\\', "/");
        let info = match &shader.source {
            bevy::shader::Source::Wgsl(src) => {
                let surface = surface(src);
                ShaderInfo {
                    fields: parse(src),
                    vertex_entry: vertex_entry(src),
                    // An importable module (the prelude) is not drawn with.
                    has_fragment: fragment_entry(src).is_some() || src.contains("#define_import_path"),
                    surface,
                    prepass: match surface {
                        Some(s) => s.alpha_clip.then(|| graph_prepass_path(&key)),
                        None => prepass_line(src),
                    },
                }
            }
            _ => ShaderInfo { has_fragment: true, ..default() },
        };
        // Only a real change marks the resource changed (materials follow it).
        if docs.0.get(&key) != Some(&info) {
            docs.0.insert(key, info);
        }
    }
}

impl NamedFields for ShaderMaterial {
    fn named_fields(world: &World, entity: Entity) -> Vec<NamedField> {
        let (Some(sm), Some(docs)) = (world.get::<ShaderMaterial>(entity), world.get_resource::<ShaderDocs>()) else {
            return Vec::new();
        };
        docs.get(&sm.shader).map(|i| i.fields.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_sample_header_format() {
        let src = "\
// Set on the ShaderMaterial:
//   color            the object's color (x texture, if set), lit normally
//   secondary_color  color of the glowing burn edge, e.g. orange (1.0, 0.45, 0.05)
//   double_sided = true   looks best
//
// Params (1.0 = the tuned default):
//   params.x  speed           (default 1 = one dissolve every ~6 s)
//   params.y  noise scale     (default 1; bigger = smaller holes)
//   extra_params.xy  flow direction (default 0,0 = diagonal)
//   extra_params.x  0 = animate with time; >0 = fixed amount (0.01 .. 1 = fully gone)
#import bevy_pbr::forward_io::VertexOutput
let params.x = 3; // not a comment line
";
        let f = parse(src);
        let rows: Vec<(&str, Vec<&str>)> =
            f.iter().map(|f| (f.label.as_str(), f.paths.iter().map(String::as_str).collect())).collect();
        assert_eq!(
            rows,
            vec![
                ("the object's color", vec!["color"]),
                ("color of the glowing burn edge", vec!["secondary_color"]),
                ("speed", vec!["params.x"]),
                ("noise scale", vec!["params.y"]),
                ("flow direction", vec!["extra_params.x", "extra_params.y"]),
                ("0 = animate with time", vec!["extra_params.x"]),
            ]
        );
        assert!(f[2].hint.contains("default 1") && f[2].hint.ends_with("(params.x)"));
    }

    #[test]
    fn finds_the_vertex_entry_point() {
        assert_eq!(vertex_entry("@vertex\nfn wave(v: Vertex) -> VertexOutput {}"), Some("wave".into()));
        assert_eq!(vertex_entry("@vertex fn vertex(v: Vertex) {}\n@fragment fn fragment() {}"), Some("vertex".into()));
        assert_eq!(vertex_entry("//   @vertex fn vertex(v: Vertex)\n@fragment fn fragment() {}"), None, "in a comment");
        assert_eq!(vertex_entry("@fragment fn fragment() {}"), None);
        assert_eq!(fragment_entry("@fragment\nfn frag(in: VertexOutput) {}"), Some("frag".into()));
        assert_eq!(fragment_entry("// @fragment fn fragment()\nfn helper() {}"), None);
    }

    #[test]
    fn reads_a_shader_graph_surface_line() {
        assert_eq!(surface("// x\n// shader_graph: opaque lit one_sided\n"), Some(SurfaceOptions::default()));
        assert_eq!(
            surface("// shader_graph: transparent unlit two_sided"),
            Some(SurfaceOptions { transparent: true, unlit: true, double_sided: true, alpha_clip: false })
        );
        assert_eq!(surface("// shader_graph: opaque lit one_sided alpha_clip").map(|s| s.alpha_clip), Some(true));
        assert_eq!(surface("@fragment fn fragment() {}"), None);
    }

    #[test]
    fn reads_the_alpha_clip_prepass_line() {
        assert_eq!(prepass_line("// leaves\n// alpha_clip_prepass: shaders\\leaves_clip.wgsl \n@fragment fn f() {}"), Some("shaders/leaves_clip.wgsl".into()));
        assert_eq!(prepass_line("// alpha_clip_prepass:   \n"), None);
        assert_eq!(prepass_line("@fragment fn f() {}"), None);
        assert_eq!(graph_prepass_path("shaders\\a.shadergraph.ron"), "shaders/a.shadergraph.ron#prepass");
    }

    #[test]
    fn textures_and_the_property_block_are_slots_too() {
        let f = parse("//   texture_2  Detail Map (Texture2D property _Detail)\n//   property_block[3].xy  Tiling (Vector2)\n//   property_block[16].x  too far\n//   texture_9  nope");
        let rows: Vec<(&str, Vec<&str>)> = f.iter().map(|f| (f.label.as_str(), f.paths.iter().map(String::as_str).collect())).collect();
        assert_eq!(rows, vec![("Detail Map", vec!["texture_2"]), ("Tiling", vec!["property_block[3].x", "property_block[3].y"])]);
    }

    #[test]
    fn ignores_other_slots_and_long_labels_are_cut() {
        assert!(parse("//   params.q  nope\n//   roughness  0.1\n//   params.xyzwx  too many").is_empty());
        let f = parse("//   params.w  a very long description that keeps going and going");
        assert!(f[0].label.chars().count() <= MAX_LABEL + 1 && f[0].label.ends_with('…'));
    }
}
