//! Click physics objects in the Game view to knock them away from the camera,
//! like Unity's ScreenPointToRay + Physics.Raycast. A clicked object flashes
//! for a moment. Put it on any object, e.g. the camera; what you click needs
//! a Collider3d (and a RigidBody3d to move).

use engine::prelude::*;
use engine::runtime::MaterialSpec;

#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct ClickPush {
    /// How hard a click pushes: the impulse along the click's ray.
    pub strength: f32,
    /// The object flashing now (Unity's Invoke("Unflash", 0.3f)).
    #[reflect(ignore)]
    flash: Option<Flash>,
}

impl Default for ClickPush {
    fn default() -> Self {
        Self { strength: 14.0, flash: None }
    }
}

/// A flashed object, its own colour to put back, and how long it still flashes.
struct Flash {
    target: Entity,
    color: Color,
    timer: Timer,
}

const FLASH_COLOR: Color = Color::srgb(1.0, 0.85, 0.2);

#[system(Update)]
fn start_click_push(mut pushers: Query<&mut ClickPush, Added<ClickPush>>) {
    for mut push in &mut pushers {
        push.flash = None;
    }
}

#[system(Update, after = start_click_push)]
fn push_clicked(
    mut commands: Commands,
    mouse: Res<ButtonInput<MouseButton>>,
    screen: GameScreen,
    physics: PhysicsQueries,
    names: Query<NameOrEntity>,
    mut materials: Query<&mut MaterialSpec>,
    mut pushers: Query<&mut ClickPush>,
) {
    if !mouse.just_pressed(MouseButton::Left) {
        return;
    }
    // None when the cursor is outside the game.
    let Some(ray) = screen.mouse_ray() else { return };
    let Some(hit) = physics.raycast(ray.origin, *ray.direction, 200.0, &QueryFilter::new()) else { return };
    let target = hit.entity;
    for mut push in &mut pushers {
        // The collider's rigid body takes it (Unity's AddForce(.., ForceMode.Impulse)).
        commands.entity(target).push_body(BodyPush::impulse(*ray.direction * push.strength + Vec3::Y * 2.0));
        if let Ok(name) = names.get(target) {
            info!("pushed '{name}' at {}", hit.point);
        }
        // Flash it (put the previous one back first if it is still flashing).
        if let Some(old) = push.flash.take()
            && let Ok(mut material) = materials.get_mut(old.target)
        {
            material.base_color = old.color;
        }
        if let Ok(mut material) = materials.get_mut(target) {
            let timer = Timer::from_seconds(0.3, TimerMode::Once);
            push.flash = Some(Flash { target, color: material.base_color, timer });
            material.base_color = FLASH_COLOR;
        }
    }
}

/// The flashed object's own colour back.
#[system(Update, after = push_clicked)]
fn unflash(time: Res<Time>, mut pushers: Query<&mut ClickPush>, mut materials: Query<&mut MaterialSpec>) {
    for mut push in &mut pushers {
        let Some(flash) = &mut push.flash else { continue };
        if flash.timer.tick(time.delta()).just_finished() {
            if let Ok(mut material) = materials.get_mut(flash.target) {
                material.base_color = flash.color;
            }
            push.flash = None;
        }
    }
}
