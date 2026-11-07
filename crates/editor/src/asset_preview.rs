//! Live 3D preview of a material or shader asset in the Inspector (like
//! Unity's material preview): a sphere (or cube), a light and a camera on
//! their own render layer, far below the scene, rendering into a small image.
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
    /// A `.wgsl` shader, shown as a `ShaderMaterial` with default parameters.
    Shader(String),
}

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
                    clear_color: ClearColorConfig::Custom(Color::srgb(0.12, 0.12, 0.14)),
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
            match kind {
                PreviewKind::Material(path) => subject.insert(SharedMaterial { path: path.clone() }),
                PreviewKind::Shader(path) => subject.insert(editor_shaders::ShaderMaterial::with_shader(path.clone())),
            };
            p.subject = Some(subject.id());
        }
        p.shown = wanted;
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
