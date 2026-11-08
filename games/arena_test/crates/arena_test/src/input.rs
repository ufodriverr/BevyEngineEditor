//! The player's controls (the source's `player::input` and the zoom half of `player::camera`).
//!
//! Keys come from the project's input actions (Project Settings ▸ Input: Move, Jump, Fire, Aim,
//! Reload, Sprint, Weapon1-4, NextWeapon), so they can be rebound without touching the code. The
//! look direction is the engine's `ThirdPersonCamera`: the fighter faces where the camera looks
//! and shoots along the camera's centre ray, as in the source (whose own over-the-shoulder
//! camera is left out: see GAPS.md).

use bevy::prelude::*;
use editor_physics::ThirdPersonCameraState;
use editor_runtime::GameCamera;
use editor_runtime::input_actions::InputActions;

use crate::actor::{Actor, Intent};
use crate::rules::PlayerControlled;

/// The weapon slot actions, in slot order.
pub const SLOT_ACTIONS: [&str; 4] = ["Weapon1", "Weapon2", "Weapon3", "Weapon4"];

/// Input actions → the player's `Intent`.
pub fn player_input(
    actions: Res<InputActions>,
    mut players: Query<(&PlayerControlled, &mut Intent, &Actor, &Transform)>,
    cams: Query<(&Name, &Transform, Option<&ThirdPersonCameraState>), Without<PlayerControlled>>,
) {
    for (pc, mut int, actor, me) in &mut players {
        let cam = cams.iter().find(|(n, _, _)| n.as_str() == pc.camera);
        let (yaw, pitch, aim_origin, aim_dir) = match cam {
            Some((_, tf, Some(st))) => (st.yaw, -st.pitch, tf.translation, tf.forward().as_vec3()),
            // the camera's first frame (no orbit state yet) or no camera: straight ahead
            _ => {
                if cam.is_none() {
                    warn_once!("PlayerControlled: no camera named '{}' to aim with", pc.camera);
                }
                let fwd = Quat::from_rotation_y(actor.yaw) * Vec3::NEG_Z;
                (actor.yaw, 0.0, me.translation + Vec3::Y * 1.5, fwd)
            }
        };
        let mut switch = SLOT_ACTIONS.iter().position(|a| actions.just_pressed(a));
        if switch.is_none() && actions.just_pressed("NextWeapon") && !actor.kit.is_empty() {
            switch = Some((actor.weapon + 1) % actor.kit.len());
        }
        *int = Intent {
            mv: actions.vector("Move"),
            jump: actions.just_pressed("Jump"),
            sprint: actions.just_pressed("Sprint"),
            fire: actions.just_pressed("Fire"),
            fire_held: actions.pressed("Fire"),
            fire_released: actions.just_released("Fire"),
            aim_held: actions.pressed("Aim"),
            reload: actions.just_pressed("Reload"),
            switch,
            yaw,
            pitch,
            aim_origin,
            aim_dir,
        };
    }
}

/// The aim zoom: the player's camera eases to the held weapon's `zoom_fov` while Aim is held
/// with a zoom weapon, back to its `GameCamera` field of view otherwise.
pub fn aim_zoom(
    time: Res<Time>,
    players: Query<(&PlayerControlled, &Actor)>,
    rules_q: Query<&crate::rules::ArenaRules>,
    fallback: Local<crate::rules::ArenaRules>,
    mut cams: Query<(&Name, &GameCamera, &mut Projection)>,
) {
    let rules = crate::actor::rules_or(&rules_q, &fallback);
    let k = (time.delta_secs() * 14.0).min(1.0);
    for (pc, a) in &players {
        let Some((_, gc, mut proj)) = cams.iter_mut().find(|(n, _, _)| n.as_str() == pc.camera) else { continue };
        let zoom = a.spec(rules).map_or(0.0, |w| w.zoom_fov);
        let want = if a.aiming && zoom > 0.0 { zoom } else { gc.fov_degrees }.to_radians();
        // (read first: writing through `Mut` marks the projection changed)
        let Projection::Perspective(now) = &*proj else { continue };
        if (now.fov - want).abs() > 1e-4
            && let Projection::Perspective(p) = &mut *proj
        {
            p.fov = if (p.fov - want).abs() < 1e-3 { want } else { p.fov + (want - p.fov) * k };
        }
    }
}
