//! Unity-style custom shaders for editor scene objects.
//!
//! Add a [`ShaderMaterial`] component to an object (usually one with a
//! `MeshPrimitive` or a `GltfModel`) and point `shader` at a WGSL file in the
//! project's assets folder, e.g. `"shaders/hologram.wgsl"`. Every object can
//! use a different file. Saving the file recompiles the shader immediately
//! (hot reload); compile errors are logged and the object is hidden until the
//! shader compiles again. A path that can't be loaded shows a magenta
//! checkerboard.
//!
//! Shaders import the `editor::shader_material` prelude for the material data
//! (colors, params, texture), `time()` and lighting helpers:
//!
//! ```wgsl
//! #import bevy_pbr::forward_io::VertexOutput
//! #import editor::shader_material::{material, time, base_color, shade}
//!
//! @fragment
//! fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
//!     let pulse = 0.5 + 0.5 * sin(time() * material.params.x);
//!     return shade(in, is_front, base_color(in) * pulse);
//! }
//! ```
//!
//! How it works: [`CustomShaderMaterial`] is a regular Bevy [`Material`]; its
//! `bind_group_data` key carries the entity's `Handle<Shader>`, and
//! [`Material::specialize`] swaps that handle into the main-pass fragment
//! stage. Bevy's pipeline cache therefore builds one pipeline per shader file
//! (plus mesh layout), and recompiles it when the shader asset changes.
//!
//! See `docs/SHADERS.md`.

use std::path::{Path, PathBuf};

use bevy::asset::{LoadState, embedded_asset, load_embedded_asset};
use bevy::light::NotShadowCaster;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{Material, MaterialPipeline, MaterialPipelineKey, MaterialPlugin};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Face, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError,
};
use bevy::shader::{ShaderDefVal, ShaderRef};
use editor_runtime::scene::SceneAppExt;
use editor_runtime::{GltfModel, MaterialSpec, MeshPrimitive, ReflectNamedFields, RuntimeSystems, UsesCustomMaterial};

pub mod docs;
pub mod graph;
pub mod post_process;
pub mod terrain;

pub use post_process::PostProcessShader;

/// The text of a new, commented shader file (used by the editor's "New shader…").
pub const SHADER_TEMPLATE: &str = include_str!("template.wgsl");
/// What "Create effect" writes: a full-screen effect for a camera.
pub const POST_PROCESS_TEMPLATE: &str = include_str!("post_template.wgsl");

// ---------------------------------------------------------------------------
// Authoring component
// ---------------------------------------------------------------------------

/// Render the object with a custom WGSL shader from the assets folder.
///
/// The fields are handed to the shader as `material.*` (see `docs/SHADERS.md`);
/// what `params` / `extra_params` mean is up to each shader and is documented at
/// the top of its file.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone, NamedFields)]
#[require(UsesCustomMaterial)]
pub struct ShaderMaterial {
    /// WGSL file relative to the assets folder, e.g. "shaders/hologram.wgsl".
    /// Empty = built-in lit `color` x `texture` shader.
    #[reflect(@editor_runtime::AssetField::Shader)]
    pub shader: String,
    /// Main color (`material.color`).
    pub color: Color,
    /// Secondary color (`material.secondary_color`): gradient end, rim, shadow tint…
    pub secondary_color: Color,
    /// Four free numbers (`material.params.x/y/z/w`); meaning depends on the shader.
    pub params: Vec4,
    /// Four more free numbers (`material.extra_params.x/y/z/w`).
    pub extra_params: Vec4,
    /// Optional texture, e.g. "textures/brick.png" (`base_color()` / `sample_texture()`). Empty = none.
    #[reflect(@editor_runtime::AssetField::Image)]
    pub texture: String,
    /// 0 = mirror, 1 = fully rough. Used by `shade()`.
    pub roughness: f32,
    /// 0 = dielectric, 1 = metal. Used by `shade()`.
    pub metallic: f32,
    /// Skip lighting in `shade()` (shaders doing their own lighting ignore it).
    pub unlit: bool,
    /// Alpha blending: the shader's output alpha makes the object see-through.
    pub transparent: bool,
    /// Render back faces too (planes, leaves, inside of spheres).
    pub double_sided: bool,
    /// Whether the object casts shadows.
    pub cast_shadows: bool,
}

impl Default for ShaderMaterial {
    fn default() -> Self {
        Self {
            shader: String::new(),
            color: Color::srgb(0.8, 0.8, 0.8),
            secondary_color: Color::srgb(0.1, 0.4, 1.0),
            params: Vec4::ONE,
            extra_params: Vec4::ZERO,
            texture: String::new(),
            roughness: 0.5,
            metallic: 0.0,
            unlit: false,
            transparent: false,
            double_sided: false,
            cast_shadows: true,
        }
    }
}

impl ShaderMaterial {
    pub fn with_shader(path: impl Into<String>) -> Self {
        Self { shader: path.into(), ..default() }
    }
}

// ---------------------------------------------------------------------------
// The Bevy material
// ---------------------------------------------------------------------------

/// GPU layout of the material data (`struct ShaderMaterial` in the WGSL prelude).
#[derive(Clone, Copy, Debug, Default, ShaderType)]
pub struct ShaderMaterialUniform {
    pub color: Vec4,
    pub secondary_color: Vec4,
    pub params: Vec4,
    pub extra_params: Vec4,
    pub roughness: f32,
    pub metallic: f32,
    pub flags: u32,
}

pub const FLAG_UNLIT: u32 = 1;
pub const FLAG_HAS_TEXTURE: u32 = 2;
pub const FLAG_DOUBLE_SIDED: u32 = 4;
pub const FLAG_TRANSPARENT: u32 = 8;

/// Runtime material built from a [`ShaderMaterial`] (one asset per entity).
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
#[bind_group_data(ShaderMaterialKey)]
pub struct CustomShaderMaterial {
    #[uniform(100)]
    pub uniform: ShaderMaterialUniform,
    #[texture(101)]
    #[sampler(102)]
    pub texture: Option<Handle<Image>>,
    /// The fragment shader. Part of the pipeline key, so each file gets its own pipeline.
    pub shader: Handle<Shader>,
    /// The file's `@vertex` entry point, if it moves vertices (main pass only).
    pub vertex_entry: Option<String>,
    pub alpha_mode: AlphaMode,
    pub double_sided: bool,
}

/// Pipeline key data: everything in the material that changes the pipeline.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ShaderMaterialKey {
    pub shader: Handle<Shader>,
    pub vertex_entry: Option<String>,
    pub double_sided: bool,
}

impl From<&CustomShaderMaterial> for ShaderMaterialKey {
    fn from(m: &CustomShaderMaterial) -> Self {
        Self { shader: m.shader.clone(), vertex_entry: m.vertex_entry.clone(), double_sided: m.double_sided }
    }
}

impl Material for CustomShaderMaterial {
    fn fragment_shader() -> ShaderRef {
        // The real shader is chosen per material in `specialize`.
        ShaderRef::Default
    }

    fn alpha_mode(&self) -> AlphaMode {
        self.alpha_mode
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = if key.bind_group_data.double_sided { None } else { Some(Face::Back) };
        // `specialize` is also called for the depth prepass / shadow pipelines;
        // those keep Bevy's default prepass shader (the custom shader is
        // written for the main forward pass and its VertexOutput).
        let prepass = ShaderDefVal::from("PREPASS_PIPELINE");
        let is_prepass = descriptor.vertex.shader_defs.contains(&prepass);
        if !is_prepass && let Some(fragment) = descriptor.fragment.as_mut() {
            fragment.shader = key.bind_group_data.shader.clone();
        }
        // A file with a `@vertex` entry point moves its vertices in the main
        // pass; shadows keep the mesh's own shape (the prepass has its own I/O).
        if !is_prepass && let Some(entry) = &key.bind_group_data.vertex_entry {
            descriptor.vertex.shader = key.bind_group_data.shader.clone();
            descriptor.vertex.entry_point = Some(entry.clone().into());
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Plugin
// ---------------------------------------------------------------------------

/// Built-in shaders (kept loaded for the whole app).
#[derive(Resource, Clone)]
pub struct BuiltinShaders {
    /// `editor::shader_material` prelude.
    pub prelude: Handle<Shader>,
    /// Used when `ShaderMaterial::shader` is empty.
    pub default: Handle<Shader>,
    /// Shown when a shader file can't be loaded.
    pub missing: Handle<Shader>,
}

/// Runtime marker: the shader / texture of this entity's material is still loading.
#[derive(Component)]
pub struct PendingShaderAssets;

/// Runtime marker: `NotShadowCaster` was added by this plugin (`cast_shadows: false`).
#[derive(Component)]
pub struct ShaderDisabledShadows;

/// Runtime: on a mesh inside a `GltfModel` with a [`ShaderMaterial`], the
/// model's own material, restored when the `ShaderMaterial` is removed.
#[derive(Component)]
pub struct ReplacedModelMaterial(pub Handle<StandardMaterial>);

/// System set of this plugin (PostUpdate, after the runtime's sync).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ShaderSystems;

pub struct ShadersPlugin;

impl Plugin for ShadersPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "shader_material.wgsl");
        embedded_asset!(app, "default.wgsl");
        embedded_asset!(app, "missing.wgsl");
        let builtin = BuiltinShaders {
            prelude: load_embedded_asset!(app, "shader_material.wgsl"),
            default: load_embedded_asset!(app, "default.wgsl"),
            missing: load_embedded_asset!(app, "missing.wgsl"),
        };

        post_process::build(app);
        // The terrain's splat material (terrain.rs).
        terrain::build(app);
        app.add_plugins(MaterialPlugin::<CustomShaderMaterial>::default())
            // `*.shadergraph.ron` files load as shaders (their generated WGSL).
            .init_asset_loader::<graph::ShaderGraphLoader>()
            .insert_resource(builtin)
            .init_resource::<docs::ShaderDocs>()
            .add_systems(Update, docs::update_shader_docs)
            .register_scene_component::<ShaderMaterial>("Rendering")
            .configure_sets(PostUpdate, ShaderSystems.after(RuntimeSystems::Sync))
            .add_systems(
                PostUpdate,
                (
                    sync_shader_materials,
                    restore_removed_shader_materials,
                    apply_to_model_meshes,
                    check_pending_assets,
                    refresh_vertex_stages.run_if(resource_changed::<docs::ShaderDocs>),
                )
                    .chain()
                    .in_set(ShaderSystems),
            );
    }
}

fn shader_handle(path: &str, asset_server: &AssetServer, builtin: &BuiltinShaders) -> Handle<Shader> {
    let path = path.trim().replace('\\', "/");
    if path.is_empty() { builtin.default.clone() } else { asset_server.load(path) }
}

/// Build the runtime material for a component. `docs` tells whether its shader
/// has a vertex stage (not known yet while the file loads; see
/// `refresh_vertex_stages`).
pub fn build_material(sm: &ShaderMaterial, asset_server: &AssetServer, builtin: &BuiltinShaders, docs: &docs::ShaderDocs) -> CustomShaderMaterial {
    let texture_path = sm.texture.trim().replace('\\', "/");
    let texture = (!texture_path.is_empty()).then(|| asset_server.load(texture_path));
    let surface = surface_switches(sm, docs.get(&sm.shader));
    let mut flags = surface.flags();
    if texture.is_some() {
        flags |= FLAG_HAS_TEXTURE;
    }
    CustomShaderMaterial {
        uniform: ShaderMaterialUniform {
            color: sm.color.to_linear().to_vec4(),
            secondary_color: sm.secondary_color.to_linear().to_vec4(),
            params: sm.params,
            extra_params: sm.extra_params,
            roughness: sm.roughness.clamp(0.0, 1.0),
            metallic: sm.metallic.clamp(0.0, 1.0),
            flags,
        },
        texture,
        // A loaded file without a fragment stage can't be drawn with (see refresh_vertex_stages).
        shader: match docs.get(&sm.shader) {
            Some(info) if !info.has_fragment => builtin.missing.clone(),
            _ => shader_handle(&sm.shader, asset_server, builtin),
        },
        vertex_entry: docs.get(&sm.shader).filter(|i| i.has_fragment).and_then(|i| i.vertex_entry.clone()),
        alpha_mode: surface.alpha_mode(),
        double_sided: surface.double_sided,
    }
}

/// The switches a material follows: a Shader Graph's own (from its
/// generated header, Unity: the graph decides), else the component's.
fn surface_switches(sm: &ShaderMaterial, info: Option<&docs::ShaderInfo>) -> docs::SurfaceOptions {
    info.and_then(|i| i.surface).unwrap_or(docs::SurfaceOptions {
        transparent: sm.transparent,
        unlit: sm.unlit,
        double_sided: sm.double_sided,
    })
}

impl docs::SurfaceOptions {
    /// The material flags these switches set (FLAG_UNLIT, ...).
    pub fn flags(&self) -> u32 {
        let mut flags = 0;
        if self.unlit {
            flags |= FLAG_UNLIT;
        }
        if self.double_sided {
            flags |= FLAG_DOUBLE_SIDED;
        }
        if self.transparent {
            flags |= FLAG_TRANSPARENT;
        }
        flags
    }

    pub fn alpha_mode(&self) -> AlphaMode {
        if self.transparent { AlphaMode::Blend } else { AlphaMode::Opaque }
    }
}

/// `ShaderMaterial` added/changed → create or update the entity's material.
#[allow(clippy::type_complexity)]
fn sync_shader_materials(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    builtin: Res<BuiltinShaders>,
    docs: Res<docs::ShaderDocs>,
    mut materials: ResMut<Assets<CustomShaderMaterial>>,
    changed: Query<
        (
            Entity,
            &ShaderMaterial,
            Option<&MeshMaterial3d<CustomShaderMaterial>>,
            Has<MeshMaterial3d<StandardMaterial>>,
            Has<ShaderDisabledShadows>,
        ),
        Changed<ShaderMaterial>,
    >,
) {
    for (entity, sm, existing, has_standard, disabled_shadows) in &changed {
        let material = build_material(sm, &asset_server, &builtin, &docs);
        let mut ec = commands.entity(entity);
        if let Some(existing) = existing
            && let Some(mut target) = materials.get_mut(&existing.0)
        {
            *target = material;
        } else {
            ec.insert(MeshMaterial3d(materials.add(material)));
        }
        // A StandardMaterial left over from MaterialSpec would render on top.
        if has_standard {
            ec.remove::<MeshMaterial3d<StandardMaterial>>();
        }
        if !sm.cast_shadows && !disabled_shadows {
            ec.insert((NotShadowCaster, ShaderDisabledShadows));
        } else if sm.cast_shadows && disabled_shadows {
            ec.remove::<(NotShadowCaster, ShaderDisabledShadows)>();
        }
        ec.insert(PendingShaderAssets);
    }
}

/// A shader file loaded or changed: materials using it follow its entry points.
/// A vertex stage added, renamed or removed is used or dropped; a file without
/// a `@fragment` entry point can't be drawn with, so its objects show the
/// missing-shader checkerboard until it has one again. A Shader Graph's
/// surface settings (transparent, unlit, two-sided) are followed too. Runs
/// only when the parsed shader info changed.
fn refresh_vertex_stages(
    docs: Res<docs::ShaderDocs>,
    asset_server: Res<AssetServer>,
    builtin: Res<BuiltinShaders>,
    objects: Query<(&ShaderMaterial, &MeshMaterial3d<CustomShaderMaterial>, Option<&Name>)>,
    mut materials: ResMut<Assets<CustomShaderMaterial>>,
) {
    for (sm, handle, name) in &objects {
        let Some(info) = docs.get(&sm.shader) else { continue };
        let (shader, vertex) = if info.has_fragment {
            (shader_handle(&sm.shader, &asset_server, &builtin), info.vertex_entry.clone())
        } else {
            (builtin.missing.clone(), None)
        };
        let surface = surface_switches(sm, Some(info));
        let surface_flags = FLAG_UNLIT | FLAG_DOUBLE_SIDED | FLAG_TRANSPARENT;
        let Some(current) = materials.get(&handle.0) else { continue };
        if current.shader == shader
            && current.vertex_entry == vertex
            && current.alpha_mode == surface.alpha_mode()
            && current.double_sided == surface.double_sided
            && current.uniform.flags & surface_flags == surface.flags()
        {
            continue;
        }
        if !info.has_fragment && current.shader != builtin.missing {
            let who = name.map_or_else(|| "an object".to_string(), |n| format!("'{n}'"));
            warn!("Shader '{}' on {who} has no @fragment entry point; showing the missing-shader material", sm.shader);
        }
        if let Some(mut m) = materials.get_mut(&handle.0) {
            m.shader = shader;
            m.vertex_entry = vertex;
            m.alpha_mode = surface.alpha_mode();
            m.double_sided = surface.double_sided;
            m.uniform.flags = (m.uniform.flags & !surface_flags) | surface.flags();
        }
    }
}

/// `ShaderMaterial` removed → give the object its standard material back.
#[allow(clippy::type_complexity)]
fn restore_removed_shader_materials(
    mut commands: Commands,
    mut removed: RemovedComponents<ShaderMaterial>,
    mut q: Query<(Has<ShaderMaterial>, Has<MeshPrimitive>, Option<&mut MaterialSpec>, Has<ShaderDisabledShadows>)>,
    children: Query<&Children>,
    replaced: Query<&ReplacedModelMaterial>,
) {
    for entity in removed.read() {
        let Ok((still_has, is_primitive, spec, disabled_shadows)) = q.get_mut(entity) else { continue };
        if still_has {
            continue;
        }
        let mut ec = commands.entity(entity);
        ec.remove::<(UsesCustomMaterial, MeshMaterial3d<CustomShaderMaterial>, PendingShaderAssets)>();
        if disabled_shadows {
            ec.remove::<(NotShadowCaster, ShaderDisabledShadows)>();
        }
        if is_primitive {
            match spec {
                // Re-run the runtime's MaterialSpec → StandardMaterial sync.
                Some(mut spec) => spec.set_changed(),
                None => {
                    ec.insert(MaterialSpec::default());
                }
            }
        }
        // Meshes of a glTF model: back to the model's own materials.
        for child in children.iter_descendants(entity) {
            if let Ok(original) = replaced.get(child) {
                commands
                    .entity(child)
                    .remove::<(MeshMaterial3d<CustomShaderMaterial>, ReplacedModelMaterial)>()
                    .insert(MeshMaterial3d(original.0.clone()));
            }
        }
    }
}

/// A `ShaderMaterial` on a `GltfModel` applies to every mesh of the model
/// (they are spawned asynchronously, so new meshes are picked up as they appear).
#[allow(clippy::type_complexity)]
fn apply_to_model_meshes(
    mut commands: Commands,
    new_roots: Query<
        (Entity, &MeshMaterial3d<CustomShaderMaterial>),
        (With<ShaderMaterial>, With<GltfModel>, Changed<MeshMaterial3d<CustomShaderMaterial>>),
    >,
    new_meshes: Query<
        (Entity, &MeshMaterial3d<StandardMaterial>),
        (Added<MeshMaterial3d<StandardMaterial>>, With<Mesh3d>, Without<ShaderMaterial>),
    >,
    model_roots: Query<&MeshMaterial3d<CustomShaderMaterial>, (With<ShaderMaterial>, With<GltfModel>)>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    standard_meshes: Query<&MeshMaterial3d<StandardMaterial>, (With<Mesh3d>, Without<ShaderMaterial>)>,
) {
    let swap = |commands: &mut Commands, mesh: Entity, original: &Handle<StandardMaterial>, ours: &Handle<CustomShaderMaterial>| {
        commands
            .entity(mesh)
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert((ReplacedModelMaterial(original.clone()), MeshMaterial3d(ours.clone())));
    };
    for (root, ours) in &new_roots {
        for child in children.iter_descendants(root) {
            if let Ok(original) = standard_meshes.get(child) {
                swap(&mut commands, child, &original.0, &ours.0);
            }
        }
    }
    for (mesh, original) in &new_meshes {
        if let Some(ours) = parents.iter_ancestors(mesh).find_map(|a| model_roots.get(a).ok()) {
            swap(&mut commands, mesh, &original.0, &ours.0);
        }
    }
}

/// Fall back to the "missing shader" checkerboard (and no texture) when a file
/// can't be loaded, instead of leaving the object invisible.
fn check_pending_assets(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    builtin: Res<BuiltinShaders>,
    mut materials: ResMut<Assets<CustomShaderMaterial>>,
    pending: Query<(Entity, &ShaderMaterial, &MeshMaterial3d<CustomShaderMaterial>, Option<&Name>), With<PendingShaderAssets>>,
) {
    for (entity, sm, handle, name) in &pending {
        let Some(material) = materials.get(&handle.0) else { continue };
        let who = name.map(|n| n.as_str().to_string()).unwrap_or_else(|| format!("{entity}"));
        let shader_state = asset_server.load_state(&material.shader);
        let texture_state = material.texture.as_ref().map(|t| asset_server.load_state(t));
        let mut done = true;
        let mut fix_shader = false;
        let mut fix_texture = false;
        match &shader_state {
            LoadState::Failed(err) => {
                warn!("Shader '{}' on '{who}' could not be loaded ({err}); showing the missing-shader material", sm.shader);
                fix_shader = true;
            }
            LoadState::Loaded => {}
            _ => done = false,
        }
        match &texture_state {
            Some(LoadState::Failed(err)) => {
                warn!("Texture '{}' on '{who}' could not be loaded ({err})", sm.texture);
                fix_texture = true;
            }
            Some(LoadState::Loaded) | None => {}
            _ => done = false,
        }
        if fix_shader || fix_texture {
            if let Some(mut m) = materials.get_mut(&handle.0) {
                if fix_shader {
                    m.shader = builtin.missing.clone();
                    m.vertex_entry = None;
                }
                if fix_texture {
                    m.texture = None;
                    m.uniform.flags &= !FLAG_HAS_TEXTURE;
                }
            }
        }
        if done {
            commands.entity(entity).remove::<PendingShaderAssets>();
        }
    }
}

// ---------------------------------------------------------------------------
// Editor helpers
// ---------------------------------------------------------------------------

/// A shader a ShaderMaterial can use: a `.wgsl` file or a Shader Graph
/// (`.shadergraph.ron`, see [`graph`]).
pub fn is_shader_file(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".wgsl") || graph::is_graph_file(&n)
}

/// Whether a WGSL source is a full-screen effect (it imports the
/// `editor::post_process` prelude) rather than an object shader.
pub fn is_post_process_source(source: &str) -> bool {
    source.contains("editor::post_process")
}

/// Use the full-screen effect at `shader_path` (relative to assets) on a
/// camera: sets `PostProcessShader::shader`, or adds one. Returns false if
/// the entity is gone or is not a camera.
pub fn apply_post_process(world: &mut World, entity: Entity, shader_path: &str) -> bool {
    let path = shader_path.trim().replace('\\', "/");
    let Ok(mut e) = world.get_entity_mut(entity) else { return false };
    if !e.contains::<Camera>() {
        return false;
    }
    match e.get_mut::<PostProcessShader>() {
        Some(mut pp) => pp.shader = path,
        None => {
            e.insert(PostProcessShader { shader: path, ..default() });
        }
    }
    true
}

/// Use the shader at `shader_path` (relative to assets) on `entity`: sets
/// `ShaderMaterial::shader`, or adds a `ShaderMaterial` that starts from the
/// object's `MaterialSpec` color/texture. Returns false if the entity is gone.
pub fn apply_shader(world: &mut World, entity: Entity, shader_path: &str) -> bool {
    let path = shader_path.trim().replace('\\', "/");
    let Ok(mut e) = world.get_entity_mut(entity) else { return false };
    if let Some(mut sm) = e.get_mut::<ShaderMaterial>() {
        sm.shader = path;
        return true;
    }
    let mut sm = ShaderMaterial::with_shader(path);
    if let Some(spec) = e.get::<MaterialSpec>() {
        sm.color = spec.base_color;
        sm.texture = spec.texture.clone();
        sm.roughness = spec.roughness;
        sm.metallic = spec.metallic;
        sm.double_sided = spec.double_sided;
    }
    e.insert(sm);
    true
}

/// Write a new shader file into `dir`: an object shader ([`SHADER_TEMPLATE`]),
/// or a full-screen effect ([`POST_PROCESS_TEMPLATE`]) with `effect`. `name`
/// may omit ".wgsl"; an existing file is never overwritten (a number is
/// appended).
pub fn create_shader_file(dir: &Path, name: &str, effect: bool) -> Result<PathBuf, String> {
    let stem: String = name
        .trim()
        .trim_end_matches(".wgsl")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let stem = if stem.is_empty() { "new_shader".to_string() } else { stem };
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut path = dir.join(format!("{stem}.wgsl"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.wgsl"));
        n += 1;
    }
    let template = if effect { POST_PROCESS_TEMPLATE } else { SHADER_TEMPLATE };
    std::fs::write(&path, template).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}
