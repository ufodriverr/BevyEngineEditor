//! Hit detection, damage, reactions, kills and respawns.
//!
//! Ported from the source's `fx.rs` (`resolve_shots`), `game.rs` (`resolve_swings`,
//! `apply_hits`, `launch`) and `rules.rs` (the respawn wait). Shots are the engine's raycasts
//! (`editor_physics::PhysicsQueries`: they stop at any collider on the project's raycast layers,
//! triggers let them through) instead of the source's
//! per-bone boxes against its own map triangles: the first collider a ray meets is the victim if
//! it is a fighter's capsule; upper-body hits (the top part of the capsule) are critical, as the
//! source's Head / UpperSpine boxes. Swings test the source's volumes against each body and need
//! a clear line from the volume to the body.

use bevy::prelude::*;
use editor_physics::{CharacterController3d, CharacterState, PhysicsQueries, QueryFilter};
use editor_runtime::components::Tag;

use crate::actor::{rules_or, Actor, PushRun, St};
use crate::melee::{self, Cond, Reaction, Volume};
use crate::rules::ArenaRules;

/// A gun's ray.
#[derive(Message, Clone, Debug)]
pub struct Shot {
    pub shooter: Entity,
    pub origin: Vec3,
    pub dir: Vec3,
    /// Where the tracer starts.
    pub muzzle: Vec3,
    pub damage: f32,
    pub range: f32,
    pub falloff: Option<(f32, f32, f32)>,
    pub crit_mul: f32,
    pub reaction: Reaction,
    pub tracer: Color,
}

/// A blade swing's hit volume, at its hit time.
#[derive(Message, Clone, Debug)]
pub struct Swing {
    pub attacker: Entity,
    pub vol: Volume,
    pub damage: f32,
    pub reaction: Reaction,
}

/// One landed hit.
#[derive(Message, Clone, Debug)]
pub struct Hit {
    pub target: Entity,
    pub attacker: Entity,
    pub melee: bool,
    pub from: Vec3,
    pub point: Vec3,
    pub damage: f32,
    pub crit: bool,
    pub reaction: Reaction,
}

/// Something to draw: a tracer, a hit spark (`fx.rs`).
#[derive(Message, Clone, Debug)]
pub enum Fx {
    Tracer { from: Vec3, to: Vec3, color: Color },
    Spark { at: Vec3, crit: bool, body: bool },
}

/// The player's own hits this frame, for the crosshair's hit marker (`hud.rs`).
#[derive(Message, Clone, Debug)]
pub struct PlayerHitSomeone;

/// A fighter came back at `at` (the player's camera turns to face its way: `input.rs`).
#[derive(Message, Clone, Debug)]
pub struct Respawned {
    pub entity: Entity,
    pub at: Transform,
}

/// Share of the capsule's height from which a hit counts as upper body (critical).
pub const UPPER_BODY: f32 = 0.62;

/// Is a hit at `point` on a fighter standing at `feet` (capsule `height` tall) an upper-body hit?
pub fn upper_body(point: Vec3, feet: Vec3, height: f32) -> bool {
    point.y - feet.y >= height * UPPER_BODY
}

/// Rays: the first collider each meets (sensors and dead bodies let it through).
#[allow(clippy::too_many_arguments)]
pub fn resolve_shots(
    mut shots: MessageReader<Shot>,
    physics: PhysicsQueries,
    actors: Query<(&Actor, &Transform, &CharacterController3d)>,
    players: Query<(), With<crate::rules::PlayerControlled>>,
    mut hits: MessageWriter<Hit>,
    mut fx: MessageWriter<Fx>,
    mut marker: MessageWriter<PlayerHitSomeone>,
) {
    for s in shots.read() {
        if Dir3::new(s.dir).is_err() {
            continue;
        }
        // Triggers and dead bodies let the shot through; so does the shooter's own body.
        let filter = QueryFilter::new().ignore_triggers().excluding([s.shooter]);
        let dead = |e: Entity| actors.get(e).is_ok_and(|(a, _, _)| !a.alive());
        let hit = physics.raycast_where(s.origin, s.dir, s.range, &filter, &|e| !dead(e));
        let end = hit.as_ref().map_or(s.origin + s.dir * s.range, |h| s.origin + s.dir * h.distance);
        fx.write(Fx::Tracer { from: s.muzzle, to: end, color: s.tracer });
        let Some(h) = hit else { continue };
        match actors.get(h.entity) {
            Ok((_, tf, cc)) => {
                let falloff = s.falloff.map_or(1.0, |f| crate::guns::dropoff(f, h.distance));
                let crit = s.crit_mul > 1.0 && upper_body(end, tf.translation, cc.height);
                hits.write(Hit {
                    target: h.entity,
                    attacker: s.shooter,
                    melee: false,
                    from: s.origin,
                    point: end,
                    damage: s.damage * falloff * if crit { s.crit_mul } else { 1.0 },
                    crit,
                    reaction: s.reaction,
                });
                fx.write(Fx::Spark { at: end, crit, body: true });
                if players.contains(s.shooter) {
                    marker.write(PlayerHitSomeone);
                }
            }
            Err(_) => {
                fx.write(Fx::Spark { at: end + h.normal * 0.02, crit: false, body: false });
            }
        }
    }
}

/// Blade swings: every live body inside the volume with a clear line to it.
pub fn resolve_swings(
    mut swings: MessageReader<Swing>,
    physics: PhysicsQueries,
    actors: Query<(Entity, &Actor, &Transform, &CharacterController3d)>,
    players: Query<(), With<crate::rules::PlayerControlled>>,
    mut hits: MessageWriter<Hit>,
    mut fx: MessageWriter<Fx>,
    mut marker: MessageWriter<PlayerHitSomeone>,
) {
    for s in swings.read() {
        let Ok((_, _, atf, _)) = actors.get(s.attacker) else { continue };
        let inv = atf.to_matrix().inverse();
        let origin = atf.transform_point(melee::middle(&s.vol));
        for (e, t, ttf, cc) in &actors {
            if e == s.attacker || !t.alive() {
                continue;
            }
            let local = inv.transform_point3(ttf.translation);
            if !melee::overlaps(&s.vol, local, cc.radius, cc.height) {
                continue;
            }
            let to = ttf.translation + Vec3::Y * cc.height * 0.5;
            let d = to.distance(origin);
            if d > 0.3 {
                // Walls only: triggers and fighters let the check through.
                let filter = QueryFilter::new().ignore_triggers().excluding([s.attacker, e]);
                let blocked = physics
                    .raycast_where(origin, to - origin, d, &filter, &|x| actors.get(x).is_err())
                    .is_some_and(|w| w.distance < d - 0.3);
                if blocked {
                    continue;
                }
            }
            let point = ttf.translation + Vec3::Y * cc.height * 0.7;
            hits.write(Hit { target: e, attacker: s.attacker, melee: true, from: atf.translation, point, damage: s.damage, crit: false, reaction: s.reaction });
            fx.write(Fx::Spark { at: point, crit: false, body: true });
            if players.contains(s.attacker) {
                marker.write(PlayerHitSomeone);
            }
        }
    }
}

/// Knocks a fighter into the air (the source's `launch`): `away` m/s from the attacker, `up` m/s
/// upward; it turns to face the attacker.
fn launch(a: &mut Actor, away_dir: Vec3, away: f32, up: f32, death: bool) {
    a.vel = away_dir * away + Vec3::Y * up;
    if away_dir != Vec3::ZERO {
        a.yaw = away_dir.x.atan2(away_dir.z);
    }
    a.grounded = false;
    a.push = None;
    a.set(St::Blow { landed: false, death });
}

/// Damage and reactions (the source's `apply_hits`): no friendly fire, no damage during spawn
/// protection; a kill counts for the attacker.
pub fn apply_hits(mut hits: MessageReader<Hit>, mut q: Query<(&mut Actor, &Transform, Option<&mut CharacterState>)>) {
    let mut kills: Vec<Entity> = Vec::new();
    for h in hits.read() {
        let attacker_team = q.get(h.attacker).map(|(b, _, _)| b.team).ok();
        let Ok((mut a, tf, cs)) = q.get_mut(h.target) else { continue };
        if h.attacker != h.target && attacker_team == Some(a.team) {
            continue;
        }
        if !a.alive() || a.protect > 0.0 {
            continue;
        }
        a.hp -= h.damage;
        let away = (tf.translation - h.from).with_y(0.0).normalize_or_zero();
        let dead = a.hp <= 0.0;
        let flying = matches!(a.st, St::Blow { landed: false, .. });
        let lying = matches!(a.st, St::Down { .. } | St::Blow { landed: true, .. });
        if dead {
            a.hp = 0.0;
            a.deaths += 1;
            if h.attacker != h.target {
                kills.push(h.attacker);
            }
            match h.reaction.cond {
                Cond::Blow { away: speed, up } => launch(&mut a, away, speed, up, true),
                _ if flying => {
                    // keeps tumbling, ends dead where it lands
                    if let St::Blow { death, .. } = &mut a.st {
                        *death = true;
                    }
                }
                _ => a.set(St::Dead),
            }
        } else {
            match h.reaction.cond {
                Cond::Blow { away: speed, up } => launch(&mut a, away, speed, up, false),
                // a body in the air or on the ground takes the damage only
                _ if flying || lying => {}
                Cond::Push { secs, speed, decel } => {
                    a.push = Some(PushRun { dir: away, speed, decel, left: secs });
                    if h.reaction.flinch > 0.0 {
                        a.set(St::Flinch { dur: h.reaction.flinch });
                    }
                }
                Cond::None => {
                    if h.reaction.flinch > 0.0 {
                        a.set(St::Flinch { dur: h.reaction.flinch });
                    }
                }
            }
        }
        // the launch speed goes to the controller now (its vertical part is read from there)
        if let Some(mut cs) = cs
            && matches!(a.st, St::Blow { landed: false, .. })
            && a.st_t == 0.0
        {
            cs.velocity = a.vel;
        }
    }
    for k in kills {
        if let Ok((mut a, _, _)) = q.get_mut(k) {
            a.kills += 1;
        }
    }
}

/// The respawn wait: a fighter dead for `respawn_delay` comes back at the "Respawn"-tagged
/// object furthest from its enemies (the source picks a random team spawn; with one enemy the
/// furthest point keeps the fight from restarting point-blank).
pub fn respawn_dead(
    time: Res<Time>,
    rules_q: Query<&ArenaRules>,
    fallback: Local<ArenaRules>,
    spawns: Query<(&Tag, &GlobalTransform)>,
    mut q: Query<(Entity, &mut Actor, &mut Transform, Option<&mut CharacterState>)>,
    mut respawned: MessageWriter<Respawned>,
) {
    let rules = rules_or(&rules_q, &fallback);
    let dt = time.delta_secs();
    let points: Vec<Transform> = spawns.iter().filter(|(t, _)| t.0 == "Respawn").map(|(_, g)| g.compute_transform()).collect();
    let others: Vec<(Entity, u8, Vec3, bool)> = q.iter().map(|(e, a, tf, _)| (e, a.team, tf.translation, a.alive())).collect();
    for (e, mut a, mut tf, cs) in &mut q {
        if !matches!(a.st, St::Dead) {
            continue;
        }
        a.dead_t += dt;
        if a.dead_t < rules.respawn_delay {
            continue;
        }
        let enemies: Vec<Vec3> = others.iter().filter(|o| o.0 != e && o.1 != a.team && o.3).map(|o| o.2).collect();
        let at = pick_spawn(&points, &enemies).unwrap_or(a.spawn);
        let mut at = at;
        at.scale = tf.scale;
        a.respawn(rules, at);
        *tf = at;
        if let Some(mut cs) = cs {
            cs.velocity = Vec3::ZERO;
        }
        respawned.write(Respawned { entity: e, at });
    }
}

/// The spawn point whose nearest enemy is furthest away (the first when there are no enemies).
pub fn pick_spawn(points: &[Transform], enemies: &[Vec3]) -> Option<Transform> {
    points
        .iter()
        .map(|p| (p, enemies.iter().map(|e| e.distance(p.translation)).fold(f32::MAX, f32::min)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(p, _)| Transform { translation: p.translation, rotation: Quat::from_rotation_y(p.rotation.to_euler(EulerRot::YXZ).0), scale: Vec3::ONE })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upper_body_is_the_top_of_the_capsule() {
        assert!(upper_body(Vec3::new(0.0, 1.5, 0.0), Vec3::ZERO, 1.8));
        assert!(!upper_body(Vec3::new(0.0, 0.8, 0.0), Vec3::ZERO, 1.8));
        assert!(upper_body(Vec3::new(0.0, 6.5, 0.0), Vec3::new(0.0, 5.0, 0.0), 1.8));
    }

    #[test]
    fn spawn_furthest_from_the_enemy() {
        let pts = [Transform::from_xyz(0.0, 0.0, 0.0), Transform::from_xyz(20.0, 0.0, 0.0), Transform::from_xyz(10.0, 0.0, 0.0)];
        let p = pick_spawn(&pts, &[Vec3::new(1.0, 0.0, 0.0)]).unwrap();
        assert_eq!(p.translation, Vec3::new(20.0, 0.0, 0.0));
        let first = pick_spawn(&pts, &[]).unwrap();
        assert!(pts.iter().any(|t| t.translation == first.translation));
        assert!(pick_spawn(&[], &[Vec3::ZERO]).is_none());
    }

    #[test]
    fn launch_flies_away_and_up() {
        let rules = ArenaRules::default();
        let mut a = Actor::new(&rules, &crate::rules::Fighter::default(), Transform::IDENTITY);
        launch(&mut a, Vec3::X, 8.0, 6.0, false);
        assert!(a.vel.x > 0.0 && a.vel.y > 0.0 && matches!(a.st, St::Blow { landed: false, death: false }));
        let facing = Quat::from_rotation_y(a.yaw) * Vec3::NEG_Z;
        assert!(facing.dot(-Vec3::X) > 0.99, "faces back toward the attacker: {facing:?}");
    }
}
