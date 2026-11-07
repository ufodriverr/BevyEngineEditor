//! Full-screen effects: [`PostProcessShader`] on a camera runs a WGSL fragment
//! shader from the assets folder over what the camera rendered (Unity's
//! full-screen pass / custom post-process). Shaders import the
//! `editor::post_process` prelude (`post_process.wgsl`) for the screen and
//! the effect's data; their header documents `params` like an object
//! shader's, and the Inspector shows those rows by name (see SHADERS.md).
//!
//! How it works: [`sync_post_process`] keeps two render components on the
//! camera, the shader handle and the uniform data (with the time and the
//! view size), and Bevy extracts them. In the render world one pipeline is
//! queued per (shader, target format) and the pass runs in the 2D and 3D
//! render schedules' post-process set, before tonemapping, ping-ponging the
//! view's main textures like Bevy's `FullscreenMaterial`. The pipeline cache
//! recompiles it when the file changes (hot reload).

use bevy::asset::AssetId;
use bevy::core_pipeline::tonemapping::tonemapping;
use bevy::core_pipeline::{Core2d, Core2dSystems, Core3d, Core3dSystems, FullscreenShader};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::extract_component::{
    ComponentUniforms, DynamicUniformIndex, ExtractComponent, ExtractComponentPlugin, UniformComponentPlugin,
};
use bevy::render::render_resource::binding_types::{sampler, texture_2d, uniform_buffer};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, CachedRenderPipelineId,
    ColorTargetState, ColorWrites, FragmentState, Operations, PipelineCache, RenderPassColorAttachment,
    RenderPassDescriptor, RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages,
    ShaderType, TextureFormat, TextureSampleType, TextureView, TextureViewId, VertexState,
};
use bevy::render::renderer::{RenderContext, RenderDevice, ViewQuery};
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::Shader;
use editor_runtime::ReflectNamedFields;
use editor_runtime::named_fields::{NamedField, NamedFields};

/// A full-screen effect on this camera: `shader` (a WGSL file in the assets
/// folder) reads what the camera rendered and writes the result. The fields
/// reach the shader as `effect.*`; what `params` mean is documented at the
/// top of each shader (shown by name in the Inspector).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone, NamedFields)]
pub struct PostProcessShader {
    /// WGSL file relative to the assets folder, e.g. "shaders/post/vignette.wgsl".
    /// Empty = no effect.
    #[reflect(@editor_runtime::AssetField::Effect)]
    pub shader: String,
    /// A color for the effect (`effect.color`): vignette edge, tint…
    pub color: Color,
    /// Four free numbers (`effect.params`); 1 = each shader's tuned default.
    pub params: Vec4,
    /// Four more (`effect.extra_params`); 0 by default.
    pub extra_params: Vec4,
    /// How much of the effect shows: 0 = off, 1 = full (`finish()` blends).
    pub intensity: f32,
}

impl Default for PostProcessShader {
    fn default() -> Self {
        Self { shader: String::new(), color: Color::BLACK, params: Vec4::ONE, extra_params: Vec4::ZERO, intensity: 1.0 }
    }
}

impl NamedFields for PostProcessShader {
    fn named_fields(world: &World, entity: Entity) -> Vec<NamedField> {
        let (Some(pp), Some(docs)) = (world.get::<PostProcessShader>(entity), world.get_resource::<crate::docs::ShaderDocs>()) else {
            return Vec::new();
        };
        let fields = docs.get(&pp.shader).map(|i| i.fields.clone()).unwrap_or_default();
        // An object shader's `secondary_color` row has no field here.
        fields.into_iter().filter(|f| f.paths.iter().all(|p| !p.starts_with("secondary_color"))).collect()
    }
}

/// The camera's effect shader (render world), with the path it was loaded from.
#[derive(Component, Clone, ExtractComponent)]
pub struct PostProcessHandle {
    path: String,
    handle: Handle<Shader>,
}

/// GPU layout of the effect's data (`struct PostProcess` in the prelude).
#[derive(Component, Clone, Copy, Debug, Default, ShaderType, ExtractComponent)]
pub struct PostProcessUniform {
    pub color: Vec4,
    pub params: Vec4,
    pub extra_params: Vec4,
    /// The view's size in physical pixels.
    pub resolution: Vec2,
    /// Seconds (the game's clock: stops with Pause).
    pub time: f32,
    pub intensity: f32,
}

/// The `editor::post_process` prelude, kept loaded so shaders can import it.
#[derive(Resource)]
struct PostProcessPrelude(#[allow(dead_code)] Handle<Shader>);

pub(crate) fn build(app: &mut App) {
    bevy::asset::embedded_asset!(app, "post_process.wgsl");
    let prelude = bevy::asset::load_embedded_asset!(app, "post_process.wgsl");
    app.insert_resource(PostProcessPrelude(prelude))
        .register_type::<PostProcessShader>()
        .add_plugins((
            ExtractComponentPlugin::<PostProcessHandle>::default(),
            ExtractComponentPlugin::<PostProcessUniform>::default(),
            UniformComponentPlugin::<PostProcessUniform>::default(),
        ))
        .add_systems(PostUpdate, sync_post_process.in_set(crate::ShaderSystems));
    editor_runtime::SceneAppExt::register_scene_component::<PostProcessShader>(app, "Post-processing");

    let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
    render_app
        .add_systems(RenderStartup, init_pipelines)
        .add_systems(
            Render,
            (
                prepare_pipelines.in_set(RenderSystems::Prepare),
                prepare_bind_groups.in_set(RenderSystems::PrepareBindGroups),
            ),
        )
        .add_systems(Core3d, post_process_pass.in_set(Core3dSystems::PostProcess).before(tonemapping))
        .add_systems(Core2d, post_process_pass.in_set(Core2dSystems::PostProcess).before(tonemapping));
}

/// PostUpdate: the render components of each camera with an effect (the
/// shader handle, reloaded when the path changes, and this frame's data).
pub fn sync_post_process(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
    mut cameras: Query<(Entity, &PostProcessShader, &Camera, Option<&PostProcessHandle>, Option<&mut PostProcessUniform>)>,
    stale: Query<Entity, (With<PostProcessHandle>, Without<PostProcessShader>)>,
) {
    for e in &stale {
        commands.entity(e).remove::<(PostProcessHandle, PostProcessUniform)>();
    }
    for (e, pp, cam, handle, uniform) in &mut cameras {
        let path = pp.shader.trim().replace('\\', "/");
        if path.is_empty() || pp.intensity <= 0.0 {
            if handle.is_some() {
                commands.entity(e).remove::<(PostProcessHandle, PostProcessUniform)>();
            }
            continue;
        }
        if handle.is_none_or(|h| h.path != path) {
            commands.entity(e).insert(PostProcessHandle { handle: asset_server.load(path.clone()), path });
        }
        let data = PostProcessUniform {
            color: pp.color.to_linear().to_vec4(),
            params: pp.params,
            extra_params: pp.extra_params,
            resolution: cam.physical_viewport_size().unwrap_or(UVec2::ONE).as_vec2(),
            time: time.elapsed_secs_wrapped(),
            intensity: pp.intensity.min(1.0),
        };
        match uniform {
            Some(mut u) => *u = data,
            None => {
                commands.entity(e).insert(data);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Render world
// ---------------------------------------------------------------------------

#[derive(Resource)]
struct PostProcessPipelines {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    vertex: VertexState,
    ids: HashMap<(AssetId<Shader>, TextureFormat), CachedRenderPipelineId>,
}

fn init_pipelines(mut commands: Commands, render_device: Res<RenderDevice>, fullscreen: Res<FullscreenShader>) {
    let layout = BindGroupLayoutDescriptor::new(
        "post_process_shader_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<PostProcessUniform>(true),
            ),
        ),
    );
    commands.insert_resource(PostProcessPipelines {
        layout,
        sampler: render_device.create_sampler(&SamplerDescriptor::default()),
        vertex: fullscreen.to_vertex_state(),
        ids: HashMap::default(),
    });
}

#[derive(Component)]
struct PostProcessPipelineId(CachedRenderPipelineId);

fn prepare_pipelines(
    mut commands: Commands,
    pipeline_cache: Res<PipelineCache>,
    mut pipelines: ResMut<PostProcessPipelines>,
    views: Query<(Entity, &ExtractedView, Option<&PostProcessHandle>)>,
) {
    let pipelines = &mut *pipelines;
    for (entity, view, effect) in &views {
        let Some(effect) = effect else {
            commands.entity(entity).remove::<PostProcessPipelineId>();
            continue;
        };
        let key = (effect.handle.id(), view.target_format);
        let id = *pipelines.ids.entry(key).or_insert_with(|| {
            pipeline_cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some(format!("post_process_shader {}", effect.path).into()),
                layout: vec![pipelines.layout.clone()],
                vertex: pipelines.vertex.clone(),
                fragment: Some(FragmentState {
                    shader: effect.handle.clone(),
                    targets: vec![Some(ColorTargetState { format: view.target_format, blend: None, write_mask: ColorWrites::ALL })],
                    ..default()
                }),
                ..default()
            })
        });
        commands.entity(entity).insert(PostProcessPipelineId(id));
    }
}

/// The bind groups for both of the view's main textures (the pass reads one
/// and writes the other).
#[derive(Component)]
struct PostProcessBindGroups {
    a: (TextureViewId, BindGroup),
    b: (TextureViewId, BindGroup),
}

fn prepare_bind_groups(
    mut commands: Commands,
    mut views: Query<(Entity, &ViewTarget, Option<&mut PostProcessBindGroups>, Has<PostProcessHandle>)>,
    pipelines: Option<Res<PostProcessPipelines>>,
    pipeline_cache: Res<PipelineCache>,
    uniforms: Res<ComponentUniforms<PostProcessUniform>>,
    render_device: Res<RenderDevice>,
) {
    let Some(pipelines) = pipelines else { return };
    let Some(binding) = uniforms.uniforms().binding() else { return };
    for (entity, target, groups, has_effect) in &mut views {
        if !has_effect {
            if groups.is_some() {
                commands.entity(entity).remove::<PostProcessBindGroups>();
            }
            continue;
        }
        let create = |texture: &TextureView| {
            (
                texture.id(),
                render_device.create_bind_group(
                    "post_process_shader_bind_group",
                    &pipeline_cache.get_bind_group_layout(&pipelines.layout),
                    &BindGroupEntries::sequential((texture, &pipelines.sampler, binding.clone())),
                ),
            )
        };
        let (main, other) = (target.main_texture_view(), target.main_texture_other_view());
        match groups {
            Some(mut g) => {
                if g.a.0 != main.id() {
                    g.a = create(main);
                }
                if g.b.0 != other.id() {
                    g.b = create(other);
                }
            }
            None => {
                commands.entity(entity).insert(PostProcessBindGroups { a: create(main), b: create(other) });
            }
        }
    }
}

/// The full-screen pass (in the 2D and 3D render schedules, before tonemapping).
fn post_process_pass(
    view: ViewQuery<(&ViewTarget, &DynamicUniformIndex<PostProcessUniform>, &PostProcessBindGroups, &PostProcessPipelineId)>,
    pipeline_cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (target, index, groups, pipeline_id) = view.into_inner();
    // Not compiled yet, or the shader has an error: the frame shows unchanged.
    let Some(pipeline) = pipeline_cache.get_render_pipeline(pipeline_id.0) else { return };
    let post = target.post_process_write();
    let (_, bind_group) = if groups.a.0 == post.source.id() { &groups.a } else { &groups.b };
    let pass = RenderPassDescriptor {
        label: Some("post_process_shader_pass"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: post.destination,
            depth_slice: None,
            resolve_target: None,
            ops: Operations::default(),
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    };
    let mut render_pass = ctx.command_encoder().begin_render_pass(&pass);
    render_pass.set_pipeline(pipeline);
    render_pass.set_bind_group(0, bind_group, &[index.index()]);
    render_pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uniform_matches_the_prelude_struct() {
        // color, params, extra_params (3 x 16) + resolution (8) + time + intensity (4 + 4).
        assert_eq!(PostProcessUniform::min_size().get(), 64);
        let prelude = include_str!("post_process.wgsl");
        let i = prelude.find("struct PostProcess {").expect("struct in the prelude");
        let body = &prelude[i..prelude[i..].find('}').unwrap() + i];
        let fields: Vec<&str> = body.lines().filter_map(|l| l.trim().split(':').next()).filter(|f| !f.is_empty() && !f.starts_with("//") && !f.starts_with("struct")).collect();
        assert_eq!(fields, vec!["color", "params", "extra_params", "resolution", "time", "intensity"]);
    }
}
