//! The Physics Debugger's contract (Unity's Window ▸ Analysis ▸ Physics
//! Debugger). The physics crate fills it in; the editor reads it without
//! depending on the physics crate:
//! - [`PhysicsDebugSettings`]: what the Scene view draws (colliders by kind,
//!   contacts).
//! - [`PhysicsDebugQueries`]: one-shot systems the editor runs when it wants
//!   numbers (the debugger panel as it draws, `editor.physics_debug`), so
//!   nothing is measured while nobody looks.

use bevy::ecs::system::SystemId;
use bevy::prelude::*;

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
}
