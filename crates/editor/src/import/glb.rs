//! A small glTF 2.0 binary (GLB) writer for one mesh: positions, normals,
//! UVs, vertex colours and indices. The importer uses it for meshes a game
//! built in code, which have no file to point at.

use bevy::mesh::{Indices, Mesh, PrimitiveTopology, VertexAttributeValues};
use serde_json::{Value, json};

const FLOAT: u32 = 5126;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_INT: u32 = 5125;
const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;

#[derive(Default)]
struct Builder {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Builder {
    fn view(&mut self, bytes: &[u8], target: u32) -> usize {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let offset = self.bin.len();
        self.bin.extend_from_slice(bytes);
        self.views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": bytes.len(), "target": target }));
        self.views.len() - 1
    }

    /// An accessor over `N`-float vectors (`kind` VEC2 / VEC3 / VEC4); with bounds for positions.
    fn floats<const N: usize>(&mut self, data: &[[f32; N]], kind: &str, bounds: bool) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|v| v.iter().flat_map(|f| f.to_le_bytes())).collect();
        let view = self.view(&bytes, ARRAY_BUFFER);
        let mut accessor = json!({ "bufferView": view, "componentType": FLOAT, "count": data.len(), "type": kind });
        if bounds && !data.is_empty() {
            let (mut min, mut max) = ([f32::MAX; N], [f32::MIN; N]);
            for v in data {
                for i in 0..N {
                    min[i] = min[i].min(v[i]);
                    max[i] = max[i].max(v[i]);
                }
            }
            accessor["min"] = json!(min.to_vec());
            accessor["max"] = json!(max.to_vec());
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    fn indices(&mut self, indices: &Indices) -> usize {
        let (bytes, kind, count): (Vec<u8>, u32, usize) = match indices {
            Indices::U16(v) => (v.iter().flat_map(|i| i.to_le_bytes()).collect(), UNSIGNED_SHORT, v.len()),
            Indices::U32(v) => (v.iter().flat_map(|i| i.to_le_bytes()).collect(), UNSIGNED_INT, v.len()),
        };
        let view = self.view(&bytes, ELEMENT_ARRAY_BUFFER);
        self.accessors.push(json!({ "bufferView": view, "componentType": kind, "count": count, "type": "SCALAR" }));
        self.accessors.len() - 1
    }
}

/// The mesh as a GLB file with one mesh, one primitive and one node. Load
/// its geometry with the label `#Mesh0/Primitive0`.
pub fn mesh_to_glb(mesh: &Mesh) -> Result<Vec<u8>, String> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return Err(format!("{:?} meshes are not supported (only triangle lists)", mesh.primitive_topology()));
    }
    let Some(VertexAttributeValues::Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else {
        return Err("the mesh has no positions on the CPU (its data may live only on the GPU)".into());
    };
    let mut b = Builder::default();
    let mut attributes = serde_json::Map::new();
    attributes.insert("POSITION".into(), json!(b.floats(positions, "VEC3", true)));
    if let Some(VertexAttributeValues::Float32x3(n)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
        attributes.insert("NORMAL".into(), json!(b.floats(n, "VEC3", false)));
    }
    if let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        attributes.insert("TEXCOORD_0".into(), json!(b.floats(uv, "VEC2", false)));
    }
    if let Some(VertexAttributeValues::Float32x4(c)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR) {
        attributes.insert("COLOR_0".into(), json!(b.floats(c, "VEC4", false)));
    }
    let mut primitive = json!({ "attributes": attributes, "mode": 4 });
    if let Some(indices) = mesh.indices() {
        primitive["indices"] = json!(b.indices(indices));
    }
    while b.bin.len() % 4 != 0 {
        b.bin.push(0);
    }
    let doc = json!({
        "asset": { "version": "2.0", "generator": "BevyEngineEditor importer" },
        "buffers": [{ "byteLength": b.bin.len() }],
        "bufferViews": b.views,
        "accessors": b.accessors,
        "meshes": [{ "primitives": [primitive] }],
        "nodes": [{ "mesh": 0 }],
        "scenes": [{ "nodes": [0] }],
        "scene": 0,
    });
    let mut json_bytes = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total = 12 + 8 + json_bytes.len() + 8 + b.bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(b.bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&b.bin);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::math::primitives::Cuboid;

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn a_cube_becomes_a_valid_glb() {
        let mesh = Mesh::from(Cuboid::new(2.0, 1.0, 1.0));
        let glb = mesh_to_glb(&mesh).unwrap();
        assert_eq!(&glb[0..4], b"glTF");
        assert_eq!(u32_at(&glb, 4), 2);
        assert_eq!(u32_at(&glb, 8) as usize, glb.len());
        let json_len = u32_at(&glb, 12) as usize;
        assert_eq!(&glb[16..20], b"JSON");
        let doc: Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
        let bin_len = u32_at(&glb, 20 + json_len) as usize;
        assert_eq!(&glb[24 + json_len..28 + json_len], b"BIN\0");
        assert_eq!(doc["buffers"][0]["byteLength"].as_u64().unwrap() as usize, bin_len);
        let prim = &doc["meshes"][0]["primitives"][0];
        let pos = &doc["accessors"][prim["attributes"]["POSITION"].as_u64().unwrap() as usize];
        assert_eq!(pos["count"], 24);
        assert_eq!(pos["min"], json!([-1.0, -0.5, -0.5]));
        assert_eq!(pos["max"], json!([1.0, 0.5, 0.5]));
        assert!(prim["attributes"]["NORMAL"].is_u64() && prim["attributes"]["TEXCOORD_0"].is_u64());
        assert_eq!(doc["accessors"][prim["indices"].as_u64().unwrap() as usize]["count"], 36);
        // Every view fits in the buffer and starts 4-byte aligned.
        for v in doc["bufferViews"].as_array().unwrap() {
            let (o, l) = (v["byteOffset"].as_u64().unwrap() as usize, v["byteLength"].as_u64().unwrap() as usize);
            assert!(o % 4 == 0 && o + l <= bin_len);
        }
    }
}
