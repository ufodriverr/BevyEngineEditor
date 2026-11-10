//! The Physics Debugger's contract (Unity's Window ▸ Analysis ▸ Physics
//! Debugger). The physics crate fills it in; the editor reads it without
//! depending on the physics crate:
//! - [`PhysicsDebugSettings`]: what the Scene view draws (colliders by kind,
//!   contacts).
//! - [`PhysicsDebugQueries`]: one-shot systems the editor runs when it wants
//!   numbers (the debugger panel as it draws, `editor.physics_debug`), so
//!   nothing is measured while nobody looks, and the push the Inspector's
//!   Apply row and `editor.physics_apply` give a body ([`BodyPush`]).
//! - Queries ([`PhysicsDebugCast`], [`PhysicsQueryLog`]): the debugger's own
//!   cast from the Scene view, and the queries scripts and game code make,
//!   recorded while "Show script queries" is on, for the Scene view to draw.

use std::collections::VecDeque;
use std::sync::Mutex;

use bevy::ecs::system::SystemId;
use bevy::prelude::*;

use crate::physics_query::{QueryHit, QueryLayers, QueryShape, QueryTriggers};

/// What the Scene view draws of the physics world (editor only: a built
/// game has no Scene camera). Not saved.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Default)]
pub struct PhysicsDebugSettings {
    /// Collider wireframes (Window ▸ Show Physics Colliders).
    pub show_colliders: bool,
    /// Which colliders, by their body (Unity's Physics Debugger filters).
    pub show_static: bool,
    pub show_dynamic: bool,
    pub show_kinematic: bool,
    pub show_triggers: bool,
    pub show_sleeping: bool,
    /// Contact points and normals while playing.
    pub show_contacts: bool,
}

impl PhysicsDebugSettings {
    /// Whether colliders of this kind are drawn (the filters; `show_colliders`
    /// switches all of them).
    pub fn shows(&self, kind: DebugBodyKind, trigger: bool, sleeping: bool) -> bool {
        let by_kind = match kind {
            DebugBodyKind::Static => self.show_static,
            DebugBodyKind::Dynamic => self.show_dynamic,
            DebugBodyKind::Kinematic => self.show_kinematic,
        };
        self.show_colliders && by_kind && (!trigger || self.show_triggers) && (!sleeping || self.show_sleeping)
    }
}

impl Default for PhysicsDebugSettings {
    fn default() -> Self {
        Self {
            show_colliders: true,
            show_static: true,
            show_dynamic: true,
            show_kinematic: true,
            show_triggers: true,
            show_sleeping: true,
            show_contacts: false,
        }
    }
}

/// How a body moves (the physics crate's `BodyKind`, plus "no body": a
/// collider alone is static, as in Unity).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugBodyKind {
    Static,
    Dynamic,
    Kinematic,
}

impl DebugBodyKind {
    pub fn label(self) -> &'static str {
        match self {
            DebugBodyKind::Static => "Static",
            DebugBodyKind::Dynamic => "Dynamic",
            DebugBodyKind::Kinematic => "Kinematic",
        }
    }
}

/// The simulation's size right now (while playing; all zero while editing).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhysicsStats {
    pub dynamic_bodies: usize,
    pub kinematic_bodies: usize,
    pub static_bodies: usize,
    /// Dynamic bodies at rest, skipped by the solver until something wakes them.
    pub sleeping_bodies: usize,
    pub colliders: usize,
    pub triggers: usize,
    /// Collider pairs whose bounds overlap (the broad phase's candidates).
    pub pairs: usize,
    /// Of those, pairs actually touching, and their contact points.
    pub touching_pairs: usize,
    pub contact_points: usize,
    pub joints: usize,
}

/// Another collider a body touches.
#[derive(Clone, Debug, PartialEq)]
pub struct DebugContact {
    /// The other collider and its body (if it has one).
    pub other: Entity,
    pub other_body: Option<Entity>,
    pub points: usize,
    /// The push between them this step (N·s), and the deepest overlap (m).
    pub impulse: f32,
    pub penetration: f32,
}

/// One body's simulation state (Unity's Physics Debugger ▸ Info).
#[derive(Clone, Debug, PartialEq)]
pub struct BodyInfo {
    /// The body (the asked entity, or the body a collider belongs to).
    pub body: Entity,
    pub kind: DebugBodyKind,
    pub mass: f32,
    /// In the body's local space.
    pub center_of_mass: Vec3,
    /// In world space (Unity's `worldCenterOfMass`).
    pub world_center_of_mass: Vec3,
    /// The principal moments of inertia (kg·m², Unity's `inertiaTensor`)
    /// and the rotation of their axes in the body's space
    /// (`inertiaTensorRotation`).
    pub inertia: Vec3,
    pub inertia_rotation: Quat,
    pub linear_velocity: Vec3,
    /// Radians per second around each axis.
    pub angular_velocity: Vec3,
    pub sleeping: bool,
    pub colliders: usize,
    pub contacts: Vec<DebugContact>,
}

/// The physics crate's answers, as one-shot systems: `world.run_system(q.stats)`.
#[derive(Resource, Clone, Copy, Debug)]
pub struct PhysicsDebugQueries {
    pub stats: SystemId<(), PhysicsStats>,
    /// The body of an entity (it, or the body its collider belongs to);
    /// `None` when it has no simulated body (while editing, or no physics).
    pub body: SystemId<In<Entity>, Option<BodyInfo>>,
    /// Give a body (it, or the body its collider belongs to) a force,
    /// torque, impulse or explosion while playing; an error names why not
    /// (no simulated body, not dynamic).
    pub push: fn(&mut World, Entity, &BodyPush) -> Result<(), String>,
}

// ---------------------------------------------------------------------------
// Forces (Unity's Rigidbody.AddForce and friends)
// ---------------------------------------------------------------------------

/// How a force is applied (Unity's `ForceMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ForceMode {
    /// A push over the physics step that depends on mass (N; call it every frame).
    #[default]
    Force,
    /// A push over the step that ignores mass (m/s²).
    Acceleration,
    /// An instant kick that depends on mass (N·s).
    Impulse,
    /// An instant change of velocity that ignores mass (m/s).
    VelocityChange,
}

impl ForceMode {
    pub const ALL: [ForceMode; 4] = [ForceMode::Force, ForceMode::Acceleration, ForceMode::Impulse, ForceMode::VelocityChange];

    /// Unity's name (the Inspector's dropdown).
    pub fn label(self) -> &'static str {
        match self {
            Self::Force => "Force",
            Self::Acceleration => "Acceleration",
            Self::Impulse => "Impulse",
            Self::VelocityChange => "VelocityChange",
        }
    }

    /// The API's and scripts' name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Force => "force",
            Self::Acceleration => "acceleration",
            Self::Impulse => "impulse",
            Self::VelocityChange => "velocity_change",
        }
    }

    /// From `force`, `acceleration`, `impulse`, `velocity_change` (any case;
    /// Unity's `VelocityChange` too).
    pub fn parse(name: &str) -> Result<Self, String> {
        let n = name.trim().to_ascii_lowercase().replace(['_', ' '], "");
        Self::ALL
            .into_iter()
            .find(|m| m.key().replace('_', "") == n)
            .ok_or_else(|| format!("unknown force mode '{name}' (force, acceleration, impulse or velocity_change)"))
    }

    /// It acts at once (Impulse, VelocityChange), not over the step.
    pub fn is_instant(self) -> bool {
        matches!(self, Self::Impulse | Self::VelocityChange)
    }

    /// The velocity change `v` gives a body of `mass` over one physics step
    /// of `dt` seconds (Unity's ForceMode table): Force `v·dt/m`,
    /// Acceleration `v·dt`, Impulse `v/m`, VelocityChange `v`. The same for
    /// torques with the moment of inertia in place of the mass.
    pub fn velocity_change(self, v: Vec3, mass: f32, dt: f32) -> Vec3 {
        let inv_mass = if mass > 0.0 { 1.0 / mass } else { 0.0 };
        match self {
            Self::Force => v * dt * inv_mass,
            Self::Acceleration => v * dt,
            Self::Impulse => v * inv_mass,
            Self::VelocityChange => v,
        }
    }
}

/// What a script, the Inspector's Apply row or `editor.physics_apply` gives
/// a dynamic body (the physics crate applies it: `editor_physics::push_body`).
#[derive(Clone, Debug, PartialEq)]
pub enum BodyPush {
    /// Unity's `AddForce` (`relative`: `AddRelativeForce`, the vector in the
    /// body's space) and, with `at_point` (world space), `AddForceAtPosition`.
    Force { vector: Vec3, mode: ForceMode, relative: bool, at_point: Option<Vec3> },
    /// Unity's `AddTorque` / `AddRelativeTorque`.
    Torque { vector: Vec3, mode: ForceMode, relative: bool },
    /// Unity's `AddExplosionForce` (see [`explosion_force`]).
    Explosion { force: f32, center: Vec3, radius: f32, upwards_modifier: f32, mode: ForceMode },
    /// A Force or Acceleration mode force (`torque`: a torque) held on the
    /// body for `seconds` of physics time instead of one step: the
    /// Inspector's Apply row and `editor.physics_apply`'s `duration`
    /// (avian's constant-force components, taken off when the time is up).
    /// An instant mode, or `seconds` 0, acts as the plain push.
    Held { vector: Vec3, torque: bool, mode: ForceMode, relative: bool, seconds: f32 },
}

/// Unity's calls by name (world space; [`BodyPush::relative`] for the
/// body's own space).
impl BodyPush {
    /// `AddForce(vector, mode)`.
    pub fn force(vector: Vec3, mode: ForceMode) -> Self {
        Self::Force { vector, mode, relative: false, at_point: None }
    }

    /// `AddForce(vector, ForceMode.Impulse)`: an instant kick (N·s, mass counts).
    pub fn impulse(vector: Vec3) -> Self {
        Self::force(vector, ForceMode::Impulse)
    }

    /// `AddForce(vector, ForceMode.VelocityChange)`: velocity added at once, whatever the mass.
    pub fn velocity_change(vector: Vec3) -> Self {
        Self::force(vector, ForceMode::VelocityChange)
    }

    /// `AddTorque(vector, mode)`.
    pub fn torque(vector: Vec3, mode: ForceMode) -> Self {
        Self::Torque { vector, mode, relative: false }
    }

    /// `AddForceAtPosition(vector, point, mode)` (`point` in world space).
    pub fn at_position(vector: Vec3, point: Vec3, mode: ForceMode) -> Self {
        Self::Force { vector, mode, relative: false, at_point: Some(point) }
    }

    /// `AddExplosionForce(force, center, radius, upwards_modifier, mode)`.
    pub fn explosion(force: f32, center: Vec3, radius: f32, upwards_modifier: f32, mode: ForceMode) -> Self {
        Self::Explosion { force, center, radius, upwards_modifier, mode }
    }

    /// The vector in the body's own space (`AddRelativeForce`,
    /// `AddRelativeTorque`); a force at a point and an explosion stay in
    /// world space.
    pub fn relative(self) -> Self {
        match self {
            Self::Force { vector, mode, at_point: None, .. } => Self::Force { vector, mode, relative: true, at_point: None },
            Self::Torque { vector, mode, .. } => Self::Torque { vector, mode, relative: true },
            Self::Held { vector, torque, mode, seconds, .. } => Self::Held { vector, torque, mode, relative: true, seconds },
            other => other,
        }
    }
}

/// Unity's `AddExplosionForce`: the force for the point `body_point` where
/// it acts (Unity's docs: the point of the body's colliders closest to the
/// explosion, so an off-centre body also turns; the center of mass when
/// the explosion is inside the body or it has no collider): away from
/// `center` with `force`, falling off linearly with that point's distance
/// to nothing at `radius` (outside it: no push; `radius` 0: the full force
/// at any distance). For the direction only, the explosion seems
/// `upwards_modifier` below its center, which lifts things (the distance
/// and the radius use the real center, as in Unity). A point right at the
/// center is pushed straight up.
pub fn explosion_force(body_point: Vec3, center: Vec3, force: f32, radius: f32, upwards_modifier: f32) -> Vec3 {
    let distance = body_point.distance(center);
    let falloff = if radius > 0.0 {
        if distance > radius {
            return Vec3::ZERO;
        }
        1.0 - distance / radius
    } else {
        1.0
    };
    let seeming_center = center - Vec3::Y * upwards_modifier;
    let dir = (body_point - seeming_center).try_normalize().unwrap_or(Vec3::Y);
    dir * force * falloff
}

// ---------------------------------------------------------------------------
// Queries (the Physics Debugger's Queries section)
// ---------------------------------------------------------------------------

/// Who made a recorded query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuerySource {
    /// A script (`raycast`, `sphere_cast`, `overlap_sphere`...).
    Script,
    /// Rust game code (`editor_physics::PhysicsQueries`).
    Game,
    /// The Physics Debugger's own cast (Scene view click, its panel, `editor.physics_debug_query`).
    Debugger,
}

impl QuerySource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Game => "game",
            Self::Debugger => "debugger",
        }
    }
}

/// One hit of a recorded query.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecordedHit {
    pub entity: Entity,
    pub body: Option<Entity>,
    pub point: Vec3,
    pub normal: Vec3,
    pub distance: f32,
}

impl From<&QueryHit> for RecordedHit {
    fn from(h: &QueryHit) -> Self {
        Self { entity: h.entity, body: h.body, point: h.point, normal: h.normal, distance: h.distance }
    }
}

/// A query as the Scene view draws it: what was cast (or tested) where, and
/// what it found.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryRecord {
    /// None: a ray from `origin`. Some: the shape where it started (an
    /// overlap: where it tested).
    pub shape: Option<QueryShape>,
    pub origin: Vec3,
    /// The unit direction of a ray or cast; None for an overlap.
    pub direction: Option<Vec3>,
    pub max_distance: f32,
    /// What a ray or cast hit, nearest first.
    pub hits: Vec<RecordedHit>,
    /// What an overlap found.
    pub overlapped: Vec<Entity>,
    pub source: QuerySource,
}

impl QueryRecord {
    pub fn ray(origin: Vec3, dir: Vec3, max_distance: f32, hits: &[QueryHit], source: QuerySource) -> Self {
        Self {
            shape: None,
            origin,
            direction: Some(dir.normalize_or_zero()),
            max_distance,
            hits: hits.iter().map(RecordedHit::from).collect(),
            overlapped: Vec::new(),
            source,
        }
    }

    pub fn cast(shape: &QueryShape, dir: Vec3, max_distance: f32, hits: &[QueryHit], source: QuerySource) -> Self {
        Self {
            shape: Some(*shape),
            origin: shape.pose().0,
            direction: Some(dir.normalize_or_zero()),
            max_distance,
            hits: hits.iter().map(RecordedHit::from).collect(),
            overlapped: Vec::new(),
            source,
        }
    }

    pub fn overlap(shape: &QueryShape, found: &[Entity], source: QuerySource) -> Self {
        Self {
            shape: Some(*shape),
            origin: shape.pose().0,
            direction: None,
            max_distance: 0.0,
            hits: Vec::new(),
            overlapped: found.to_vec(),
            source,
        }
    }

    /// It found something.
    pub fn hit(&self) -> bool {
        !self.hits.is_empty() || !self.overlapped.is_empty()
    }

    /// What kind of query it was: `ray`, `sphere_cast`, `overlap_box`...
    pub fn kind(&self) -> String {
        let shape = match self.shape {
            None => return "ray".into(),
            Some(QueryShape::Sphere { .. }) => "sphere",
            Some(QueryShape::Box { .. }) => "box",
            Some(QueryShape::Capsule { .. }) => "capsule",
        };
        if self.direction.is_some() { format!("{shape}_cast") } else { format!("overlap_{shape}") }
    }
}

/// The queries scripts and game code make, recorded while the Physics
/// Debugger's "Show script queries" is on, for the Scene view to draw for
/// [`frames`](Self::frames) frames (Unity's Physics Debugger ▸ Queries).
///
/// Recording is explicit: each query function calls [`record`](Self::record)
/// (a no-op while off). Queries arrive in `incoming` from any system (a
/// shared `Res` and a lock, so game systems keep running in parallel); the
/// Scene view's drawer takes them in once a frame ([`next_frame`](Self::next_frame)).
#[derive(Resource, Debug)]
pub struct PhysicsQueryLog {
    enabled: bool,
    /// How many frames a query stays drawn.
    pub frames: u32,
    /// At most this many queries are kept (drawn and waiting).
    pub capacity: usize,
    incoming: Mutex<Vec<QueryRecord>>,
    /// (the frame it arrived in, the query), oldest first.
    shown: VecDeque<(u64, QueryRecord)>,
    frame: u64,
    /// Queries left out because the buffer was full, since it was switched on.
    pub dropped: u64,
}

impl Default for PhysicsQueryLog {
    fn default() -> Self {
        Self {
            enabled: false,
            frames: 30,
            capacity: 512,
            incoming: Mutex::new(Vec::new()),
            shown: VecDeque::new(),
            frame: 0,
            dropped: 0,
        }
    }
}

impl PhysicsQueryLog {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Switch recording on or off (off forgets what was recorded).
    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        if !on {
            self.incoming.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
            self.shown.clear();
            self.dropped = 0;
        }
    }

    /// Record a query (built only while recording is on).
    pub fn record(&self, make: impl FnOnce() -> QueryRecord) {
        if !self.enabled {
            return;
        }
        let mut incoming = self.incoming.lock().unwrap_or_else(|e| e.into_inner());
        if incoming.len() < self.capacity {
            incoming.push(make());
        }
    }

    /// Record several (a frame of a script's queries).
    pub fn record_all(&mut self, records: Vec<QueryRecord>) {
        if !self.enabled {
            return;
        }
        let capacity = self.capacity;
        let incoming = self.incoming.get_mut().unwrap_or_else(|e| e.into_inner());
        let room = capacity.saturating_sub(incoming.len());
        self.dropped += records.len().saturating_sub(room) as u64;
        incoming.extend(records.into_iter().take(room));
    }

    /// A new frame (the drawer calls it once a frame): this frame's queries
    /// join the shown ones, and those shown for `frames` frames go.
    pub fn next_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        let arrived = std::mem::take(self.incoming.get_mut().unwrap_or_else(|e| e.into_inner()));
        self.shown.extend(arrived.into_iter().map(|r| (frame, r)));
        let frames = u64::from(self.frames.max(1));
        while self.shown.front().is_some_and(|(at, _)| frame - at >= frames) {
            self.shown.pop_front();
        }
        while self.shown.len() > self.capacity {
            self.shown.pop_front();
            self.dropped += 1;
        }
    }

    /// The queries to draw, oldest first, with how many frames ago each arrived.
    pub fn shown(&self) -> impl Iterator<Item = (u64, &QueryRecord)> {
        self.shown.iter().map(move |(at, r)| (self.frame - at, r))
    }

    pub fn shown_count(&self) -> usize {
        self.shown.len()
    }
}

/// The debugger's cast shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DebugCastShape {
    #[default]
    Ray,
    Sphere,
    Box,
    Capsule,
}

impl DebugCastShape {
    pub const ALL: [DebugCastShape; 4] = [DebugCastShape::Ray, DebugCastShape::Sphere, DebugCastShape::Box, DebugCastShape::Capsule];

    pub fn key(self) -> &'static str {
        match self {
            Self::Ray => "ray",
            Self::Sphere => "sphere",
            Self::Box => "box",
            Self::Capsule => "capsule",
        }
    }

    pub fn parse(name: &str) -> Result<Self, String> {
        let n = name.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|s| s.key() == n).ok_or_else(|| format!("unknown shape '{name}' (ray, sphere, box or capsule)"))
    }
}

/// The Physics Debugger's own query (Unity's Physics Debugger ▸ Queries):
/// a ray or shape cast from the Scene view (a click, a drag for the
/// direction), the panel's numbers or `editor.physics_debug_query`. Its
/// result stays drawn until the next cast or Clear.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct PhysicsDebugCast {
    pub shape: DebugCastShape,
    /// Sphere and capsule radius.
    pub radius: f32,
    /// Box half size.
    pub half_extents: Vec3,
    /// Box rotation, Euler degrees (pitch, yaw, roll; applied Y, X, Z).
    pub rotation: Vec3,
    /// Capsule: the distance between its end spheres' centers (it stands
    /// upright, centered on the origin).
    pub height: f32,
    pub origin: Vec3,
    pub direction: Vec3,
    pub max_distance: f32,
    /// Every hit (Unity's `*All`), not just the nearest.
    pub all: bool,
    pub layers: QueryLayers,
    pub triggers: QueryTriggers,
    /// The last cast and what it hit.
    pub result: Option<QueryRecord>,
}

impl Default for PhysicsDebugCast {
    fn default() -> Self {
        Self {
            shape: DebugCastShape::Ray,
            radius: 0.5,
            half_extents: Vec3::splat(0.5),
            rotation: Vec3::ZERO,
            height: 1.0,
            origin: Vec3::new(0.0, 5.0, 0.0),
            direction: Vec3::NEG_Y,
            max_distance: 100.0,
            all: true,
            layers: QueryLayers::Default,
            triggers: QueryTriggers::UseGlobal,
            result: None,
        }
    }
}

impl PhysicsDebugCast {
    /// The shape at `origin` (None: a ray).
    pub fn query_shape(&self, origin: Vec3) -> Option<QueryShape> {
        let r = self.radius.abs().max(1e-3);
        match self.shape {
            DebugCastShape::Ray => None,
            DebugCastShape::Sphere => Some(QueryShape::Sphere { center: origin, radius: r }),
            DebugCastShape::Box => {
                let d = self.rotation;
                let rotation = Quat::from_euler(EulerRot::YXZ, d.y.to_radians(), d.x.to_radians(), d.z.to_radians());
                Some(QueryShape::Box { center: origin, half_extents: self.half_extents.abs().max(Vec3::splat(1e-3)), rotation })
            }
            DebugCastShape::Capsule => {
                let half = Vec3::Y * (self.height.max(0.0) * 0.5);
                Some(QueryShape::Capsule { a: origin - half, b: origin + half, radius: r })
            }
        }
    }

    /// How far the shape reaches from its center (to start a cast off a surface).
    pub fn reach(&self) -> f32 {
        match self.shape {
            DebugCastShape::Ray => 0.0,
            DebugCastShape::Sphere => self.radius.abs(),
            DebugCastShape::Box => self.half_extents.abs().length(),
            DebugCastShape::Capsule => self.radius.abs() + self.height.max(0.0) * 0.5,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_combine() {
        let mut s = PhysicsDebugSettings::default();
        assert!(s.shows(DebugBodyKind::Dynamic, true, true));
        s.show_triggers = false;
        assert!(!s.shows(DebugBodyKind::Static, true, false));
        assert!(s.shows(DebugBodyKind::Static, false, false));
        s.show_sleeping = false;
        assert!(!s.shows(DebugBodyKind::Dynamic, false, true));
        s.show_colliders = false;
        assert!(!s.shows(DebugBodyKind::Dynamic, false, false));
    }

    #[test]
    fn pushes_by_unitys_names() {
        assert_eq!(BodyPush::impulse(Vec3::Y), BodyPush::Force { vector: Vec3::Y, mode: ForceMode::Impulse, relative: false, at_point: None });
        assert_eq!(
            BodyPush::force(Vec3::X, ForceMode::Acceleration).relative(),
            BodyPush::Force { vector: Vec3::X, mode: ForceMode::Acceleration, relative: true, at_point: None }
        );
        assert_eq!(BodyPush::torque(Vec3::Z, ForceMode::Force).relative(), BodyPush::Torque { vector: Vec3::Z, mode: ForceMode::Force, relative: true });
        let at = BodyPush::at_position(Vec3::X, Vec3::ONE, ForceMode::Force);
        assert_eq!(at.clone().relative(), at, "a force at a world point stays in world space");
        assert_eq!(
            BodyPush::explosion(10.0, Vec3::ZERO, 5.0, 1.0, ForceMode::Impulse),
            BodyPush::Explosion { force: 10.0, center: Vec3::ZERO, radius: 5.0, upwards_modifier: 1.0, mode: ForceMode::Impulse }
        );
    }

    #[test]
    fn force_modes_scale_like_unitys() {
        let (v, mass, dt) = (Vec3::new(4.0, 0.0, 0.0), 2.0, 0.5);
        // Force: F·dt/m; Acceleration: a·dt (mass ignored); Impulse: J/m; VelocityChange: Δv.
        assert_eq!(ForceMode::Force.velocity_change(v, mass, dt), Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(ForceMode::Acceleration.velocity_change(v, mass, dt), Vec3::new(2.0, 0.0, 0.0));
        assert_eq!(ForceMode::Impulse.velocity_change(v, mass, dt), Vec3::new(2.0, 0.0, 0.0));
        assert_eq!(ForceMode::VelocityChange.velocity_change(v, mass, dt), v);
        // A heavier body: only the mass-dependent modes change.
        assert_eq!(ForceMode::Impulse.velocity_change(v, 4.0, dt), Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(ForceMode::VelocityChange.velocity_change(v, 4.0, dt), v);
        assert_eq!(ForceMode::parse("VelocityChange").unwrap(), ForceMode::VelocityChange);
        assert_eq!(ForceMode::parse("velocity_change").unwrap(), ForceMode::VelocityChange);
        assert_eq!(ForceMode::parse(" Impulse ").unwrap(), ForceMode::Impulse);
        assert!(ForceMode::parse("shove").unwrap_err().contains("velocity_change"));
        assert!(ForceMode::Impulse.is_instant() && !ForceMode::Force.is_instant());
    }

    #[test]
    fn explosions_push_away_and_fall_off() {
        let center = Vec3::ZERO;
        // Halfway out: half the force, straight away from the center.
        let f = explosion_force(Vec3::new(5.0, 0.0, 0.0), center, 100.0, 10.0, 0.0);
        assert!(f.distance(Vec3::new(50.0, 0.0, 0.0)) < 1e-4, "{f}");
        // Near the center: almost all of it; outside the radius: nothing.
        assert!((explosion_force(Vec3::new(0.0, 0.0, 1.0), center, 100.0, 10.0, 0.0).length() - 90.0).abs() < 1e-3);
        assert_eq!(explosion_force(Vec3::new(11.0, 0.0, 0.0), center, 100.0, 10.0, 0.0), Vec3::ZERO);
        // Radius 0: the full force at any distance.
        assert!((explosion_force(Vec3::new(50.0, 0.0, 0.0), center, 100.0, 0.0, 0.0).length() - 100.0).abs() < 1e-3);
        // The upwards modifier tilts the push up without changing the falloff.
        let lifted = explosion_force(Vec3::new(5.0, 0.0, 0.0), center, 100.0, 10.0, 5.0);
        assert!(lifted.y > 0.0 && (lifted.length() - 50.0).abs() < 1e-3, "{lifted}");
        assert!((lifted.normalize() - Vec3::new(1.0, 1.0, 0.0).normalize()).length() < 1e-4);
        // At the center: up.
        assert_eq!(explosion_force(center, center, 10.0, 0.0, 0.0), Vec3::Y * 10.0);
    }

    #[test]
    fn the_query_log_records_only_while_on_and_forgets_after_its_frames() {
        let mut log = PhysicsQueryLog { frames: 2, capacity: 3, ..default() };
        let ray = || QueryRecord::ray(Vec3::ZERO, Vec3::X, 10.0, &[], QuerySource::Game);
        log.record(ray);
        log.next_frame();
        assert_eq!(log.shown_count(), 0, "off: nothing recorded");
        log.set_enabled(true);
        log.record(ray);
        log.record_all(vec![ray(), ray(), ray()]);
        assert_eq!(log.dropped, 1, "the buffer holds 3");
        log.next_frame();
        assert_eq!(log.shown_count(), 3);
        assert!(log.shown().all(|(age, r)| age == 0 && r.kind() == "ray" && !r.hit()));
        log.next_frame();
        assert_eq!(log.shown_count(), 3, "still drawn the next frame");
        log.next_frame();
        assert_eq!(log.shown_count(), 0, "gone after 2 frames");
        log.record(ray);
        log.set_enabled(false);
        log.next_frame();
        assert_eq!(log.shown_count(), 0, "off forgets the waiting ones");
    }

    #[test]
    fn the_debug_cast_builds_its_shape() {
        let mut c = PhysicsDebugCast::default();
        assert_eq!(c.query_shape(Vec3::ZERO), None, "a ray");
        c.shape = DebugCastShape::Capsule;
        c.radius = 0.25;
        c.height = 2.0;
        let Some(QueryShape::Capsule { a, b, radius }) = c.query_shape(Vec3::new(1.0, 2.0, 3.0)) else { panic!() };
        assert_eq!((a, b, radius), (Vec3::new(1.0, 1.0, 3.0), Vec3::new(1.0, 3.0, 3.0), 0.25));
        c.shape = DebugCastShape::Box;
        c.rotation = Vec3::new(0.0, 90.0, 0.0);
        let Some(QueryShape::Box { rotation, .. }) = c.query_shape(Vec3::ZERO) else { panic!() };
        assert!((rotation * Vec3::X).distance(Vec3::NEG_Z) < 1e-5, "yaw 90 turns +X to -Z");
        let cast = QueryRecord::cast(&c.query_shape(Vec3::ZERO).unwrap(), Vec3::X * 3.0, 5.0, &[], QuerySource::Debugger);
        assert_eq!(cast.kind(), "box_cast");
        assert_eq!(cast.direction, Some(Vec3::X));
        assert_eq!(DebugCastShape::parse("Sphere").unwrap(), DebugCastShape::Sphere);
    }
}
