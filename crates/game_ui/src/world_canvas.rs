//! World-space canvases (Unity's Canvas ▸ Render Mode World Space): a
//! health bar over a character, a screen on a wall. Bevy's way (its
//! `render_ui_to_texture` example): the canvas's UI is drawn by its own
//! camera into a texture, shown on a rectangle in 3D; clicks reach it
//! through a virtual pointer placed where the mouse's ray meets the
//! rectangle.
//!
//! Runtime parts (editor-only children of the canvas, not saved): the
//! texture camera ([`WorldCanvasCamera`]) and the rectangle
//! ([`PickSelectsParent`]: a Scene-view click selects the canvas), described
//! by [`WorldSpaceCanvas`] (size and pixels per unit) on the canvas.

use bevy::asset::uuid::Uuid;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{NormalizedRenderTarget, RenderTarget};
use bevy::input::ButtonState;
use bevy::input::mouse::{MouseButtonInput, MouseWheel};
use bevy::light::NotShadowCaster;
use bevy::picking::backend::ray::RayMap;
use bevy::picking::pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::window::PrimaryWindow;
use editor_runtime::scene_pick::PickSelectsParent;
use editor_runtime::ui_rect::{WorldCanvasCamera, WorldSpaceCanvas};
use editor_runtime::{EditorOnly, GameCamera, SimulationState};

use crate::canvas::{CanvasRenderMode, UiCanvas};

/// The pointer world-space canvases see (one for all of them, like Unity's
/// one event system).
pub const WORLD_POINTER: PointerId = PointerId::Custom(Uuid::from_u128(0x5c6e_7d1e_a3f0_4b8e_9c21_0d4e_7a6b_c0de));

/// The render layer the texture cameras see: none of the scene's meshes or
/// sprites are on it (UI ignores render layers), so they draw only the
/// canvas.
pub const WORLD_CANVAS_LAYER: usize = 27;

/// Largest texture side, in canvas pixels.
const MAX_SIDE: f32 = 4096.0;

/// Runtime: a world-space canvas's texture camera and rectangle.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldCanvasParts {
    pub camera: Entity,
    pub quad: Entity,
}

/// What a canvas's settings ask for: a world-space canvas of this size, or
/// none.
pub fn wanted(canvas: &UiCanvas) -> Option<WorldSpaceCanvas> {
    (canvas.render_mode == CanvasRenderMode::WorldSpace).then(|| WorldSpaceCanvas {
        size: canvas.world_size.round().clamp(Vec2::ONE, Vec2::splat(MAX_SIDE)),
        pixels_per_unit: if canvas.pixels_per_unit.is_finite() { canvas.pixels_per_unit.max(0.001) } else { 100.0 },
    })
}

pub(crate) fn build(app: &mut App) {
    app.register_type::<WorldSpaceCanvas>()
        .init_resource::<WorldPointer>()
        .add_observer(remove_parts)
        .add_systems(
            First,
            drive_world_pointer.in_set(bevy::picking::PickingSystems::Input).run_if(any_with_component::<WorldCanvasParts>),
        )
        .add_systems(OnEnter(SimulationState::Editing), leave_on_stop);
}

/// A canvas switched to or from World Space, or resized: its parts are
/// (re)made. Runs when a canvas changes.
pub(crate) fn sync_world_canvases(
    mut commands: Commands,
    changed: Query<(Entity, &UiCanvas, Option<&WorldCanvasParts>, Option<&WorldSpaceCanvas>), Changed<UiCanvas>>,
    pointers: Query<&PointerId>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (e, canvas, parts, current) in &changed {
        let want = wanted(canvas);
        if want.as_ref() == current {
            continue;
        }
        if let Some(parts) = parts {
            for part in [parts.camera, parts.quad] {
                if let Ok(mut ec) = commands.get_entity(part) {
                    ec.try_despawn();
                }
            }
        }
        let Some(world) = want else {
            commands.entity(e).remove::<(WorldCanvasParts, WorldSpaceCanvas)>();
            continue;
        };
        let image = images.add(Image::new_target_texture(world.size.x as u32, world.size.y as u32, TextureFormat::Bgra8UnormSrgb, None));
        let camera = commands
            .spawn((
                Name::new("World Canvas Camera (content)"),
                EditorOnly,
                WorldCanvasCamera { canvas: e },
                Camera2d,
                // Before the game cameras, which show its picture.
                Camera { order: -1, clear_color: ClearColorConfig::Custom(Color::NONE), ..default() },
                RenderTarget::Image(image.clone().into()),
                RenderLayers::layer(WORLD_CANVAS_LAYER),
                ChildOf(e),
            ))
            .id();
        let material = materials.add(StandardMaterial {
            base_color_texture: Some(image),
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            cull_mode: None,
            double_sided: true,
            ..default()
        });
        let quad = commands
            .spawn((
                Name::new("World Canvas (content)"),
                EditorOnly,
                PickSelectsParent,
                Mesh3d(meshes.add(Rectangle::from_size(world.world_size()))),
                MeshMaterial3d(material),
                NotShadowCaster,
                Transform::default(),
                Visibility::Inherited,
                ChildOf(e),
            ))
            .id();
        commands.entity(e).insert((WorldCanvasParts { camera, quad }, world));
        if !pointers.iter().any(|p| *p == WORLD_POINTER) {
            commands.spawn((Name::new("World Canvas Pointer"), EditorOnly, WORLD_POINTER));
        }
    }
}

fn remove_parts(remove: On<Remove, UiCanvas>, parts: Query<&WorldCanvasParts>, mut commands: Commands) {
    let Ok(parts) = parts.get(remove.entity) else { return };
    for part in [parts.camera, parts.quad] {
        if let Ok(mut ec) = commands.get_entity(part) {
            ec.try_despawn();
        }
    }
    if let Ok(mut ec) = commands.get_entity(remove.entity) {
        ec.try_remove::<(WorldCanvasParts, WorldSpaceCanvas)>();
    }
}

/// Where the world-space pointer is. One enum; its transitions are in
/// [`WorldPointer::moved`].
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub enum WorldPointer {
    /// On no canvas since Play started (nothing to tell any UI).
    #[default]
    Away,
    /// On a canvas's texture.
    Over(Location),
    /// It left a canvas: parked on that canvas's texture just outside its
    /// pixels, where no UI is, so what was under it sees it leave.
    Left(Location),
}

/// Where a pointer that left a canvas is parked: one pixel above and left
/// of the texture (outside it, so no UI node contains it).
const PARKED: Vec2 = Vec2::new(-1.0, -1.0);

impl WorldPointer {
    /// The mouse's ray now meets `hit` (a canvas texture and pixel, or none):
    /// the move to tell the UI, if any.
    pub fn moved(&mut self, hit: Option<Location>) -> Option<(Location, Vec2)> {
        let (next, delta) = match (&*self, hit) {
            (WorldPointer::Over(at), Some(new)) if *at == new => return None,
            (WorldPointer::Over(at), Some(new)) => {
                let delta = if at.target == new.target { new.position - at.position } else { Vec2::ZERO };
                (WorldPointer::Over(new), delta)
            }
            (WorldPointer::Over(at), None) => {
                (WorldPointer::Left(Location { target: at.target.clone(), position: PARKED }), PARKED - at.position)
            }
            (WorldPointer::Away | WorldPointer::Left(_), Some(new)) => (WorldPointer::Over(new), Vec2::ZERO),
            (WorldPointer::Away | WorldPointer::Left(_), None) => return None,
        };
        *self = next;
        match self {
            WorldPointer::Over(at) | WorldPointer::Left(at) => Some((at.clone(), delta)),
            WorldPointer::Away => None,
        }
    }

    /// Where a button press goes: only onto a canvas.
    pub fn press_at(&self) -> Option<&Location> {
        match self {
            WorldPointer::Over(at) => Some(at),
            _ => None,
        }
    }

    /// Where a release goes: also after leaving a canvas, so a press made
    /// on one always ends.
    pub fn release_at(&self) -> Option<&Location> {
        match self {
            WorldPointer::Over(at) | WorldPointer::Left(at) => Some(at),
            WorldPointer::Away => None,
        }
    }
}

/// While playing, with world-space canvases: the mouse's ray from the game
/// camera is tested against each canvas (the nearest hit from the front
/// wins) and the world pointer moves there; mouse buttons and the wheel go
/// to it. A canvas or the camera can move under a still mouse and nothing
/// sends an event for that, so this runs each frame (only while a
/// world-space canvas exists).
#[allow(clippy::too_many_arguments)]
fn drive_world_pointer(
    rays: Res<RayMap>,
    game_cameras: Query<(), With<GameCamera>>,
    canvases: Query<(&WorldSpaceCanvas, &WorldCanvasParts, &GlobalTransform, &InheritedVisibility)>,
    targets: Query<&RenderTarget, With<WorldCanvasCamera>>,
    primary: Query<Entity, With<PrimaryWindow>>,
    state: Res<State<SimulationState>>,
    mut pointer: ResMut<WorldPointer>,
    mut buttons: MessageReader<MouseButtonInput>,
    mut wheels: MessageReader<MouseWheel>,
    mut out: MessageWriter<PointerInput>,
) {
    if *state.get() == SimulationState::Editing {
        buttons.clear();
        wheels.clear();
        return;
    }
    let primary = primary.single().ok();
    let mut best: Option<(f32, Location)> = None;
    for (id, ray) in rays.iter() {
        if id.pointer != PointerId::Mouse || !game_cameras.contains(id.camera) {
            continue;
        }
        for (canvas, parts, at, visible) in &canvases {
            if !visible.get() {
                continue;
            }
            let Some((pixel, distance)) = canvas.hit(at, *ray) else { continue };
            let Some(target) = targets.get(parts.camera).ok().and_then(|t| t.normalize(primary)) else { continue };
            if best.as_ref().is_none_or(|(d, _)| distance < *d) {
                best = Some((distance, Location { target, position: pixel }));
            }
        }
    }
    if let Some((at, delta)) = pointer.moved(best.map(|(_, l)| l)) {
        out.write(PointerInput::new(WORLD_POINTER, at, PointerAction::Move { delta }));
    }
    for input in buttons.read() {
        let button = match input.button {
            MouseButton::Left => PointerButton::Primary,
            MouseButton::Right => PointerButton::Secondary,
            MouseButton::Middle => PointerButton::Middle,
            _ => continue,
        };
        let (at, action) = match input.state {
            ButtonState::Pressed => (pointer.press_at(), PointerAction::Press(button)),
            ButtonState::Released => (pointer.release_at(), PointerAction::Release(button)),
        };
        if let Some(at) = at {
            out.write(PointerInput::new(WORLD_POINTER, at.clone(), action));
        }
    }
    for wheel in wheels.read() {
        if let Some(at) = pointer.press_at() {
            let action = PointerAction::Scroll { unit: wheel.unit, x: wheel.x, y: wheel.y, phase: wheel.phase };
            out.write(PointerInput::new(WORLD_POINTER, at.clone(), action));
        }
    }
}

/// Stop: the pointer leaves whatever it was on, and is away until Play
/// finds a canvas again.
fn leave_on_stop(mut pointer: ResMut<WorldPointer>, mut out: MessageWriter<PointerInput>) {
    if let Some((at, delta)) = pointer.moved(None) {
        out.write(PointerInput::new(WORLD_POINTER, at, PointerAction::Move { delta }));
    }
    *pointer = WorldPointer::Away;
}

/// The texture target a world canvas's camera draws into (for tests and
/// the editor: the same `NormalizedRenderTarget` the pointer reports).
pub fn image_target(image: Handle<Image>) -> NormalizedRenderTarget {
    NormalizedRenderTarget::Image(image.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Location {
        Location { target: image_target(Handle::default()), position: Vec2::new(x, y) }
    }

    #[test]
    fn the_world_pointer_enters_moves_leaves_and_parks() {
        let mut p = WorldPointer::default();
        assert_eq!(p.moved(None), None, "away: nothing to tell");
        assert!(p.press_at().is_none() && p.release_at().is_none());
        let (loc, delta) = p.moved(Some(at(10.0, 20.0))).expect("enters");
        assert_eq!((loc.position, delta), (Vec2::new(10.0, 20.0), Vec2::ZERO));
        assert_eq!(p.moved(Some(at(10.0, 20.0))), None, "still: no move");
        let (_, delta) = p.moved(Some(at(15.0, 22.0))).expect("moves");
        assert_eq!(delta, Vec2::new(5.0, 2.0));
        assert_eq!(p.press_at().map(|l| l.position), Some(Vec2::new(15.0, 22.0)));
        let (loc, _) = p.moved(None).expect("leaves");
        assert_eq!(loc.position, PARKED, "parked off the texture");
        assert!(p.press_at().is_none(), "no press off a canvas");
        assert_eq!(p.release_at().map(|l| l.position), Some(PARKED), "but a release still ends a press");
        assert_eq!(p.moved(None), None);
    }

    #[test]
    fn only_world_space_canvases_get_parts() {
        let screen = UiCanvas::default();
        assert_eq!(wanted(&screen), None);
        let world = UiCanvas { render_mode: CanvasRenderMode::WorldSpace, world_size: Vec2::new(512.4, 0.0), ..default() };
        let w = wanted(&world).expect("world space");
        assert_eq!(w.size, Vec2::new(512.0, 1.0), "whole pixels, at least one");
        assert_eq!(w.pixels_per_unit, 100.0);
    }
}
