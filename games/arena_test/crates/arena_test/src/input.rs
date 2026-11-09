//! The player's controls (the source's `player::input` and the zoom half of `player::camera`).
//!
//! Keys come from the project's input actions (Project Settings ▸ Input: Move, Jump, Fire, Aim,
//! Reload, Sprint, Weapon1-4, NextWeapon, PrevWeapon), so they can be rebound without touching the
//! code. As in the source: Sprint is a double tap of W held (the W binding's Multi Tap
//! interaction; Shift also works), the wheel switches weapons (`MouseWheel` bindings), and A or D
//! pressed just after Space still dodges (Move's per-direction press, [`DODGE_GRACE`]). The
//! look direction is the engine's `ThirdPersonCamera`: the fighter faces where the camera looks
//! and shoots along the camera's centre ray, as in the source (whose own over-the-shoulder
//! camera is left out: see GAPS.md).

use std::collections::HashMap;

use bevy::prelude::*;
use editor_physics::ThirdPersonCameraState;
use editor_runtime::GameCamera;
use editor_runtime::input_actions::{InputActions, InputDirection};

use crate::actor::{Actor, Intent};
use crate::rules::PlayerControlled;

/// The weapon slot actions, in slot order.
pub const SLOT_ACTIONS: [&str; 4] = ["Weapon1", "Weapon2", "Weapon3", "Weapon4"];

/// Seconds after a Jump press during which A or D pressed still makes it a dodge (the source's
/// grace for a Space-then-A roll; this game's own number).
pub const DODGE_GRACE: f32 = 0.15;

/// Only a sideways move (A or D without W or S): what makes a Jump a dodge in `actor_update`.
fn sideways_only(mv: Vec2) -> bool {
    mv.x.abs() > 0.5 && mv.y.abs() < 0.5
}

/// Whether A or D pressed this frame turns the Jump pressed `since_jump` seconds ago into a dodge
/// (`None`: no Jump is waiting for it).
pub fn late_dodge(since_jump: Option<f32>, side_just_pressed: bool, mv: Vec2) -> bool {
    since_jump.is_some_and(|t| t <= DODGE_GRACE) && side_just_pressed && sideways_only(mv)
}

/// Input actions → the player's `Intent`.
///
/// `jump_grace`: per player, the seconds since a Jump that was not already a dodge, kept for
/// [`DODGE_GRACE`] (set by the Jump press, dropped when used or past the grace).
pub fn player_input(
    time: Res<Time>,
    actions: Res<InputActions>,
    mut players: Query<(Entity, &PlayerControlled, &mut Intent, &Actor, &Transform)>,
    cams: Query<(&Name, &Transform, Option<&ThirdPersonCameraState>), Without<PlayerControlled>>,
    mut jump_grace: Local<HashMap<Entity, f32>>,
) {
    let dt = time.delta_secs();
    for (ent, pc, mut int, actor, me) in &mut players {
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
        let kit = actor.kit.len();
        if switch.is_none() && kit > 0 {
            // Q / the wheel down: next; the wheel up: previous.
            if actions.just_pressed("NextWeapon") {
                switch = Some((actor.weapon + 1) % kit);
            } else if actions.just_pressed("PrevWeapon") {
                switch = Some((actor.weapon + kit - 1) % kit);
            }
        }
        // Jump, or A / D pressed just after a Jump: a second Jump with only the sideways move
        // held, which `actor_update` turns into a dodge (in the air too; the jump's arc goes on).
        let mv = actions.vector("Move");
        let jump_pressed = actions.just_pressed("Jump");
        let side_just_pressed = actions.direction_just_pressed("Move", InputDirection::Left)
            || actions.direction_just_pressed("Move", InputDirection::Right);
        // seconds since the waiting Jump, this frame
        let since_jump = jump_grace.get(&ent).map(|t| t + dt);
        let dodge_after_jump = !jump_pressed && late_dodge(since_jump, side_just_pressed, mv);
        match since_jump {
            // a new Jump waits (one that is already a dodge doesn't)
            _ if jump_pressed => {
                if sideways_only(mv) {
                    jump_grace.remove(&ent);
                } else {
                    jump_grace.insert(ent, 0.0);
                }
            }
            Some(t) if !dodge_after_jump && t <= DODGE_GRACE => {
                jump_grace.insert(ent, t);
            }
            Some(_) => {
                jump_grace.remove(&ent);
            }
            None => {}
        }
        *int = Intent {
            mv,
            jump: jump_pressed || dodge_after_jump,
            // Shift, or W tapped then pressed again and held (the Sprint action's interactions)
            sprint: actions.performed("Sprint"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_side_press_just_after_jump_is_a_dodge() {
        let left = Vec2::new(-1.0, 0.0);
        assert!(late_dodge(Some(0.1), true, left), "A pressed 0.1 s after Space");
        assert!(!late_dodge(Some(0.2), true, left), "too late: past the grace");
        assert!(!late_dodge(None, true, left), "no Jump waiting");
        assert!(!late_dodge(Some(0.05), true, Vec2::new(-1.0, 1.0)), "A with W held: a diagonal jump, no dodge");
        assert!(!late_dodge(Some(0.05), false, left), "A held from before: not a new press");
    }
}
