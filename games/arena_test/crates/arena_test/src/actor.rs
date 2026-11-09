//! Fighters (the player and the bot): movement, the state machine, guns and blade attacks.
//!
//! Ported from the source's `game.rs` (`Actor`, `St`, `Intent`, `actor_update`, `jump`,
//! `wall_contact`, `bound_cling`, `respawn`, `start_action`, `gun_logic`) with these changes:
//!
//! - The world mover is the engine's `CharacterController3d` instead of the source's own
//!   ellipsoid collide-and-slide: the state machine works out the velocity it wants (states
//!   set the horizontal speed directly, as in the source: no carried momentum, no air drag) and
//!   hands it to the controller's `CharacterState` (the horizontal velocity as `motion`, the
//!   vertical speed in `velocity.y`, `gravity_scale` 0 while hanging); the controller applies its
//!   `gravity` and moves. `after_move` reads back where it ended up (grounded, the speed left
//!   after collisions) and the controller's `CharacterLanded` / `CharacterLeftGround` messages.
//! - The wall a wall jump kicks off is found with a raycast ahead of the body, see `wall_ahead`:
//!   the source accepts a wall up to `wall_reach` (0.35 m) in front, which the controller's side
//!   hits (only walls it is pressed against) don't cover.
//! - One weapon of each fire model: auto (the SMG), pellets (the Revolver), charge (the Rail
//!   Gun) and one blade; no skills, guard stance, stun, emotes, sub-stepping or animation.

use bevy::prelude::*;
use editor_physics::avian3d::prelude::{Sensor, SpatialQuery, SpatialQueryFilter};
use editor_physics::{CharacterController3d, CharacterLanded, CharacterLeftGround, CharacterState};

use crate::combat::{Shot, Swing};
use crate::guns;
use crate::melee::{self, Click, MeleeAttack, Reaction};
use crate::rules::{ArenaRules, Fighter, FighterStatus, Movement, WeaponKind, WeaponSpec};

/// `max_ammo` -1 (unlimited) as a number that never runs out.
pub const UNLIMITED: i32 = i32::MAX / 4;
/// A knock-back's time on the ground before getting up (the source's BLOW END, DOWN, STANDUP).
const BLOW_END_TIME: f32 = 1.0;
const DOWN_TIME: f32 = 0.8;
const STANDUP_TIME: f32 = 0.6;

/// A blade attack in progress.
#[derive(Clone, Debug)]
pub struct AttackRun {
    pub spec: MeleeAttack,
    /// Bit per hit of `spec.hits` already dealt.
    pub hits_done: u32,
    /// The follow-up a press queued and the state time it fires at.
    pub queued: Option<(&'static str, f32)>,
    /// A slam's drop has begun.
    pub dropping: bool,
}

impl AttackRun {
    pub fn new(spec: MeleeAttack) -> Self {
        Self { spec, hits_done: 0, queued: None, dropping: false }
    }
}

/// A push slide in progress (m/s, m/s², seconds left).
#[derive(Clone, Copy, Debug)]
pub struct PushRun {
    pub dir: Vec3,
    pub speed: f32,
    pub decel: f32,
    pub left: f32,
}

/// The wall jump's phases (the source's `CBoundJumpState` sub-states 1, 2/3, 4/5/7, 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallPhase {
    /// Stuck to the wall, gravity off; SP is paid when the cling ends.
    Cling,
    /// Flying off the wall: no steering.
    Rise,
    /// Falling: the launch's horizontal speed plus the air move.
    Fall,
    /// Landed: a short full stop.
    Landing,
}

/// The fighter's state machine: one state at a time, `Actor::st_t` seconds in it.
#[derive(Clone, Debug)]
pub enum St {
    Move,
    Sprint,
    Dodge { side: f32 },
    WallJump { phase: WallPhase, t: f32, v: Vec3 },
    Attack(AttackRun),
    Reload { dur: f32 },
    Flinch { dur: f32 },
    /// Knocked into the air; `death` = the killing blow.
    Blow { landed: bool, death: bool },
    Down { dur: f32 },
    Standup,
    Dead,
}

impl St {
    pub fn name(&self) -> String {
        match self {
            St::Attack(r) => format!("Attack({})", r.spec.id),
            St::WallJump { phase, .. } => format!("WallJump({phase:?})"),
            other => format!("{other:?}").split([' ', '{']).next().unwrap_or("?").to_string(),
        }
    }
}

/// How the fighter left the ground (wall jumps need a jump that started while moving).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Air {
    Ground,
    Jump { moving: bool },
    /// Walked off, after a dodge or a wall jump.
    Fall,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ammo {
    pub mag: i32,
    pub reserve: i32,
}

/// A fighter's runtime state (not saved: made from its `Fighter` when Play starts).
#[derive(Component, Clone, Debug)]
pub struct Actor {
    pub hp: f32,
    pub sp: f32,
    /// The velocity the state machine works with; the controller's result is read back into it.
    pub vel: Vec3,
    pub grounded: bool,
    pub yaw: f32,
    pub pitch: f32,
    pub st: St,
    pub st_t: f32,
    pub weapon: usize,
    pub kit: Vec<String>,
    pub ammo: Vec<Ammo>,
    pub fire_cd: f32,
    pub charge: f32,
    pub land_t: f32,
    pub air: Air,
    pub air_t: f32,
    pub sprint_tick: f32,
    pub firing: bool,
    pub aiming: bool,
    pub protect: f32,
    /// Auto-fire pattern index and seconds since the last shot.
    pub pattern: usize,
    pub since_shot: f32,
    /// Fire held with a blade: seconds since the press (None = up).
    pub lmb_t: Option<f32>,
    pub push: Option<PushRun>,
    /// Seconds since a Jump press not used yet (None = none waiting).
    pub jump_buf: Option<f32>,
    pub air_attacks: u8,
    pub team: u8,
    pub spawn: Transform,
    pub dead_t: f32,
    pub kills: u32,
    pub deaths: u32,
}

impl Actor {
    pub fn new(rules: &ArenaRules, fighter: &Fighter, spawn: Transform) -> Self {
        let ammo = fighter
            .kit
            .iter()
            .map(|name| rules.weapon(name).map_or(Ammo::default(), |w| Ammo { mag: w.magazine.max(0), reserve: if w.reserve < 0 { UNLIMITED } else { w.reserve } }))
            .collect();
        let (yaw, _, _) = spawn.rotation.to_euler(EulerRot::YXZ);
        Actor {
            hp: rules.movement.hp_max,
            sp: rules.movement.sp_max,
            vel: Vec3::ZERO,
            grounded: false,
            yaw,
            pitch: 0.0,
            st: St::Move,
            st_t: 0.0,
            weapon: 0,
            kit: fighter.kit.clone(),
            ammo,
            fire_cd: 0.0,
            charge: 0.0,
            land_t: 10.0,
            air: Air::Fall,
            air_t: 0.0,
            sprint_tick: 0.0,
            firing: false,
            aiming: false,
            protect: 0.0,
            pattern: 0,
            since_shot: 10.0,
            lmb_t: None,
            push: None,
            jump_buf: None,
            air_attacks: 0,
            team: fighter.team,
            spawn,
            dead_t: 0.0,
            kills: 0,
            deaths: 0,
        }
    }

    pub fn alive(&self) -> bool {
        !matches!(self.st, St::Dead | St::Blow { death: true, .. })
    }

    /// Can take a new voluntary action.
    pub fn free(&self) -> bool {
        matches!(self.st, St::Move | St::Sprint)
    }

    /// The held weapon's record.
    pub fn spec<'a>(&self, rules: &'a ArenaRules) -> Option<&'a WeaponSpec> {
        self.kit.get(self.weapon).and_then(|n| rules.weapon(n))
    }

    pub fn set(&mut self, st: St) {
        self.st = st;
        self.st_t = 0.0;
    }

    /// Back at a spawn point with full HP / SP and ammo; kit, team and score stay
    /// (the source's `respawn`).
    pub fn respawn(&mut self, rules: &ArenaRules, at: Transform) {
        let fighter = Fighter { team: self.team, kit: std::mem::take(&mut self.kit) };
        let (weapon, kills, deaths) = (self.weapon, self.kills, self.deaths);
        *self = Actor::new(rules, &fighter, at);
        self.weapon = weapon;
        self.kills = kills;
        self.deaths = deaths;
        self.protect = rules.spawn_protect;
    }
}

/// What the controller (keyboard or bot) asks for this frame.
#[derive(Component, Default, Clone, Debug)]
pub struct Intent {
    /// x = right, y = forward, each -1..1.
    pub mv: Vec2,
    /// Jump pressed this frame.
    pub jump: bool,
    /// Sprint pressed this frame.
    pub sprint: bool,
    pub fire: bool,
    pub fire_held: bool,
    pub fire_released: bool,
    pub aim_held: bool,
    pub reload: bool,
    pub switch: Option<usize>,
    pub yaw: f32,
    pub pitch: f32,
    /// The aim ray (the camera's, or the bot's eye).
    pub aim_origin: Vec3,
    pub aim_dir: Vec3,
}

/// The rules in the scene, or the defaults when it has none.
pub fn rules_or<'a>(q: &'a Query<&ArenaRules>, fallback: &'a ArenaRules) -> &'a ArenaRules {
    q.iter().next().unwrap_or(fallback)
}

/// Play started: every `Fighter` gets its runtime state (once: the query only matches fighters
/// that have none yet; Stop takes it off again).
pub fn init_fighters(
    mut commands: Commands,
    q: Query<(Entity, &Fighter, &Transform), Without<Actor>>,
    rules_q: Query<&ArenaRules>,
    fallback: Local<ArenaRules>,
) {
    let rules = rules_or(&rules_q, &fallback);
    for (e, f, tf) in &q {
        for name in f.kit.iter().filter(|n| rules.weapon(n).is_none()) {
            warn!("Fighter {e}: its kit names '{name}', which ArenaRules has no weapon for");
        }
        commands.entity(e).insert((Actor::new(rules, f, *tf), Intent::default(), FighterStatus::default()));
    }
}

/// Direction rate by the angle between the facing and the move (the source's rule: front
/// under 22.5 degrees, back from 157.5, sideways otherwise, diagonals included).
pub fn direction_rate(mv: Vec2, m: &Movement) -> f32 {
    let ang = mv.x.abs().atan2(mv.y).to_degrees();
    if ang < 22.5 {
        m.front_rate
    } else if ang >= 157.5 {
        m.back_rate
    } else {
        m.side_rate
    }
}

/// The dodge's speed `t` seconds in: full for `dodge_time`, then braking to 0.
pub fn dodge_speed(t: f32, m: &Movement) -> f32 {
    if t < m.dodge_time { m.dodge_speed } else { (m.dodge_speed - m.dodge_decel * (t - m.dodge_time)).max(0.0) }
}

/// The wall jump's launch (the source's `bound_cling`): the facing reflected off the wall,
/// x0.75 sideways, plus 1 up, all x `force`; and the yaw that faces the wall.
pub fn wall_launch(facing: Vec3, n: Vec3, force: f32) -> (Vec3, f32) {
    let mut f = facing;
    if f.dot(n) > 0.0 {
        f = -f;
    }
    let r = (f - 2.0 * f.dot(n) * n).normalize_or_zero() * 0.75;
    (Vec3::new(r.x, 1.0, r.z) * force, n.x.atan2(n.z))
}

fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    a + ((b - a + PI).rem_euclid(TAU) - PI) * t
}

/// A wall straight ahead within `reach` of the body: its normal (the controller reports no
/// wall contacts, so the wall jump looks for one when Jump is pressed in the air).
fn wall_ahead(
    spatial: &SpatialQuery,
    me: Entity,
    pos: Vec3,
    yaw: f32,
    cc: &CharacterController3d,
    reach: f32,
    skip: &dyn Fn(Entity) -> bool,
) -> Option<Vec3> {
    let fwd = Dir3::new(Quat::from_rotation_y(yaw) * Vec3::NEG_Z).ok()?;
    let filter = SpatialQueryFilter::default().with_excluded_entities([me]);
    [0.3, 0.55, 0.8].into_iter().find_map(|k| {
        let hit = spatial.cast_ray_predicate(pos + Vec3::Y * cc.height * k, fwd, cc.radius + reach, true, &filter, &|e| !skip(e))?;
        (hit.normal.y.abs() < 0.5).then_some(hit.normal)
    })
}

/// Melee and reload from a free state (the source's `start_action`, blade part).
fn start_action(a: &mut Actor, spec: &WeaponSpec, int: &Intent, press: Option<Click>, air_press: bool) -> Option<St> {
    if a.protect > 0.0 {
        return None;
    }
    if spec.melee() {
        let id = if air_press {
            if a.air_attacks >= 1 {
                return None;
            }
            a.air_attacks += 1;
            "jump"
        } else {
            melee::first_attack(press?)
        };
        return melee::melee(id).map(|m| St::Attack(AttackRun::new(m)));
    }
    let i = a.weapon;
    if int.reload && a.ammo[i].mag < spec.magazine && a.ammo[i].reserve > 0 {
        a.firing = false;
        a.charge = 0.0;
        return Some(St::Reload { dur: spec.reload_time });
    }
    None
}

/// Guns fire from the free states (the source's `gun_logic`: auto, pellets and charge).
#[allow(clippy::too_many_arguments)]
fn gun_logic(ent: Entity, a: &mut Actor, spec: &WeaponSpec, int: &Intent, muzzle: Vec3, dt: f32, shots: &mut MessageWriter<Shot>) -> Option<St> {
    if spec.melee() {
        return None;
    }
    let i = a.weapon;
    let interval = 1.0 / spec.rate_of_fire.max(0.1);
    let shot = |dir: Vec3, damage: f32, reaction: Reaction| Shot {
        shooter: ent,
        origin: int.aim_origin,
        dir,
        muzzle,
        damage,
        range: spec.range,
        falloff: spec.falloff(),
        crit_mul: spec.crit,
        reaction,
        tracer: spec.tracer_color,
    };
    if a.ammo[i].mag <= 0 {
        a.firing = false;
        // an empty magazine reloads by itself
        if a.ammo[i].reserve > 0 && a.free() {
            a.charge = 0.0;
            return Some(St::Reload { dur: spec.reload_time });
        }
        return None;
    }
    if a.protect > 0.0 {
        a.firing = false;
        a.charge = 0.0;
        return None;
    }
    let mut fired = false;
    match spec.kind {
        WeaponKind::Charge => {
            // hold to charge, release fires; a full charge knocks the target into the air
            if int.fire_held && a.fire_cd <= 0.0 {
                a.charge = (a.charge + dt / spec.charge_time.max(0.01)).min(1.0);
            }
            if int.fire_released && a.fire_cd <= 0.0 {
                let mul = 1.0 + (spec.charge_power - 1.0).max(0.0) * a.charge;
                let cond = if a.charge >= 1.0 { melee::Cond::Blow { away: 9.0, up: 6.0 } } else { melee::Cond::None };
                shots.write(shot(int.aim_dir, spec.power * mul, Reaction { cond, flinch: 0.3 }));
                a.charge = 0.0;
                fired = true;
            }
        }
        WeaponKind::Auto => {
            a.firing = int.fire_held;
            if a.firing && a.fire_cd <= 0.0 {
                if a.since_shot > guns::PATTERN_RESET {
                    a.pattern = 0;
                }
                let dir = guns::offset_dir(int.aim_dir, guns::auto_pattern(a.pattern, spec.spread));
                a.pattern += 1;
                shots.write(shot(dir, spec.power, Reaction::NONE));
                fired = true;
            }
        }
        WeaponKind::Pellets => {
            // a held button fires again once the cool time passes
            if (int.fire || int.fire_held) && a.fire_cd <= 0.0 {
                let push = melee::Cond::Push { secs: 0.12, speed: spec.push_speed, decel: 50.0 };
                for off in guns::pellet_ring(spec.pellets, spec.spread) {
                    shots.write(shot(guns::offset_dir(int.aim_dir, off), spec.power, Reaction { cond: push, flinch: 0.0 }));
                }
                fired = true;
            }
        }
        WeaponKind::Blade => {}
    }
    if fired {
        a.ammo[i].mag -= 1;
        a.fire_cd = interval;
        a.since_shot = 0.0;
    }
    None
}

/// The fighter's update before the controller moves it (the source's `actor_update`).
#[allow(clippy::too_many_arguments)]
pub fn actor_update(
    time: Res<Time>,
    rules_q: Query<&ArenaRules>,
    fallback: Local<ArenaRules>,
    mut q: Query<(Entity, &mut Actor, &Intent, &mut Transform, &CharacterController3d, Option<&mut CharacterState>)>,
    bodies: Query<(), With<Actor>>,
    sensors: Query<(), With<Sensor>>,
    spatial: SpatialQuery,
    mut shots: MessageWriter<Shot>,
    mut swings: MessageWriter<Swing>,
) {
    let rules = rules_or(&rules_q, &fallback);
    let m = &rules.movement;
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    // walls only: not sensors, not the other fighters
    let not_wall = |e: Entity| sensors.contains(e) || bodies.contains(e);
    for (ent, mut a, int, mut tf, cc, cs) in &mut q {
        // the controller adds its state on its first frame
        let Some(mut cs) = cs else { continue };
        // ---- weapon switch (free or reloading)
        if let Some(s) = int.switch
            && s < a.kit.len()
            && s != a.weapon
            && (a.free() || matches!(a.st, St::Reload { .. }))
        {
            a.weapon = s;
            a.charge = 0.0;
            a.firing = false;
            a.lmb_t = None;
            a.set(St::Move);
        }
        let Some(spec) = a.spec(rules).cloned() else { continue };
        a.st_t += dt;
        a.fire_cd -= dt;
        a.land_t += dt;
        a.protect = (a.protect - dt).max(0.0);
        a.since_shot += dt;
        if a.grounded {
            a.air_attacks = 0;
        }
        let alive = a.alive();

        // ---- facing and aim
        if alive && !matches!(a.st, St::Down { .. } | St::Blow { .. } | St::Standup | St::WallJump { .. }) {
            a.yaw = int.yaw;
            a.pitch = int.pitch;
        }

        // ---- Fire with a blade: a release before HOLD_TIME is a tap; still down at HOLD_TIME
        // is a hold (fires then); either one in the air is the slam
        let mut press = None;
        let mut air_press = false;
        let mut released = None;
        if !spec.melee() {
            a.lmb_t = None;
        } else if int.fire && !int.fire_held {
            // a click with no hold (the bot)
            released = Some(0.0);
        } else if int.fire {
            a.lmb_t = Some(0.0);
        } else if let Some(t) = a.lmb_t {
            if int.fire_held {
                let held = t + dt;
                if t < melee::HOLD_TIME && held >= melee::HOLD_TIME {
                    released = Some(held);
                }
                a.lmb_t = Some(held);
            } else {
                a.lmb_t = None;
                if t < melee::HOLD_TIME {
                    released = Some(t);
                }
            }
        }
        if let Some(t) = released {
            if a.grounded {
                press = Some(if t >= melee::HOLD_TIME { Click::Hold } else { Click::Tap });
            } else {
                air_press = true;
            }
        }
        if a.protect > 0.0 {
            press = None;
            air_press = false;
        }

        // ---- Jump: kept for `jump_buffer` until a state uses it
        a.jump_buf = if int.jump { Some(0.0) } else { a.jump_buf.map(|b| b + dt).filter(|b| *b <= m.jump_buffer) };
        let jump_req = a.jump_buf.is_some() && alive;
        let mut took_jump = false;

        // ---- move speeds
        let mv = int.mv.clamp_length_max(1.0);
        let moving = mv.length_squared() > 0.01;
        let base = m.move_speed * spec.move_rate.max(0.1) * direction_rate(mv, m);
        let air_speed = m.move_speed * spec.move_rate.max(0.1) * m.air_move_rate;
        // a dodge: Jump with only a sideways move held (a diagonal jumps)
        let side_held = mv.x.abs() > 0.5 && int.mv.y.abs() < 0.5;
        let yaw_rot = Quat::from_rotation_y(a.yaw);
        let fwd = yaw_rot * Vec3::NEG_Z;
        let wish = yaw_rot * Vec3::new(mv.x, 0.0, -mv.y);
        a.aiming = int.aim_held && !spec.melee() && spec.zoom_fov > 0.0 && alive;
        let muzzle = tf.translation + Vec3::Y * cc.height * 0.7 + yaw_rot * Vec3::new(0.3, 0.0, -0.5);

        // ---- state machine
        let mut st = std::mem::replace(&mut a.st, St::Move);
        let mut next: Option<St> = None;
        let mut want_h: Option<Vec3> = None;
        let mut hang = false;
        match &mut st {
            St::Move | St::Sprint => {
                let sprinting = matches!(st, St::Sprint);
                let mut speed = if a.grounded { base } else { air_speed };
                if a.grounded && a.land_t < m.land_delay {
                    speed *= m.land_move_rate;
                }
                if !spec.melee() && (a.firing || a.charge > 0.0 || a.since_shot < 0.8) {
                    speed *= spec.attack_move_rate / spec.move_rate.max(0.1);
                }
                if sprinting {
                    // straight ahead along the facing
                    speed = m.move_speed * spec.move_rate * m.sprint_rate;
                    a.sprint_tick += dt;
                    while a.sprint_tick >= m.sprint_drain_period.max(0.01) {
                        a.sprint_tick -= m.sprint_drain_period.max(0.01);
                        a.sp -= m.sprint_drain;
                    }
                    let gun_fire = !spec.melee() && (int.fire || int.fire_held);
                    if a.sp <= 0.0 || mv.y < 0.5 || gun_fire || int.reload {
                        a.sp = a.sp.max(0.0);
                        next = Some(St::Move);
                    }
                    want_h = Some(fwd * speed);
                } else {
                    want_h = Some(wish * speed);
                    // a sprint also from a jump or fall (it kills the rise)
                    if int.sprint && mv.y > 0.5 && a.sp >= m.sprint_required {
                        a.sprint_tick = 0.0;
                        a.vel = if a.vel.y > 0.0 { Vec3::ZERO } else { Vec3::new(0.0, a.vel.y, 0.0) };
                        next = Some(St::Sprint);
                    }
                }
                // Jump: with only a sideways move a dodge (ground or air), else a jump on the
                // ground, else a wall jump out of a jump that started while moving
                let coyote = !a.grounded && a.air == Air::Fall && a.air_t < m.coyote_time && a.vel.y <= 0.0;
                if jump_req {
                    if side_held && a.sp >= m.dodge_required {
                        a.sp -= m.dodge_required;
                        a.air = if a.grounded || coyote { Air::Ground } else { Air::Fall };
                        next = Some(St::Dodge { side: mv.x.signum() });
                        took_jump = true;
                    } else if a.grounded || coyote {
                        a.vel = Vec3::new(0.0, m.jump_speed, 0.0);
                        a.grounded = false;
                        a.air = Air::Jump { moving };
                        next = Some(St::Move);
                        took_jump = true;
                    } else if a.air == (Air::Jump { moving: true })
                        && let Some(n) = wall_ahead(&spatial, ent, tf.translation, a.yaw, cc, m.wall_reach, &not_wall)
                    {
                        let (v, yaw) = wall_launch(fwd, n, m.walljump_force);
                        a.yaw = yaw;
                        a.vel = Vec3::ZERO;
                        a.air = Air::Fall;
                        next = Some(St::WallJump { phase: WallPhase::Cling, t: 0.0, v });
                        took_jump = true;
                    }
                }
                if (next.is_none() || matches!(next, Some(St::Move)))
                    && let Some(n) = start_action(&mut a, &spec, int, press, air_press)
                {
                    next = Some(n);
                }
                if !sprinting && let Some(n) = gun_logic(ent, &mut a, &spec, int, muzzle, dt, &mut shots) {
                    next = Some(n);
                }
            }
            St::Dodge { side } => {
                // dodge speed sideways (along the camera's right), then braking; the jump arc goes on
                let t = a.st_t;
                want_h = Some(yaw_rot * Vec3::X * *side * dodge_speed(t, m));
                if jump_req && a.grounded {
                    a.vel = Vec3::new(0.0, m.jump_speed, 0.0);
                    a.grounded = false;
                    a.air = Air::Jump { moving };
                    next = Some(St::Move);
                    took_jump = true;
                } else if let Some(n) = start_action(&mut a, &spec, int, press, air_press) {
                    next = Some(n);
                } else if !spec.melee() && int.fire {
                    next = Some(St::Move);
                } else if t >= m.dodge_time + m.dodge_delay {
                    next = Some(St::Move);
                }
            }
            St::WallJump { phase, t, v } => {
                *t += dt;
                match *phase {
                    WallPhase::Cling => {
                        hang = true;
                        a.vel = Vec3::ZERO;
                        want_h = Some(Vec3::ZERO);
                        if *t >= m.walljump_cling {
                            *t = 0.0;
                            if a.sp >= m.walljump_required {
                                a.sp -= m.walljump_required;
                                *phase = WallPhase::Rise;
                                a.vel = *v;
                                a.grounded = false;
                            } else {
                                // not enough SP: just fall
                                *phase = WallPhase::Fall;
                                *v = Vec3::ZERO;
                            }
                        }
                    }
                    WallPhase::Rise => {
                        let hv = Vec3::new(v.x, 0.0, v.z);
                        want_h = Some(hv);
                        if hv.length_squared() > 1e-4 {
                            // facing back toward the wall
                            a.yaw = hv.x.atan2(hv.z);
                        }
                        // chain: Jump again against the next wall
                        if jump_req
                            && *t > 0.0
                            && !side_held
                            && let Some(n) = wall_ahead(&spatial, ent, tf.translation, a.yaw + std::f32::consts::PI, cc, m.wall_reach, &not_wall)
                                .or_else(|| wall_ahead(&spatial, ent, tf.translation, a.yaw, cc, m.wall_reach, &not_wall))
                        {
                            let face = Quat::from_rotation_y(a.yaw) * Vec3::NEG_Z;
                            let (nv, yaw) = wall_launch(face, n, m.walljump_force);
                            a.yaw = yaw;
                            a.vel = Vec3::ZERO;
                            next = Some(St::WallJump { phase: WallPhase::Cling, t: 0.0, v: nv });
                            took_jump = true;
                        }
                        if *t >= m.walljump_rise && next.is_none() {
                            *t = 0.0;
                            *phase = if a.grounded { WallPhase::Landing } else { WallPhase::Fall };
                        }
                    }
                    WallPhase::Fall => {
                        want_h = Some(Vec3::new(v.x, 0.0, v.z) + wish * air_speed);
                        // the facing turns back to the camera over 0.5 s
                        a.yaw = if *t >= 0.5 { int.yaw } else { lerp_angle(a.yaw, int.yaw, (dt / (0.5 - (*t - dt)).max(dt)).clamp(0.0, 1.0)) };
                        if a.grounded {
                            *phase = WallPhase::Landing;
                            *t = 0.0;
                        }
                    }
                    WallPhase::Landing => {
                        a.vel = Vec3::ZERO;
                        want_h = Some(Vec3::ZERO);
                        if *t >= m.walljump_landing {
                            next = Some(St::Move);
                        }
                    }
                }
                // an air dodge and attacks out of the rise / fall
                if next.is_none() && matches!(*phase, WallPhase::Rise | WallPhase::Fall) {
                    if jump_req && side_held && a.sp >= m.dodge_required {
                        a.sp -= m.dodge_required;
                        a.air = Air::Fall;
                        next = Some(St::Dodge { side: mv.x.signum() });
                        took_jump = true;
                    } else if spec.melee() {
                        if let Some(n) = start_action(&mut a, &spec, int, press, air_press) {
                            a.air = Air::Fall;
                            next = Some(n);
                        }
                    } else if let Some(n) = gun_logic(ent, &mut a, &spec, int, muzzle, dt, &mut shots) {
                        next = Some(n);
                    }
                }
            }
            St::Attack(run) => {
                let t = a.st_t;
                let spec_m = run.spec;
                // hits (a slam's waits for the ground, at most 1.5 s)
                for (i, h) in spec_m.hits.iter().enumerate() {
                    if run.hits_done & (1 << i) == 0 && t >= h.at && (!h.on_land || a.grounded || t >= h.at + 1.5) {
                        run.hits_done |= 1 << i;
                        swings.write(Swing { attacker: ent, vol: h.vol, damage: spec.power * h.factor, reaction: h.reaction });
                    }
                }
                let all_hits = run.hits_done.count_ones() as usize == spec_m.hits.len();
                // the lunge
                let mut h = Vec3::ZERO;
                if spec_m.lunge > 0.0 && t < spec_m.normal * 0.6 {
                    h = fwd * spec_m.lunge * (1.0 - t / (spec_m.normal * 0.6));
                }
                want_h = Some(h);
                // a slam: hang, then drop
                if spec_m.hang > 0.0 {
                    if t < spec_m.hang && !run.dropping {
                        hang = !a.grounded;
                        if hang {
                            a.vel = Vec3::ZERO;
                        }
                        want_h = Some(Vec3::ZERO);
                    } else if !run.dropping {
                        run.dropping = true;
                        a.vel = fwd * spec_m.drop_fwd - Vec3::Y * spec_m.drop_speed;
                    }
                    if run.dropping {
                        want_h = Some(if a.grounded { Vec3::ZERO } else { Vec3::new(a.vel.x, 0.0, a.vel.z) });
                    }
                }
                // follow-ups: a press is queued from the state's start and taken once the state
                // passes the rule's time; no jump, dodge or move exit
                if let Some(c) = press.or(air_press.then_some(Click::Tap))
                    && let Some(f) = melee::follow_up(spec_m.id, c)
                {
                    run.queued = Some(f);
                }
                let landed = spec_m.hang <= 0.0 || (a.grounded && all_hits);
                if let Some((id, at)) = run.queued
                    && t >= at
                    && landed
                {
                    run.queued = None;
                    next = melee::melee(id).map(|s| St::Attack(AttackRun::new(s)));
                }
                if next.is_none() && t >= spec_m.total && (landed || t >= spec_m.total + 1.5) {
                    next = Some(St::Move);
                }
            }
            St::Reload { dur } => {
                want_h = Some(wish * base);
                if jump_req && a.grounded {
                    a.vel = Vec3::new(0.0, m.jump_speed, 0.0);
                    a.grounded = false;
                    a.air = Air::Jump { moving };
                    took_jump = true;
                }
                if a.st_t >= *dur {
                    let i = a.weapon;
                    let need = spec.magazine - a.ammo[i].mag;
                    let take = need.min(a.ammo[i].reserve).min(if spec.reload_per_round { 1 } else { need }).max(0);
                    a.ammo[i].mag += take;
                    a.ammo[i].reserve -= take;
                    next = Some(if spec.reload_per_round && a.ammo[i].mag < spec.magazine && a.ammo[i].reserve > 0 { St::Reload { dur: *dur } } else { St::Move });
                }
            }
            St::Flinch { dur } => {
                want_h = Some(Vec3::ZERO);
                if a.st_t >= *dur {
                    next = Some(St::Move);
                }
            }
            St::Blow { landed, death } => {
                if !*landed {
                    // keeps its launch speed (no steering, no drag) until it lands
                    if a.grounded && a.st_t >= 0.2 {
                        *landed = true;
                        a.st_t = 0.0;
                    }
                } else {
                    want_h = Some(Vec3::ZERO);
                    if a.st_t >= BLOW_END_TIME {
                        next = Some(if *death { St::Dead } else { St::Down { dur: DOWN_TIME } });
                    }
                }
            }
            St::Down { dur } => {
                want_h = Some(Vec3::ZERO);
                // a dodge out of the knock-down
                if jump_req && side_held && a.sp >= m.dodge_required {
                    a.sp -= m.dodge_required;
                    next = Some(St::Dodge { side: mv.x.signum() });
                    took_jump = true;
                } else if a.st_t >= *dur {
                    next = Some(St::Standup);
                }
            }
            St::Standup => {
                want_h = Some(Vec3::ZERO);
                if a.st_t >= STANDUP_TIME {
                    next = Some(St::Move);
                }
            }
            St::Dead => {
                want_h = Some(Vec3::ZERO);
            }
        }
        a.st = st;
        if took_jump {
            a.jump_buf = None;
        }
        if let Some(n) = next {
            if matches!(n, St::Sprint) {
                a.firing = false;
            }
            a.set(n);
        }

        // ---- SP regeneration (not while sprinting)
        if !matches!(a.st, St::Sprint) && a.alive() {
            a.sp = (a.sp + m.sp_regen * m.sp_max * dt).min(m.sp_max);
        }

        // ---- motion: the state's horizontal speed, a push on top, then the controller
        if let Some(h) = want_h {
            a.vel.x = h.x;
            a.vel.z = h.z;
        }
        if let Some(p) = &mut a.push {
            let v = p.dir * p.speed;
            p.speed = (p.speed - p.decel * dt).max(0.0);
            p.left -= dt;
            let done = p.left <= 0.0 || p.speed <= 0.0;
            a.vel.x += v.x;
            a.vel.z += v.z;
            if done {
                a.push = None;
            }
        }
        // the controller moves at this velocity (its own `speed` is for its built-in input);
        // a hang (wall cling, a slam's wait) turns its gravity off so the fighter stays put
        cs.motion = Some(Vec3::new(a.vel.x, 0.0, a.vel.z));
        cs.velocity.y = a.vel.y.max(-m.max_fall);
        cs.gravity_scale = if hang { 0.0 } else { 1.0 };
        tf.rotation = Quat::from_rotation_y(a.yaw);
    }
}

/// After the controller moved: grounded, landings, walking off ledges, falling out of the arena.
pub fn after_move(
    time: Res<Time>,
    rules_q: Query<&ArenaRules>,
    fallback: Local<ArenaRules>,
    mut landed: MessageReader<CharacterLanded>,
    mut left_ground: MessageReader<CharacterLeftGround>,
    mut q: Query<(&mut Actor, &Transform, &mut CharacterState)>,
) {
    let rules = rules_or(&rules_q, &fallback);
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    for (mut a, _, cs) in &mut q {
        a.vel = cs.velocity;
        a.grounded = cs.grounded;
    }
    // the controller tells which move landed or left the ground
    for m in landed.read() {
        if let Ok((mut a, _, _)) = q.get_mut(m.entity) {
            a.air_t = 0.0;
            // landing lag only after a jump
            a.land_t = if matches!(a.air, Air::Jump { .. }) { 0.0 } else { 10.0 };
            a.air = Air::Ground;
        }
    }
    for m in left_ground.read() {
        if let Ok((mut a, _, mut cs)) = q.get_mut(m.entity)
            && a.air == Air::Ground
        {
            // walked off a ledge: the fall starts at a tenth of the fastest fall
            a.air = Air::Fall;
            if a.vel.y <= 0.0 {
                a.vel.y = -rules.movement.max_fall * 0.1;
                cs.velocity.y = a.vel.y;
            }
        }
    }
    for (mut a, tf, _) in &mut q {
        if !a.grounded {
            a.air_t += dt;
        }
        if tf.translation.y < rules.kill_height && a.alive() {
            a.hp = 0.0;
            a.deaths += 1;
            a.set(St::Dead);
        }
    }
}

/// Where the fighter's visible model is posed: (rotation about the feet, lift), from its state.
pub fn pose(st: &St) -> (Quat, f32) {
    match st {
        St::Dodge { side } => (Quat::from_rotation_z(-side * 0.45), 0.0),
        St::Blow { landed: false, .. } => (Quat::from_rotation_x(0.8), 0.2),
        St::Blow { landed: true, .. } | St::Down { .. } | St::Dead => (Quat::from_rotation_x(std::f32::consts::FRAC_PI_2), 0.4),
        St::Standup => (Quat::from_rotation_x(0.6), 0.1),
        St::WallJump { phase: WallPhase::Cling, .. } => (Quat::from_rotation_x(-0.3), 0.0),
        _ => (Quat::IDENTITY, 0.0),
    }
}

/// The model's authored placement, taken when Play starts (the pose is applied on top of it).
#[derive(Component, Clone, Copy, Debug)]
pub struct VisualRest(pub Transform);

/// Poses the `FighterVisual` under each fighter and shows only the held weapon's model.
#[allow(clippy::type_complexity)]
pub fn present_fighters(
    mut commands: Commands,
    rules_q: Query<&ArenaRules>,
    fallback: Local<ArenaRules>,
    fighters: Query<(Entity, &Actor)>,
    children: Query<&Children>,
    mut visuals: Query<(Entity, &mut Transform, Option<&VisualRest>), (With<crate::rules::FighterVisual>, Without<Actor>)>,
    mut models: Query<(&crate::rules::WeaponModel, &mut Visibility)>,
) {
    let rules = rules_or(&rules_q, &fallback);
    for (fe, a) in &fighters {
        let held = a.spec(rules).map(|w| w.name.as_str()).unwrap_or("");
        for e in children.iter_descendants(fe) {
            if let Ok((ve, mut tf, rest)) = visuals.get_mut(e) {
                match rest {
                    None => {
                        commands.entity(ve).insert(VisualRest(*tf));
                    }
                    Some(rest) => {
                        let (rot, lift) = pose(&a.st);
                        let want = Transform {
                            translation: rot * rest.0.translation + Vec3::Y * lift,
                            rotation: rot * rest.0.rotation,
                            scale: rest.0.scale,
                        };
                        if *tf != want {
                            *tf = want;
                        }
                    }
                }
            }
            if let Ok((model, mut vis)) = models.get_mut(e) {
                let want = if model.weapon == held && a.alive() { Visibility::Inherited } else { Visibility::Hidden };
                if *vis != want {
                    *vis = want;
                }
            }
        }
    }
}

/// Mirrors the runtime numbers into the reflected `FighterStatus` (Inspector / `editor.entity`).
pub fn write_status(rules_q: Query<&ArenaRules>, fallback: Local<ArenaRules>, mut q: Query<(&Actor, &mut FighterStatus)>) {
    let rules = rules_or(&rules_q, &fallback);
    for (a, mut s) in &mut q {
        let ammo = a.ammo.get(a.weapon).copied().unwrap_or_default();
        let new = FighterStatus {
            hp: a.hp.round(),
            sp: a.sp.round(),
            state: a.st.name(),
            weapon: a.spec(rules).map(|w| w.name.clone()).unwrap_or_default(),
            mag: ammo.mag,
            reserve: if ammo.reserve >= UNLIMITED / 2 { -1 } else { ammo.reserve },
            grounded: a.grounded,
            kills: a.kills,
            deaths: a.deaths,
        };
        s.set_if_neq(new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_rates_by_angle() {
        let m = Movement::default();
        assert_eq!(direction_rate(Vec2::new(0.0, 1.0), &m), m.front_rate);
        assert_eq!(direction_rate(Vec2::new(1.0, 1.0).normalize(), &m), m.side_rate, "a diagonal counts as sideways");
        assert_eq!(direction_rate(Vec2::new(0.0, -1.0), &m), m.back_rate);
        assert_eq!(direction_rate(Vec2::new(-1.0, 0.0), &m), m.side_rate);
    }

    #[test]
    fn dodge_runs_then_brakes_to_a_stop() {
        let m = Movement::default();
        assert_eq!(dodge_speed(0.0, &m), m.dodge_speed);
        assert!(dodge_speed(m.dodge_time + 0.1, &m) < m.dodge_speed);
        assert_eq!(dodge_speed(10.0, &m), 0.0);
    }

    #[test]
    fn wall_launch_kicks_away_and_up_facing_the_wall() {
        // running along -Z into a wall whose normal is +Z
        let (v, yaw) = wall_launch(Vec3::NEG_Z, Vec3::Z, 10.0);
        assert!(v.y > 0.0 && v.z > 0.0, "up and away from the wall: {v:?}");
        let facing = Quat::from_rotation_y(yaw) * Vec3::NEG_Z;
        assert!(facing.dot(-Vec3::Z) > 0.99, "faces the wall while clinging: {facing:?}");
        // at a slant the sideways part is kept
        let (v2, _) = wall_launch(Vec3::new(1.0, 0.0, -1.0).normalize(), Vec3::Z, 10.0);
        assert!(v2.x > 0.0 && v2.z > 0.0, "{v2:?}");
    }

    #[test]
    fn respawn_keeps_score_kit_and_weapon() {
        let rules = ArenaRules::default();
        let f = Fighter::default();
        let mut a = Actor::new(&rules, &f, Transform::IDENTITY);
        a.weapon = 2;
        a.kills = 3;
        a.deaths = 1;
        a.hp = 0.0;
        a.ammo[0].mag = 0;
        a.set(St::Dead);
        a.respawn(&rules, Transform::from_xyz(1.0, 0.0, 0.0));
        assert!(a.alive() && a.hp == rules.movement.hp_max);
        assert_eq!((a.weapon, a.kills, a.deaths), (2, 3, 1));
        assert_eq!(a.kit, f.kit);
        assert_eq!(a.ammo[0].mag, rules.weapons[0].magazine);
        assert_eq!(a.protect, rules.spawn_protect);
    }

    #[test]
    fn dead_and_knocked_down_lie_flat() {
        assert_eq!(pose(&St::Move), (Quat::IDENTITY, 0.0));
        let (r, lift) = pose(&St::Dead);
        assert!((r * Vec3::Y).y.abs() < 1e-5 && lift > 0.0);
    }
}
