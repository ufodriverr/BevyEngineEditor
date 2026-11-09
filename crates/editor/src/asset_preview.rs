//! Live 3D preview of a material or shader asset in the Inspector (like
//! Unity's material preview): a sphere (or cube), a light and a camera on
//! their own render layer, far below the scene, rendering into a small image.
//! A full-screen effect (a `.wgsl` importing `editor::post_process`) runs on
//! the preview camera over a plain colored object instead.
//!
//! The Inspector only *requests* a preview every frame it shows one
//! ([`preview_ui`]); [`update_asset_preview`] runs in `Update` and switches
//! the camera on while requests keep coming and off within a quarter second
//! after (camera activity must not change later in the frame, see
//! `camera.rs`). With nothing previewed it costs nothing: the camera is
//! inactive and the subject is despawned.

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::light::{AmbientLight, NotShadowCaster};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy_egui::egui;
use editor_runtime::{MeshPrimitive, SharedMaterial};

/// Render layer of the preview stage (the editor's overlays use 31).
pub const PREVIEW_LAYER: usize = 29;
const SIZE: u32 = 256;
/// Far below any scene, so nothing in the scene can overlap it.
const ORIGIN: Vec3 = Vec3::new(0.0, -5000.0, 0.0);

#[derive(Clone, Debug, PartialEq)]
pub enum PreviewKind {
    /// A `.material.ron` file.
    Material(String),
    /// A `.wgsl` shader, shown as a `ShaderMaterial` with default parameters,
    /// or, for a full-screen effect, as the camera's `PostProcessShader`.
    Shader(String),
}

/// The preview's background, and with an effect (so vignettes and color
/// changes show).
const CLEAR: Color = Color::srgb(0.12, 0.12, 0.14);
const EFFECT_CLEAR: Color = Color::srgb(0.22, 0.34, 0.52);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PreviewShape {
    #[default]
    Sphere,
    Cube,
}

#[derive(Resource, Default)]
pub struct AssetPreview {
    request: Option<(PreviewKind, PreviewShape)>,
    requested_at: f64,
    shown: Option<(PreviewKind, PreviewShape)>,
    texture: Option<egui::TextureId>,
    camera: Option<Entity>,
    subject: Option<Entity>,
    yaw: f32,
    shape: PreviewShape,
    /// The shown shader is a full-screen effect.
    effect: bool,
}

/// Whether the preview shows `rel` as a full-screen effect (known once the
/// preview of it is up).
pub fn shows_effect(world: &World, rel: &str) -> bool {
    world
        .get_resource::<AssetPreview>()
        .is_some_and(|p| p.effect && matches!(&p.shown, Some((PreviewKind::Shader(s), _)) if s == rel))
}

/// Inspector: draw the preview of `kind` (a placeholder until it is ready);
/// drag it to turn the object, the buttons switch sphere / cube.
pub fn preview_ui(ui: &mut egui::Ui, world: &mut World, kind: PreviewKind) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let (ready, texture, shape) = {
        let mut p = world.get_resource_or_insert_with(AssetPreview::default);
        let shape = p.shape;
        let want = (kind, shape);
        let ready = p.shown.as_ref() == Some(&want);
        p.request = Some(want);
        p.requested_at = now;
        (ready, p.texture, shape)
    };
    let side = ui.available_width().clamp(96.0, SIZE as f32);
    match texture.filter(|_| ready) {
        Some(tex) => {
            let r = ui
                .add(egui::Image::new((tex, egui::vec2(side, side))).corner_radius(4).sense(egui::Sense::drag()))
                .on_hover_text("Drag to turn it");
            if r.dragged() {
                world.resource_mut::<AssetPreview>().yaw += r.drag_delta().x * 0.012;
            }
        }
        None => {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
            ui.painter().rect_filled(rect, 4.0, egui::Color32::from_gray(30));
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "Preparing preview…", egui::FontId::proportional(12.0), egui::Color32::GRAY);
        }
    }
    ui.horizontal(|ui| {
        let mut new_shape = shape;
        ui.selectable_value(&mut new_shape, PreviewShape::Sphere, "Sphere");
        ui.selectable_value(&mut new_shape, PreviewShape::Cube, "Cube");
        if new_shape != shape {
            world.resource_mut::<AssetPreview>().shape = new_shape;
        }
    });
}

/// Show the previewed asset afresh (a Shader Graph's property defaults changed).
pub fn refresh(world: &mut World) {
    if let Some(mut p) = world.get_resource_mut::<AssetPreview>() {
        p.shown = None;
    }
}

/// Update: create the stage on first use, show what the Inspector asked for,
/// and keep the camera active only while it keeps asking.
#[allow(clippy::too_many_arguments)]
pub fn update_asset_preview(
    mut commands: Commands,
    time: Res<Time<Real>>,
    preview: Option<ResMut<AssetPreview>>,
    mut images: ResMut<Assets<Image>>,
    mut egui_textures: ResMut<bevy_egui::EguiUserTextures>,
    mut cameras: Query<&mut Camera>,
    mut transforms: Query<&mut Transform>,
    state: Res<crate::state::EditorState>,
    graphs: Option<Res<crate::shadergraph_ops::GraphDocs>>,
) {
    let Some(mut preview) = preview else { return };
    let p = &mut *preview;
    let wanted = p.request.clone().filter(|_| time.elapsed_secs_f64() - p.requested_at < 0.25);
    if wanted.is_some() && p.camera.is_none() {
        let handle = images.add(Image::new_target_texture(SIZE, SIZE, TextureFormat::Rgba8UnormSrgb, None));
        p.texture = Some(egui_textures.add_image(bevy_egui::EguiTextureHandle::Strong(handle.clone())));
        let camera = commands
            .spawn((
                Name::new("Asset Preview Camera"),
                editor_runtime::EditorView,
                Camera3d::default(),
                Camera {
                    order: -20,
                    is_active: false,
                    clear_color: ClearColorConfig::Custom(CLEAR),
                    ..default()
                },
                RenderTarget::Image(handle.into()),
                AmbientLight { color: Color::WHITE, brightness: 500.0, affects_lightmapped_meshes: true },
                Transform::from_translation(ORIGIN + Vec3::new(0.0, 0.45, 2.0)).looking_at(ORIGIN, Vec3::Y),
                RenderLayers::layer(PREVIEW_LAYER),
            ))
            .id();
        commands.spawn((
            Name::new("Asset Preview Light"),
            editor_runtime::EditorView,
            DirectionalLight { illuminance: 9000.0, shadow_maps_enabled: false, ..default() },
            Transform::from_translation(ORIGIN).looking_to(Vec3::new(-0.5, -0.6, -0.6), Vec3::Y),
            RenderLayers::layer(PREVIEW_LAYER),
        ));
        p.camera = Some(camera);
    }
    if let Some(camera) = p.camera
        && let Ok(mut cam) = cameras.get_mut(camera)
        && cam.is_active != wanted.is_some()
    {
        cam.is_active = wanted.is_some();
    }
    if wanted != p.shown {
        // A fresh object per asset: switching a material for a shader on one
        // entity would leave the old material component behind.
        if let Some(old) = p.subject.take() {
            commands.entity(old).despawn();
        }
        if let Some((kind, shape)) = &wanted {
            let mesh = match shape {
                PreviewShape::Sphere => MeshPrimitive::Sphere { radius: 0.62 },
                PreviewShape::Cube => MeshPrimitive::Cube { size: Vec3::splat(0.85) },
            };
            let mut subject = commands.spawn((
                Name::new("Asset Preview Subject"),
                editor_runtime::EditorView,
                mesh,
                Transform::from_translation(ORIGIN),
                RenderLayers::layer(PREVIEW_LAYER),
                NotShadowCaster,
            ));
            // Read once per previewed file: an effect can't draw an object.
            let effect = match kind {
                PreviewKind::Shader(path) => state
                    .mode
                    .assets_dir()
                    .and_then(|d| std::fs::read_to_string(d.join(path)).ok())
                    .is_some_and(|src| editor_shaders::is_post_process_source(&src)),
                PreviewKind::Material(_) => false,
            };
            match kind {
                PreviewKind::Material(path) => subject.insert(SharedMaterial { path: path.clone() }),
                PreviewKind::Shader(_) if effect => subject.insert(editor_runtime::MaterialSpec {
                    base_color: Color::srgb(0.95, 0.5, 0.15),
                    roughness: 0.35,
                    ..default()
                }),
                PreviewKind::Shader(path) => {
                    let mut sm = editor_shaders::ShaderMaterial::with_shader(path.clone());
                    // A Shader Graph shows with its properties' defaults (as edited, else saved).
                    if editor_shaders::graph::is_graph_file(path) {
                        let graph = graphs.as_ref().and_then(|g| g.docs.get(path.as_str())).map(|d| d.graph.clone()).or_else(|| {
                            let text = std::fs::read_to_string(state.mode.assets_dir()?.join(path)).ok()?;
                            editor_shaders::graph::ShaderGraph::from_ron(&text).ok()
                        });
                        if let Some(g) = graph {
                            editor_shaders::graph::apply_defaults(&g, &mut sm);
                        }
                    }
                    subject.insert(sm)
                }
            };
            p.subject = Some(subject.id());
            p.effect = effect;
        } else {
            p.effect = false;
        }
        if let Some(camera) = p.camera {
            let mut cam = commands.entity(camera);
            match &wanted {
                Some((PreviewKind::Shader(path), _)) if p.effect => {
                    cam.insert(editor_shaders::PostProcessShader { shader: path.clone(), ..default() })
                }
                _ => cam.remove::<editor_shaders::PostProcessShader>(),
            };
        }
        p.shown = wanted;
    }
    if let Some(camera) = p.camera
        && let Ok(mut c) = cameras.get_mut(camera)
    {
        let clear = if p.effect { EFFECT_CLEAR } else { CLEAR };
        if !matches!(c.clear_color, ClearColorConfig::Custom(x) if x == clear) {
            c.clear_color = ClearColorConfig::Custom(clear);
        }
    }
    if let Some(subject) = p.subject
        && let Ok(mut t) = transforms.get_mut(subject)
    {
        let rotation = Quat::from_rotation_y(p.yaw + 0.6) * Quat::from_rotation_x(-0.25);
        if t.rotation != rotation {
            t.rotation = rotation;
        }
    }
}
