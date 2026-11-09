//! The bot: a fighter driven by a brain that writes the same `Intent` as the keyboard.
//!
//! Ported from the source's `bot.rs` (`think`): the target search every 0.2-0.5 s (nearest
//! living enemy with a clear line), the memory of a lost target, the trailing aim with lead and
//! an error renewed every 0.35 s, the reaction pause on a new target, the weapon by range, the
//! range band per weapon with strafing that flips and the odd hop, bursts with pauses, the stuck
//! check and the "no walking off a ledge" probe. The source's nav-graph routes are the engine's
//! NavMesh here: `steer_to` follows a path's corners when the scene has a baked mesh (and its
//! off-mesh links: the surface's Generate Links makes drops off the deck and the ledge, so the bot
//! jumps down instead of walking round to a ramp), and walks straight with a little obstacle
//! avoidance when it has none. Its rays are the engine's
//! `PhysicsQueries`. New here: taking cover (`CoverPoint` objects) when hurt or out of ammo.

use bevy::prelude::*;
use editor_physics::{CharacterController3d, CharacterState, PhysicsQueries, QueryFilter};
use editor_runtime::navmesh::{bake, collect, NavMeshSurface, NavMeshes, NavPath, OffMeshLink};
use editor_runtime::components::Tag;

use crate::actor::{rules_or, Actor, Intent, St};
use crate::rules::{ArenaRules, BotBrain, CoverPoint, WeaponKind};

/// Seconds a lost target is still hunted at its last seen place (the source's `MEMORY`).
const MEMORY: f32 = 2.5;
/// Seconds between weapon changes (keeps it from flapping at a range band's edge).
const SWAP_TIME: f32 = 0.8;
/// After leaving cover, this long before it takes cover again.
const COVER_COOLDOWN: f32 = 8.0;
/// Within this (flat) distance of an off-mesh link's start on its path, the bot heads for the
/// link's end (it may already stand past the mesh's edge, on the ledge's last half metre).
const LINK_COMMIT: f32 = 1.0;

/// The source's xorshift.
#[derive(Clone, Copy, Debug)]
pub struct Rng(pub u64);

impl Rng {
    pub fn f(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// What the bot is doing (one explicit state).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// No enemy in sight: walk between the spawn and cover points.
    Roam,
    /// An enemy seen (or lost less than `MEMORY` ago).
    Fight,
    /// Going to / waiting at a cover point; `t` = seconds in it once there.
    Cover { at: Vec3, t: f32 },
}

/// One press of Fire: held for `hold` seconds (0 = a click).
#[derive(Clone, Copy, Debug)]
struct Press {
    t: f32,
    hold: f32,
}

/// The bot's runtime state (made when Play starts).
#[derive(Component, Clone, Debug)]
pub struct BotMind {
    pub mode: Mode,
    pub target: Option<Entity>,
    seen_at: Vec3,
    lost_t: f32,
    think_t: f32,
    visible: bool,
    roam: Option<Vec3>,
    roam_t: f32,
    strafe: f32,
    strafe_t: f32,
    aim_at: Vec3,
    aim_for: Option<Entity>,
    aim_err: Vec2,
    aim_err_t: f32,
    /// > 0: firing time left; < 0: the pause before the next burst.
    burst_t: f32,
    /// No shot or swing until this runs out (the reaction on a new target).
    pause_t: f32,
    press: Option<Press>,
    action_t: f32,
    swap_t: f32,
    stuck_t: f32,
    cover_cd: f32,
    rng: Rng,
}

impl BotMind {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng(seed | 1);
        let strafe = if rng.f() < 0.5 { -1.0 } else { 1.0 };
        Self {
            mode: Mode::Roam,
            target: None,
            seen_at: Vec3::ZERO,
            lost_t: 0.0,
            think_t: 0.0,
            visible: false,
            roam: None,
            roam_t: 0.0,
            strafe,
            strafe_t: 0.0,
            aim_at: Vec3::ZERO,
            aim_for: None,
            aim_err: Vec2::ZERO,
            aim_err_t: 0.0,
            burst_t: 0.0,
            pause_t: 0.0,
            press: None,
            action_t: 0.0,
            swap_t: 0.0,
            stuck_t: 0.0,
            cover_cd: 0.0,
            rng,
        }
    }
}

/// Play started: every `BotBrain` gets its mind (once).
pub fn init_bots(mut commands: Commands, q: Query<Entity, (With<BotBrain>, Without<BotMind>)>) {
    for e in &q {
        commands.entity(e).insert(BotMind::new(e.to_bits().wrapping_mul(0x9E37_79B9_7F4A_7C15)));
    }
}

/// The yaw that faces `d` (0 looks along -Z).
pub fn yaw_to(d: Vec3) -> f32 {
    (-d.x).atan2(-d.z)
}

/// `from` turned toward `to` by at most `max` radians, the short way round.
pub fn turn_toward(from: f32, to: f32, max: f32) -> f32 {
    let d = (to - from + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    from + d.clamp(-max, max)
}

/// The range band (near, far) a weapon fights in (m).
pub fn band(kind: WeaponKind) -> (f32, f32) {
    match kind {
        WeaponKind::Blade => (0.0, 2.0),
        WeaponKind::Pellets => (2.5, 9.0),
        WeaponKind::Auto => (6.0, 22.0),
        WeaponKind::Charge => (15.0, 45.0),
    }
}

/// The weapon kind for a target `d` metres away (the source's "sword close, SMG mid, rail far";
/// the rail only for the better shots).
pub fn kind_for(d: f32, skill: f32, has: impl Fn(WeaponKind) -> bool) -> Option<WeaponKind> {
    let order: &[WeaponKind] = if d < 3.5 {
        &[WeaponKind::Blade, WeaponKind::Pellets, WeaponKind::Auto]
    } else if d < 10.0 {
        &[WeaponKind::Pellets, WeaponKind::Auto, WeaponKind::Blade]
    } else if d < 30.0 || skill < 0.55 {
        &[WeaponKind::Auto, WeaponKind::Charge, WeaponKind::Pellets]
    } else {
        &[WeaponKind::Charge, WeaponKind::Auto, WeaponKind::Pellets]
    };
    order.iter().copied().find(|k| has(*k))
}

/// The cover point to hide at from an enemy at `enemy`: the nearest within `max` m whose line to
/// the enemy's chest something blocks (`blocked(point, enemy)`).
pub fn pick_cover(pos: Vec3, enemy: Vec3, points: &[Vec3], max: f32, blocked: impl Fn(Vec3, Vec3) -> bool) -> Option<Vec3> {
    points
        .iter()
        .copied()
        .filter(|p| p.distance(pos) <= max && blocked(*p, enemy))
        .min_by(|a, b| a.distance(pos).total_cmp(&b.distance(pos)))
}

/// What the bot's rays see: walls and floors (triggers let them through; fighters are let
/// through by the callers' `skip`).
fn walls() -> QueryFilter {
    QueryFilter::new().ignore_triggers()
}

/// Is there a clear line from `from` to `to` (walls only: fighters and triggers let it through)?
fn clear_line(physics: &PhysicsQueries, from: Vec3, to: Vec3, skip: &dyn Fn(Entity) -> bool) -> bool {
    let v = to - from;
    let d = v.length();
    physics.raycast_where(from, v, d, &walls(), &|e| !skip(e)).is_none_or(|h| h.distance >= d - 0.3)
}

/// Floor within a safe drop `dist` ahead (the source's `ground_ahead`, without its nav play area).
fn ground_ahead(physics: &PhysicsQueries, me: Entity, pos: Vec3, dir: Vec3, dist: f32, skip: &dyn Fn(Entity) -> bool) -> bool {
    let p = pos + dir.with_y(0.0).normalize_or_zero() * dist + Vec3::Y;
    physics.raycast_where(p, Vec3::NEG_Y, 4.0, &walls().excluding([me]), &|e| !skip(e)).is_some()
}

/// The direction (flat, unit length) to the first corner of a NavMesh `path` the bot doesn't
/// already stand at; None when it is at the path's end.
pub fn next_corner(path: &[Vec3], pos: Vec3) -> Option<Vec3> {
    path.iter().skip(1).map(|c| (*c - pos).with_y(0.0)).find(|d| d.length() > 0.3).map(|d| d.normalize())
}

/// The way along a NavMesh path from `pos`: the direction (flat, unit length) and, when the bot
/// is at an off-mesh link of the path (within [`LINK_COMMIT`] of its start), that link: then the
/// direction is to the link's end, off the ledge or over the gap. None at the path's end.
pub fn next_step(path: &NavPath, pos: Vec3) -> Option<(Vec3, Option<OffMeshLink>)> {
    if let Some(l) = path.links.iter().find(|l| (l.link.start - pos).with_y(0.0).length() < LINK_COMMIT) {
        let d = (l.link.end - pos).with_y(0.0);
        if d.length() > 0.05 {
            return Some((d.normalize(), Some(l.link)));
        }
    }
    next_corner(&path.points, pos).map(|d| (d, None))
}

/// THE bot movement function: the world direction to walk toward `goal`, and the off-mesh link
/// the bot is taking when it is at one (the caller then lets it walk off the edge, or jumps).
///
/// With a baked NavMesh in the scene (the arena's "NavMesh Surface"; `bake_missing_navmesh`
/// bakes it when Play starts if it was never baked) it follows the path's corners: round the
/// crates, up the right ramp to the deck or the ledge, down off them by the generated links. The
/// path is planned again every frame (an A* over a few hundred polygons, for one bot), so it
/// follows a moving target without remembering anything. Without a mesh, or when `goal` is off
/// it (a cover point hugging a crate closer than the mesh's agent radius), it walks straight and
/// turns up to 100 degrees either way round something in its way (knee- and chest-high rays
/// 1.5 m ahead; a ramp's slope doesn't count as a wall).
pub fn steer_to(
    physics: &PhysicsQueries,
    navmeshes: &NavMeshes,
    me: Entity,
    pos: Vec3,
    goal: Vec3,
    skip: &dyn Fn(Entity) -> bool,
) -> (Vec3, Option<OffMeshLink>) {
    let flat = (goal - pos).with_y(0.0);
    if flat.length() < 0.3 {
        return (Vec3::ZERO, None);
    }
    if let Some(step) = navmeshes.find_path_detailed(pos, goal, 0).and_then(|path| next_step(&path, pos)) {
        return step;
    }
    let dir = flat.normalize();
    let filter = walls().excluding([me]);
    let free = |d: Vec3| {
        [0.4, 1.2].iter().all(|h| {
            physics
                .raycast_where(pos + Vec3::Y * *h, d, 1.5_f32.min(flat.length()), &filter, &|e| !skip(e))
                .is_none_or(|hit| hit.normal.y > 0.7)
        })
    };
    for deg in [0.0f32, 35.0, -35.0, 70.0, -70.0, 100.0, -100.0] {
        let d = Quat::from_rotation_y(deg.to_radians()) * dir;
        if free(d) {
            return (d, None);
        }
    }
    (dir, None)
}

/// Play started with a `NavMeshSurface` that was never baked (its `data` is empty): bake it now,
/// in memory, so the bot has paths. (The editor's Bake button saves a file next to the scene,
/// which loads with it and makes this skip; see GAPS.md B1.) Runs when a bot gets its mind,
/// i.e. once per Play.
pub fn bake_missing_navmesh(world: &mut World) {
    let never_baked: Vec<Entity> =
        world.query::<(Entity, &NavMeshSurface)>().iter(world).filter(|(_, s)| s.data.trim().is_empty()).map(|(e, _)| e).collect();
    let unbaked: Vec<Entity> = never_baked.into_iter().filter(|e| world.resource::<NavMeshes>().get(*e).is_none()).collect();
    for surface in unbaked {
        let Some(settings) = world.get::<NavMeshSurface>(surface).map(|s| s.build_settings()) else { continue };
        let result = settings.validate().and_then(|_| collect::collect_geometry(world, surface)).and_then(|c| {
            if c.input.triangles.is_empty() {
                Err("no level geometry to bake".to_string())
            } else {
                bake::bake(&c.input, &settings)
            }
        });
        match result {
            Ok((data, stats)) => {
                info!(
                    "NavMesh baked at Play start: {} polygons in {:.0} ms (press Bake on the NavMesh Surface in the editor to save it with the scene)",
                    stats.polygons, stats.milliseconds
                );
                world.resource_mut::<NavMeshes>().insert(surface, String::new(), std::sync::Arc::new(data));
            }
            Err(e) => warn!("NavMesh bake at Play start failed: {e}; the bot walks straight"),
        }
    }
}

/// The bot's decisions, written into its `Intent` (the source's `think`).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn bot_think(
    time: Res<Time>,
    rules_q: Query<&ArenaRules>,
    fallback: Local<ArenaRules>,
    mut bots: Query<(Entity, &BotBrain, &mut BotMind, &mut Intent, &Actor, &Transform, &CharacterController3d, Option<&CharacterState>)>,
    others: Query<(Entity, &Actor, &Transform, &CharacterController3d, Option<&CharacterState>)>,
    covers: Query<&GlobalTransform, With<CoverPoint>>,
    spawns: Query<(&Tag, &GlobalTransform)>,
    bodies: Query<(), With<Actor>>,
    physics: PhysicsQueries,
    navmeshes: Res<NavMeshes>,
) {
    let rules = rules_or(&rules_q, &fallback);
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    let skip = |e: Entity| bodies.contains(e);
    let cover_points: Vec<Vec3> = covers.iter().map(|g| g.translation()).collect();
    let roam_points: Vec<Vec3> = spawns.iter().filter(|(t, _)| t.0 == "Respawn").map(|(_, g)| g.translation()).chain(cover_points.iter().copied()).collect();
    for (me, brain, mut bot, mut int, a, tf, cc, cs) in &mut bots {
        let skill = brain.skill.clamp(0.0, 1.0);
        let pos = tf.translation;
        let eye = pos + Vec3::Y * cc.height * 0.85;
        let mut i = Intent { yaw: int.yaw, pitch: 0.0, aim_origin: eye, aim_dir: Quat::from_rotation_y(a.yaw) * Vec3::NEG_Z, ..default() };
        if !a.alive() {
            bot.press = None;
            bot.target = None;
            bot.mode = Mode::Roam;
            *int = i;
            continue;
        }
        bot.pause_t -= dt;
        bot.action_t -= dt;
        bot.swap_t -= dt;
        bot.cover_cd -= dt;
        bot.roam_t += dt;

        // ---- the target search (every 0.2-0.5 s): the nearest living enemy with a clear line
        bot.think_t -= dt;
        if bot.think_t <= 0.0 {
            bot.think_t = 0.2 + (1.0 - skill) * 0.3;
            let mut best: Option<(f32, Entity, Vec3)> = None;
            for (e, o, otf, occ, _) in &others {
                if e == me || !o.alive() || o.team == a.team || o.protect > 0.0 {
                    continue;
                }
                let d = otf.translation.distance(pos);
                if d > brain.sight || best.is_some_and(|b| b.0 <= d) {
                    continue;
                }
                if clear_line(&physics, eye, otf.translation + Vec3::Y * occ.height * 0.75, &skip) {
                    best = Some((d, e, otf.translation));
                }
            }
            bot.visible = best.is_some();
            match best {
                Some((_, e, p)) => {
                    if bot.target != Some(e) {
                        bot.pause_t = bot.pause_t.max(0.25 + (1.0 - skill) * 0.45);
                    }
                    bot.target = Some(e);
                    bot.seen_at = p;
                    bot.lost_t = 0.0;
                    if bot.mode == Mode::Roam {
                        bot.mode = Mode::Fight;
                    }
                }
                None if bot.mode == Mode::Fight => {
                    bot.lost_t += 0.2;
                    let gone = bot.target.and_then(|t| others.get(t).ok()).is_none_or(|o| !o.1.alive());
                    if bot.lost_t > MEMORY || gone {
                        bot.mode = Mode::Roam;
                        bot.target = None;
                        bot.roam = Some(bot.seen_at);
                    }
                }
                None => {}
            }
        }
        let tgt = bot.target.and_then(|t| others.get(t).ok()).filter(|o| o.1.alive());
        let tpos = tgt.map_or(bot.seen_at, |o| o.2.translation);
        let theight = tgt.map_or(1.8, |o| o.3.height);
        let tvel = tgt.and_then(|o| o.4).map_or(Vec3::ZERO, |s| s.velocity);

        // ---- cover: hurt, or a gun with an empty magazine
        let spec = a.spec(rules);
        let ammo = a.ammo.get(a.weapon).copied().unwrap_or_default();
        let dry = spec.is_some_and(|s| !s.melee() && ammo.mag == 0);
        if bot.mode == Mode::Fight && bot.cover_cd <= 0.0 && (a.hp < brain.cover_below * rules.movement.hp_max || dry) {
            let chest = tpos + Vec3::Y * theight * 0.75;
            let blocked = |p: Vec3, enemy: Vec3| !clear_line(&physics, p + Vec3::Y * 1.2, enemy, &skip);
            if let Some(at) = pick_cover(pos, chest, &cover_points, 30.0, blocked) {
                bot.mode = Mode::Cover { at, t: 0.0 };
                bot.press = None;
            }
        }

        let d = (tpos - pos).with_y(0.0).length();
        let dir = (tpos - pos).with_y(0.0).normalize_or_zero();
        let mut want_dir = Vec3::ZERO;
        // The off-mesh link the path takes here (a drop off the deck or the ledge), if any.
        let mut link: Option<OffMeshLink> = None;
        let mut face = None;
        let mode = bot.mode;
        match mode {
            Mode::Roam => {
                if bot.roam.is_none_or(|g| (g - pos).with_y(0.0).length() < 1.5) || bot.roam_t > 10.0 {
                    let n = roam_points.len();
                    bot.roam = (n > 0).then(|| roam_points[((bot.rng.f() * n as f32) as usize).min(n - 1)]);
                    bot.roam_t = 0.0;
                }
                if let Some(g) = bot.roam {
                    (want_dir, link) = steer_to(&physics, &navmeshes, me, pos, g, &skip);
                    if want_dir != Vec3::ZERO {
                        face = Some(yaw_to(want_dir));
                    }
                }
                i.switch = kit_slot(a, rules, WeaponKind::Auto).filter(|s| *s != a.weapon && bot.swap_t <= 0.0);
            }
            Mode::Cover { at, t } => {
                face = Some(yaw_to(dir));
                if (at - pos).with_y(0.0).length() > 0.8 {
                    (want_dir, link) = steer_to(&physics, &navmeshes, me, pos, at, &skip);
                } else {
                    // there: reload, wait, come out when the time is up or the enemy walks round
                    let t = t + dt;
                    bot.mode = Mode::Cover { at, t };
                    i.reload = ammo.mag < spec.map_or(0, |s| s.magazine);
                    let flanked = bot.visible && d < 8.0;
                    if t >= brain.cover_time || flanked {
                        bot.mode = Mode::Fight;
                        bot.cover_cd = COVER_COOLDOWN;
                    }
                }
            }
            Mode::Fight => {
                face = Some(yaw_to(dir));
                // ---- weapon by range
                if a.free() && bot.press.is_none() && bot.swap_t <= 0.0 {
                    let has = |k: WeaponKind| kit_slot(a, rules, k).is_some();
                    if let Some(slot) = kind_for(d, skill, has).and_then(|k| kit_slot(a, rules, k))
                        && slot != a.weapon
                    {
                        i.switch = Some(slot);
                        bot.swap_t = SWAP_TIME;
                    }
                }
                // ---- aim: a point that trails the chest (catching up faster and leading a moving
                // target better with skill) plus an error renewed every 0.35 s
                bot.aim_err_t -= dt;
                if bot.aim_err_t <= 0.0 {
                    bot.aim_err_t = 0.35;
                    let spread = (1.0 - skill) * 0.06 + 0.02;
                    bot.aim_err = Vec2::new((bot.rng.f() - 0.5) * 2.0 * spread, (bot.rng.f() - 0.5) * 2.0 * spread);
                }
                let chest = tpos + Vec3::Y * theight * 0.7;
                if bot.aim_for != bot.target || bot.aim_at.distance(chest) > 8.0 {
                    let off = Vec3::new(bot.rng.f() - 0.5, (bot.rng.f() - 0.5) * 0.5, bot.rng.f() - 0.5) * (0.8 + (1.0 - skill) * 2.0);
                    bot.aim_at = chest + off;
                    bot.aim_for = bot.target;
                }
                let k = 2.5 + skill * 4.0;
                let lead = tvel * ((0.35 + skill * 0.55) / k);
                bot.aim_at = bot.aim_at.lerp(chest + lead, 1.0 - (-k * dt).exp());
                let aim = (bot.aim_at - eye).normalize_or_zero();
                i.aim_dir = crate::guns::offset_dir(aim, bot.aim_err);
                let kind = spec.map_or(WeaponKind::Auto, |s| s.kind);
                if kind == WeaponKind::Blade {
                    // close in and swing: taps, now and then the heavy
                    (want_dir, link) = if d > 1.8 {
                        steer_to(&physics, &navmeshes, me, pos, tpos, &skip)
                    } else {
                        (Vec3::new(-dir.z, 0.0, dir.x) * bot.strafe * 0.3, None)
                    };
                    if d < 3.0 && a.free() && bot.press.is_none() && bot.action_t <= 0.0 && bot.pause_t <= 0.0 {
                        let heavy = bot.rng.f() < 0.25;
                        bot.press = Some(Press { t: 0.0, hold: if heavy { 0.3 } else { 0.0 } });
                        bot.action_t = 0.5 + bot.rng.f() * 0.4;
                    }
                } else {
                    // keep the range band, strafe, hop or roll now and then
                    let (near, far) = band(kind);
                    let fwd = if d > far { 1.0 } else if d < near { -1.0 } else { 0.0 };
                    bot.strafe_t -= dt;
                    let mut roll = false;
                    if bot.strafe_t <= 0.0 {
                        bot.strafe_t = 0.5 + bot.rng.f() * 1.2;
                        if bot.rng.f() < 0.6 {
                            bot.strafe = -bot.strafe;
                        }
                        let r = bot.rng.f();
                        if r < 0.12 * skill && a.free() {
                            i.jump = true;
                        } else if r < 0.25 * skill && a.free() && a.sp > 40.0 {
                            roll = true;
                        }
                    }
                    let side = Vec3::new(-dir.z, 0.0, dir.x);
                    want_dir = (dir * fwd + side * bot.strafe).normalize_or_zero();
                    if !bot.visible || d > far + 8.0 {
                        (want_dir, link) = steer_to(&physics, &navmeshes, me, pos, tpos, &skip);
                    }
                    if roll {
                        // a dodge: Jump with only the sideways key
                        i.jump = true;
                        i.mv = Vec2::new(bot.strafe, 0.0);
                    }
                    // ---- fire: held guns in bursts (0.6-1.4 s, pauses 0.3-1.2 s); a charge gun
                    // holds for part of its charge and lets go
                    if bot.burst_t > 0.0 {
                        bot.burst_t -= dt;
                        if bot.burst_t <= 0.0 {
                            bot.burst_t = -(0.3 + (1.0 - skill) * 0.5 + bot.rng.f() * 0.4);
                        }
                    } else {
                        bot.burst_t += dt;
                        if bot.burst_t >= 0.0 {
                            bot.burst_t = 0.6 + bot.rng.f() * 0.8;
                        }
                    }
                    if bot.visible && ammo.mag > 0 && bot.pause_t <= 0.0 {
                        match kind {
                            WeaponKind::Charge => {
                                if bot.press.is_none() && a.fire_cd <= 0.0 && bot.action_t <= 0.0 {
                                    let full = spec.map_or(1.0, |s| s.charge_time);
                                    bot.press = Some(Press { t: 0.0, hold: full * (0.4 + 0.6 * bot.rng.f()) + 0.05 });
                                    bot.action_t = 0.6;
                                }
                            }
                            _ => i.fire_held = bot.burst_t > 0.0,
                        }
                        i.fire = i.fire_held && !a.firing;
                    }
                }
            }
        }

        // ---- a press in progress (the blade's tap / hold, the charge gun's hold)
        if let Some(mut p) = bot.press {
            let first = p.t == 0.0;
            p.t += dt;
            if p.hold <= 0.0 {
                // a click with no hold
                i.fire = true;
                i.fire_held = false;
                bot.press = None;
            } else if p.t >= p.hold {
                i.fire_released = true;
                bot.press = None;
            } else {
                i.fire = first;
                i.fire_held = true;
                bot.press = Some(p);
            }
        }

        // ---- stuck: wants to move but barely does
        let speed = cs.map_or(0.0, |s| s.velocity.with_y(0.0).length());
        if want_dir != Vec3::ZERO && a.free() && a.grounded && speed < 0.5 {
            bot.stuck_t += dt;
            if bot.stuck_t > 0.6 {
                bot.stuck_t = 0.0;
                i.jump = true;
                bot.strafe = -bot.strafe;
                bot.roam = None;
            }
        } else {
            bot.stuck_t = 0.0;
        }

        // ---- facing (a turn rate) and the move keys relative to it
        if let Some(y) = face {
            i.yaw = turn_toward(a.yaw, y, (5.0 + skill * 7.0) * dt);
        } else {
            i.yaw = a.yaw;
        }
        // an off-mesh link of the path: a drop is walked off; up a ledge or over a gap, it jumps
        if let Some(l) = link
            && a.grounded
            && a.free()
        {
            let up = l.end.y > l.start.y + 0.3;
            let gap = (l.end - l.start).with_y(0.0).length() > 1.2 && l.end.y > l.start.y - 0.5;
            if up || gap {
                i.jump = true;
            }
        }
        // no walking (or rolling) off a ledge, unless the path takes a link off it
        if want_dir != Vec3::ZERO && a.grounded && link.is_none() && !ground_ahead(&physics, me, pos, want_dir, 1.4, &skip) {
            want_dir = Vec3::ZERO;
            bot.strafe = -bot.strafe;
            bot.roam = None;
        }
        if want_dir != Vec3::ZERO && i.mv == Vec2::ZERO {
            let rot = Quat::from_rotation_y(i.yaw);
            i.mv = Vec2::new(want_dir.dot(rot * Vec3::X), want_dir.dot(rot * Vec3::NEG_Z)).clamp_length_max(1.0);
        }
        if matches!(a.st, St::Dead) {
            i = Intent { yaw: a.yaw, ..default() };
        }
        *int = i;
    }
}

/// The first kit slot holding a weapon of `kind`.
fn kit_slot(a: &Actor, rules: &ArenaRules, kind: WeaponKind) -> Option<usize> {
    a.kit.iter().position(|n| rules.weapon(n).is_some_and(|w| w.kind == kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weapon_by_range() {
        let all = |_| true;
        assert_eq!(kind_for(2.0, 0.5, all), Some(WeaponKind::Blade));
        assert_eq!(kind_for(6.0, 0.5, all), Some(WeaponKind::Pellets));
        assert_eq!(kind_for(20.0, 0.5, all), Some(WeaponKind::Auto));
        assert_eq!(kind_for(40.0, 0.9, all), Some(WeaponKind::Charge));
        assert_eq!(kind_for(40.0, 0.3, all), Some(WeaponKind::Auto), "only good shots take the rail");
        assert_eq!(kind_for(2.0, 0.5, |k| k == WeaponKind::Auto), Some(WeaponKind::Auto));
        assert_eq!(kind_for(2.0, 0.5, |_| false), None);
    }

    #[test]
    fn cover_is_the_nearest_blocked_point() {
        let pts = [Vec3::new(2.0, 0.0, 0.0), Vec3::new(5.0, 0.0, 0.0), Vec3::new(50.0, 0.0, 0.0)];
        // only points past x = 3 are hidden from the enemy
        let hidden = |p: Vec3, _e: Vec3| p.x > 3.0;
        assert_eq!(pick_cover(Vec3::ZERO, Vec3::new(-10.0, 0.0, 0.0), &pts, 30.0, hidden), Some(Vec3::new(5.0, 0.0, 0.0)));
        assert_eq!(pick_cover(Vec3::ZERO, Vec3::ZERO, &pts, 30.0, |_, _| false), None);
    }

    #[test]
    fn turning_is_capped_and_takes_the_short_way() {
        assert!((turn_toward(0.0, 0.1, 1.0) - 0.1).abs() < 1e-6, "within the cap: straight there");
        assert!((turn_toward(0.0, 2.0, 0.5) - 0.5).abs() < 1e-6);
        let t = turn_toward(3.0, -3.0, 0.1);
        assert!(t > 3.0, "crosses +-pi the short way: {t}");
        assert!((yaw_to(Vec3::NEG_Z)).abs() < 1e-6);
        let f = Quat::from_rotation_y(yaw_to(Vec3::X)) * Vec3::NEG_Z;
        assert!(f.dot(Vec3::X) > 0.999);
    }

    #[test]
    fn the_next_corner_skips_where_the_bot_stands() {
        let path = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.1, 0.0, 0.1), Vec3::new(0.0, 1.0, -5.0), Vec3::new(5.0, 1.0, -5.0)];
        let d = next_corner(&path, Vec3::ZERO).unwrap();
        assert!(d.distance(Vec3::NEG_Z) < 1e-5, "flat, unit length, at the first corner further than 0.3 m: {d}");
        assert_eq!(next_corner(&path[..2], Vec3::ZERO), None, "at the end of the path");
    }

    #[test]
    fn at_a_link_the_bot_heads_for_its_end() {
        use editor_runtime::navmesh::NavPathLink;
        let drop = OffMeshLink { start: Vec3::new(3.6, 2.0, 0.0), end: Vec3::new(5.2, 0.0, 0.0), ..default() };
        let path = NavPath {
            points: vec![Vec3::new(0.0, 2.0, 0.0), drop.start, drop.end, Vec3::new(9.0, 0.0, 0.0)],
            links: vec![NavPathLink { index: 1, link: drop }],
        };
        // Far from the link: to its start, no link yet.
        let (d, l) = next_step(&path, Vec3::new(0.0, 2.0, 0.0)).unwrap();
        assert!(d.distance(Vec3::X) < 1e-5 && l.is_none());
        // At it (even a little past the mesh's edge): off the ledge toward its end.
        let (d, l) = next_step(&path, Vec3::new(3.9, 2.0, 0.5)).unwrap();
        assert!(l.is_some() && d.x > 0.8, "{d}");
    }

    #[test]
    fn a_never_baked_surface_is_baked_at_play_and_paths_go_round_a_wall() {
        use editor_runtime::navmesh::{NavCollectObjects, NavMeshHooks};
        let mut world = World::new();
        world.init_resource::<NavMeshes>();
        world.init_resource::<NavMeshHooks>();
        world.init_resource::<Assets<Mesh>>();
        let surface = world.spawn((NavMeshSurface { collect: NavCollectObjects::Children, ..default() }, Transform::default(), GlobalTransform::default())).id();
        let floor = Mesh::from(Cuboid::new(20.0, 0.2, 20.0));
        let wall = Mesh::from(Cuboid::new(1.0, 3.0, 12.0));
        let (floor, wall) = {
            let mut meshes = world.resource_mut::<Assets<Mesh>>();
            (meshes.add(floor), meshes.add(wall))
        };
        world.spawn((Mesh3d(floor), GlobalTransform::from_xyz(0.0, -0.1, 0.0), ChildOf(surface)));
        world.spawn((Mesh3d(wall), GlobalTransform::from_xyz(0.0, 1.5, 0.0), ChildOf(surface)));
        bake_missing_navmesh(&mut world);
        let nav = world.resource::<NavMeshes>();
        assert!(nav.get(surface).is_some(), "baked in memory");
        let path = nav.find_path(Vec3::new(-4.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0)).expect("a way round the wall");
        assert!(path.iter().any(|p| p.z.abs() > 5.5), "the path goes round the wall's end: {path:?}");
        let first = next_corner(&path, Vec3::new(-4.0, 0.0, 0.0)).unwrap();
        assert!(first.z.abs() > 0.5, "the first step heads for the wall's end, not straight at it: {first}");
    }

    #[test]
    fn rng_stays_in_unit_range() {
        let mut r = Rng(12345);
        for _ in 0..1000 {
            let v = r.f();
            assert!((0.0..1.0).contains(&v));
        }
    }
}
