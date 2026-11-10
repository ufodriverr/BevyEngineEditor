//! Copy to src/main.rs in a scratch Cargo package with ufbx = "=0.11.5".
use std::error::Error;
use ufbx::{GeometryTransformHandling, InheritModeHandling, LoadOpts, SpaceConversion};

fn main() -> Result<(), Box<dyn Error>> {
    for path in std::env::args_os().skip(1) {
        let input = std::fs::read(&path)?;
        let options = LoadOpts {
            target_axes: ufbx::axes_right_handed_y_up(),
            target_unit_meters: 1.0,
            space_conversion: SpaceConversion::AdjustTransforms,
            geometry_transform_handling: GeometryTransformHandling::HelperNodes,
            inherit_mode_handling: InheritModeHandling::HelperNodes,
            load_external_files: false,
            ..Default::default()
        };
        let scene = ufbx::load_memory(&input, options).map_err(|error| format!("{error:?}"))?;
        println!(
            "{:?}: version={} ascii={} units={} fps={} warnings={}",
            std::path::Path::new(&path).file_name().unwrap_or_default(),
            scene.metadata.version,
            scene.metadata.ascii,
            scene.settings.unit_meters,
            scene.settings.frames_per_second,
            scene.metadata.warnings.len()
        );
        for node in &scene.nodes {
            if node.is_root {
                continue;
            }
            println!("  node {} bone={}", node.element.name, node.bone.is_some());
            if let Some(mesh) = &node.mesh {
                let mut min = [f64::INFINITY; 3];
                let mut max = [f64::NEG_INFINITY; 3];
                for vertex in &mesh.vertices {
                    let v = ufbx::transform_position(&node.geometry_to_world, *vertex);
                    for (axis, value) in [v.x, v.y, v.z].into_iter().enumerate() {
                        min[axis] = min[axis].min(value);
                        max[axis] = max[axis].max(value);
                    }
                }
                let mut scratch = vec![0; mesh.max_face_triangles * 3];
                let triangles: u32 = mesh
                    .faces
                    .iter()
                    .map(|face| ufbx::triangulate_face(&mut scratch, mesh, *face))
                    .sum();
                println!(
                    "    control_points={} corners={} faces={} triangles={} material_slots={} world_size={:.4?}",
                    mesh.num_vertices,
                    mesh.num_indices,
                    mesh.num_faces,
                    triangles,
                    node.materials.len(),
                    std::array::from_fn::<_, 3, _>(|i| max[i] - min[i])
                );
                for skin in &mesh.skin_deformers {
                    println!(
                        "    skin joints={} max_influences={}",
                        skin.clusters.len(),
                        skin.max_weights_per_vertex
                    );
                }
                for blend in &mesh.blend_deformers {
                    for channel in &blend.channels {
                        println!("    morph {}", channel.element.name);
                    }
                }
            }
        }
        for take in &scene.anim_stacks {
            let baked = ufbx::bake_anim(&scene, &take.anim, Default::default())
                .map_err(|error| format!("{error:?}"))?;
            println!(
                "  take {} range={:.4}..{:.4} baked_nodes={} animated_elements={}",
                take.element.name,
                take.time_begin,
                take.time_end,
                baked.nodes.len(),
                baked.elements.len()
            );
        }
    }
    Ok(())
}
