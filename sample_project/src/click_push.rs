//! Click physics objects in the Game view to knock them away from the camera,
//! like Unity's ScreenPointToRay + Physics.Raycast (`scripts/click_push.rhai`
//! in Rust). A clicked object flashes for a moment. Put it on any object, e.g.
//! the camera; what you click needs a Collider3d (and a RigidBody3d to move).

use bevy::window::PrimaryWindow;
use engine::avian3d::prelude::{Forces, WriteRigidBodyForces};
use engine::prelude::*;
use engine::runtime::{GameCamera, MaterialSpec};

/// Left click pushes what is under the cursor.
#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct ClickPush {
    /// How hard a click pushes: the impulse along the click's ray.
    pub strength: f32,
}

impl Default for ClickPush {
    fn default() -> Self {
        Self { strength: 14.0 }
    }
}

/// The object a click is flashing now and its own colour, to put back when
/// the timer runs out (Unity's Invoke). Runtime only; gone when not flashing.
#[derive(Component, Reflect)]
#[reflect(Component, LiveState)]
pub struct Flashing {
    pub target: Entity,
    pub color: Color,
    pub timer: Timer,
}

/// How far a click reaches.
const RAY_LENGTH: f32 = 200.0;
/// A click also lifts a little, so things hop rather than slide.
const LIFT: Vec3 = Vec3::new(0.0, 2.0, 0.0);
const FLASH_COLOR: Color = Color::srgb(1.0, 0.85, 0.2);
const FLASH_SECONDS: f32 = 0.3;

#[system(Update)]
fn push_clicked(
    mut commands: Commands,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform, Option<&GameCamera>)>,
    physics: PhysicsQueries,
    names: Query<NameOrEntity>,
    mut bodies: Query<Forces>,
    mut materials: Query<&mut MaterialSpec>,
    pushers: Query<(Entity, &ClickPush, Option<&Flashing>)>,
) {
    if !mouse.just_pressed(MouseButton::Left) {
        return;
    }
    let Some(ray) = mouse_ray(&windows, &cameras) else { return };
    let Some(hit) = physics.raycast(ray.origin, *ray.direction, RAY_LENGTH, &QueryFilter::new()) else { return };
    // The collider that was hit; its rigid body takes the push.
    let target = hit.entity;
    for (me, push, flashing) in &pushers {
        if let Ok(mut body) = bodies.get_mut(hit.body.unwrap_or(target)) {
            body.apply_linear_impulse(*ray.direction * push.strength + LIFT);
        }
        if let Ok(name) = names.get(target) {
            info!("pushed '{name}' at {}", hit.point);
        }
        // Flash it (put the previous one back first if it is still flashing).
        if let Some(old) = flashing
            && let Ok(mut material) = materials.get_mut(old.target)
        {
            material.base_color = old.color;
        }
        match materials.get_mut(target) {
            Ok(mut material) => {
                let timer = Timer::from_seconds(FLASH_SECONDS, TimerMode::Once);
                commands.entity(me).insert(Flashing { target, color: material.base_color, timer });
                material.base_color = FLASH_COLOR;
            }
            Err(_) => {
                commands.entity(me).remove::<Flashing>();
            }
        }
    }
}

/// The flashed object's own colour back. `after`: a flash that started this
/// frame replaced the old one before its timer is looked at.
#[system(Update, after = push_clicked)]
fn unflash(mut commands: Commands, time: Res<Time>, mut flashes: Query<(Entity, &mut Flashing)>, mut materials: Query<&mut MaterialSpec>) {
    for (me, mut flash) in &mut flashes {
        if !flash.timer.tick(time.delta()).just_finished() {
            continue;
        }
        if let Ok(mut material) = materials.get_mut(flash.target) {
            material.base_color = flash.color;
        }
        commands.entity(me).remove::<Flashing>();
    }
}

/// The ray from the game camera through the cursor (the Rhai `mouse_ray()`),
/// or None outside the game's window. The game camera: the primary one, else
/// the active one drawn last.
fn mouse_ray(
    windows: &Query<&Window, With<PrimaryWindow>>,
    cameras: &Query<(&Camera, &GlobalTransform, Option<&GameCamera>)>,
) -> Option<Ray3d> {
    let cursor = windows.iter().next()?.cursor_position()?;
    let (camera, at, _) = cameras.iter().max_by_key(|(camera, _, game)| (game.is_some_and(|g| g.primary), camera.is_active, camera.order))?;
    camera.viewport_to_world(at, cursor).ok()
}
