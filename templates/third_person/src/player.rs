//! The player: walks where the camera looks, sprints, jumps (and once more in
//! the air), and goes back to the start after a fall.
//!
//! The Player object also has a Character Controller (Unity's
//! CharacterController). This script only says where to go each frame; the
//! controller does the collisions, slopes, steps and gravity. Its "Keyboard"
//! box is off in the Inspector, so nothing but this script moves it.
//!
//! The keys are the project's input actions (Edit > Project Settings > Input):
//! "Move" is WASD / arrows / the left stick, "Jump" is Space, "Sprint" is
//! Left Shift.

use engine::physics::PhysicsSetupSystems;
use engine::prelude::*;
use engine::runtime::camera_rig::{CameraRigAction, CameraRigRequest};

/// Put it on the object that has the Character Controller.
#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct Player {
    /// Speed while Sprint is held, as a multiple of the Character Controller's Speed.
    pub sprint_multiplier: f32,
    /// Extra jumps in the air before landing (1 = double jump, 0 = none).
    pub air_jumps: u32,
    /// Falling below this height puts the player back at the start.
    pub fall_limit: f32,
    /// Where it stood when Play started. A private field: not in the
    /// Inspector, not saved, back at its default at every Play.
    #[reflect(ignore)]
    start: Vec3,
    /// Jumps made in the air since it last stood on the ground.
    #[reflect(ignore)]
    air_jumps_used: u32,
}

impl Default for Player {
    fn default() -> Self {
        Self { sprint_multiplier: 1.8, air_jumps: 1, fall_limit: -10.0, start: Vec3::ZERO, air_jumps_used: 0 }
    }
}

/// Start (Unity's Start): once per player at every Play.
#[system(Start)]
fn start_player(mut players: Query<(&mut Player, &Transform), Added<Player>>) {
    for (mut player, transform) in &mut players {
        player.start = transform.translation;
    }
}

/// Update: this frame's move. `before = …` puts it ahead of the Character
/// Controller's own move in the same frame.
#[system(Update, before = PhysicsSetupSystems::Characters)]
fn move_player(
    actions: Res<InputActions>,
    cameras: Query<&Transform, With<ThirdPersonCamera>>,
    mut players: Query<(&mut Player, &CharacterController3d, &mut CharacterState)>,
) {
    // Where "forward" and "right" are for the player: the camera's, flat on the ground.
    let Ok(camera) = cameras.single() else { return };
    let forward = camera.forward().as_vec3().with_y(0.0).normalize_or_zero();
    let right = camera.right().as_vec3().with_y(0.0).normalize_or_zero();
    // x is left / right, y is back / forward, each from -1 to 1.
    let input = actions.vector("Move");
    let direction = (forward * input.y + right * input.x).clamp_length_max(1.0);

    for (mut player, controller, mut state) in &mut players {
        let speed = if actions.pressed("Sprint") { controller.speed * player.sprint_multiplier } else { controller.speed };
        // A velocity for this frame (Unity's CharacterController.SimpleMove).
        state.motion = Some(direction * speed);

        if state.grounded {
            player.air_jumps_used = 0;
        }
        if actions.just_pressed("Jump") {
            if state.grounded {
                state.jump = true;
            } else if player.air_jumps_used < player.air_jumps {
                // In the air: start going up again at the controller's jump speed.
                player.air_jumps_used += 1;
                state.velocity.y = controller.jump_speed;
            }
        }
    }
}

/// Update: back to the start after falling off the world.
#[system(Update)]
fn respawn_fallen(mut players: Query<(&Player, &mut Transform, &mut CharacterState)>, mut cameras: MessageWriter<CameraRigRequest>) {
    for (player, mut transform, mut state) in &mut players {
        if transform.translation.y < player.fall_limit {
            transform.translation = player.start;
            state.velocity = Vec3::ZERO;
            // The camera jumps there with the player instead of flying after it.
            cameras.write(CameraRigRequest::all(CameraRigAction::Cut));
            info!("Fell off the world: back to the start");
        }
    }
}
