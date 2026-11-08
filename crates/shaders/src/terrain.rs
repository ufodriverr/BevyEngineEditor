//! The terrain's splat material: `terrain.wgsl` blends a [`Terrain`]'s four
//! texture layers by the weights in its splat map (one texel per grid
//! point, kept by `editor_runtime::terrain::TerrainStore`), with Bevy's PBR
//! lighting. One material per terrain, updated in place when the component
//! changes; its chunks share it.

use std::collections::{HashMap, HashSet};

use bevy::asset::embedded_asset;
use bevy::pbr::{Material, MaterialPlugin};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use editor_runtime::terrain::{Terrain, TerrainChange, TerrainChunk, TerrainEdited, TerrainStore, data_key};

use crate::ShaderSystems;

/// Where the embedded shader is.
const SHADER_PATH: &str = "embedded://editor_shaders/terrain.wgsl";

/// GPU layout of `struct TerrainMaterial` in `terrain.wgsl`.
#[derive(Clone, Copy, Debug, Default, ShaderType)]
pub struct TerrainUniform {
    /// x = width, y = length (meters), z = grid points per side, w = number of layers.
    pub size: Vec4,
    /// Per layer: xy = tile size, zw = tile offset (meters).
    pub tiling: [Vec4; 4],
    /// Per layer: x = metallic, y = smoothness, z = has a texture (0 / 1), w = has a normal map (0 / 1).
    pub surface: [Vec4; 4],
}

/// The material of a terrain's chunks.
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
pub struct TerrainMaterial {
    #[uniform(100)]
    pub uniform: TerrainUniform,
    #[texture(101)]
    #[sampler(102)]
    pub splat_map: Option<Handle<Image>>,
    #[texture(103)]
    #[sampler(104)]
    pub albedo_0: Option<Handle<Image>>,
    #[texture(105)]
    pub albedo_1: Option<Handle<Image>>,
    #[texture(106)]
    pub albedo_2: Option<Handle<Image>>,
    #[texture(107)]
    pub albedo_3: Option<Handle<Image>>,
    #[texture(108)]
    pub normal_0: Option<Handle<Image>>,
    #[texture(109)]
    pub normal_1: Option<Handle<Image>>,
    #[texture(110)]
    pub normal_2: Option<Handle<Image>>,
    #[texture(111)]
    pub normal_3: Option<Handle<Image>>,
}

impl Material for TerrainMaterial {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(SHADER_PATH.into())
    }
}

/// Runtime, on a terrain: its chunks' material.
#[derive(Component, Clone, Debug)]
pub struct TerrainMaterialHandle(pub Handle<TerrainMaterial>);

/// The uniform for a terrain (`resolution`: its data's grid points per side).
pub fn terrain_uniform(t: &Terrain, resolution: u32) -> TerrainUniform {
    let layers = &t.layers[..t.layers.len().min(4)];
    let mut u = TerrainUniform {
        size: Vec4::new(t.size.x, t.size.y, resolution.max(2) as f32, layers.len() as f32),
        ..default()
    };
    for (i, l) in layers.iter().enumerate() {
        u.tiling[i] = Vec4::new(l.tile_size.x, l.tile_size.y, l.tile_offset.x, l.tile_offset.y);
        let flag = |path: &str| if path.trim().is_empty() { 0.0 } else { 1.0 };
        u.surface[i] = Vec4::new(l.metallic.clamp(0.0, 1.0), l.smoothness.clamp(0.0, 1.0), flag(&l.texture), flag(&l.normal_map));
    }
    u
}

fn build_material(t: &Terrain, store: &TerrainStore, server: &AssetServer) -> TerrainMaterial {
    let resolution = store.get(&t.data).map_or(2, |d| d.resolution());
    let image = |i: usize, normal: bool| -> Option<Handle<Image>> {
        let layer = t.layers.get(i)?;
        let path = if normal { &layer.normal_map } else { &layer.texture };
        let path = path.trim().replace('\\', "/");
        (!path.is_empty()).then(|| server.load(path))
    };
    TerrainMaterial {
        uniform: terrain_uniform(t, resolution),
        splat_map: store.splat_map(&t.data),
        albedo_0: image(0, false),
        albedo_1: image(1, false),
        albedo_2: image(2, false),
        albedo_3: image(3, false),
        normal_0: image(0, true),
        normal_1: image(1, true),
        normal_2: image(2, true),
        normal_3: image(3, true),
    }
}

/// A terrain added or changed (or its data replaced, maybe at another
/// resolution): its material is made or updated; new chunks get it.
#[allow(clippy::type_complexity)]
fn sync_terrain_materials(
    mut commands: Commands,
    server: Res<AssetServer>,
    store: Res<TerrainStore>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
    mut edits: MessageReader<TerrainEdited>,
    changed: Query<Entity, Or<(Changed<Terrain>, Without<TerrainMaterialHandle>)>>,
    terrains: Query<(Entity, &Terrain, Option<&TerrainMaterialHandle>)>,
    new_chunks: Query<(Entity, &TerrainChunk), Added<TerrainChunk>>,
    all_chunks: Query<(Entity, &TerrainChunk)>,
) {
    let replaced: HashSet<String> =
        edits.read().filter(|m| m.change == TerrainChange::All).map(|m| data_key(&m.data)).collect();
    let mut todo: Vec<Entity> = changed.iter().collect();
    if !replaced.is_empty() {
        todo.extend(terrains.iter().filter(|(_, t, _)| replaced.contains(&data_key(&t.data))).map(|(e, _, _)| e));
    }
    let mut made: HashMap<Entity, Handle<TerrainMaterial>> = HashMap::new();
    for e in todo {
        if made.contains_key(&e) {
            continue;
        }
        let Ok((e, t, handle)) = terrains.get(e) else { continue };
        let material = build_material(t, &store, &server);
        if let Some(h) = handle
            && let Some(mut m) = materials.get_mut(&h.0)
        {
            *m = material;
            made.insert(e, h.0.clone());
            continue;
        }
        let h = materials.add(material);
        commands.entity(e).insert(TerrainMaterialHandle(h.clone()));
        // Chunks built before the terrain had a material.
        for (c, chunk) in &all_chunks {
            if chunk.terrain == e {
                commands.entity(c).try_insert(MeshMaterial3d(h.clone()));
            }
        }
        made.insert(e, h);
    }
    for (c, chunk) in &new_chunks {
        let handle = made.get(&chunk.terrain).cloned().or_else(|| terrains.get(chunk.terrain).ok().and_then(|(_, _, h)| h.map(|h| h.0.clone())));
        if let Some(h) = handle {
            commands.entity(c).try_insert(MeshMaterial3d(h));
        }
    }
}

pub(crate) fn build(app: &mut App) {
    embedded_asset!(app, "terrain.wgsl");
    app.add_plugins(MaterialPlugin::<TerrainMaterial>::default())
        .add_systems(PostUpdate, sync_terrain_materials.in_set(ShaderSystems));
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_runtime::terrain::TerrainLayer;

    #[test]
    fn the_uniform_describes_the_layers() {
        let t = Terrain {
            size: Vec2::new(100.0, 50.0),
            layers: vec![
                TerrainLayer { tile_size: Vec2::splat(4.0), smoothness: 0.3, ..TerrainLayer::with_texture("textures/grass.png") },
                TerrainLayer { normal_map: "textures/rock_n.png".into(), metallic: 2.0, ..default() },
            ],
            ..default()
        };
        let u = terrain_uniform(&t, 257);
        assert_eq!(u.size, Vec4::new(100.0, 50.0, 257.0, 2.0));
        assert_eq!(u.tiling[0], Vec4::new(4.0, 4.0, 0.0, 0.0));
        assert_eq!(u.surface[0], Vec4::new(0.0, 0.3, 1.0, 0.0));
        assert_eq!(u.surface[1], Vec4::new(1.0, 0.0, 0.0, 1.0));
        assert_eq!(u.surface[2], Vec4::ZERO);
    }
}
