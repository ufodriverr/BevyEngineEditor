//! Requests to a game's camera rig: the `ThirdPersonCamera` (in
//! `editor_physics`) turns, aims and cuts when game code, a script or an
//! input action asks it to. The type lives here so every plugin can send it
//! (scripts go through `editor_gameplay`, which has no physics).
//!
//! ```ignore
//! fn after_respawn(mut rig: MessageWriter<CameraRigRequest>, spawn: Transform) {
//!     // Face the spawn point's way at once (no glide across the map).
//!     rig.write(CameraRigRequest::all(CameraRigAction::Cut));
//!     rig.write(CameraRigRequest::all(CameraRigAction::Face(spawn.forward().as_vec3())));
//! }
//! ```

use bevy::prelude::*;

/// What to do with the camera rig.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CameraRigAction {
    /// Aim mode on or off: the rig blends to its aim field of view, distance,
    /// shoulder offset and mouse sensitivity (and back) over its blend time.
    /// Send it when aiming starts and stops (or every frame with the current
    /// value); the latest request wins.
    Aim(bool),
    /// Look along this world direction: yaw and pitch both (pitch within the
    /// rig's limits). A zero direction is ignored.
    Look(Vec3),
    /// Turn to face this world direction on the ground (yaw only; the pitch
    /// stays). A vertical or zero direction is ignored.
    Face(Vec3),
    /// Back to how Play started: behind the target at the start pitch and
    /// distance, no aim, and no damping this frame.
    Reset,
    /// The target was teleported (a respawn): jump to it this frame instead
    /// of easing across (Cinemachine's `OnTargetObjectWarped`).
    Cut,
}

/// A request to the camera rig on `camera`, or on every rig when `camera` is
/// `None`. Handled the next time the rig updates (the same frame when sent
/// before `PhysicsSetupSystems::Characters`, else the next one).
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct CameraRigRequest {
    pub camera: Option<Entity>,
    pub action: CameraRigAction,
}

impl CameraRigRequest {
    /// For every camera rig in the scene.
    pub fn all(action: CameraRigAction) -> Self {
        Self { camera: None, action }
    }

    /// For the rig on this camera entity.
    pub fn on(camera: Entity, action: CameraRigAction) -> Self {
        Self { camera: Some(camera), action }
    }

    /// Whether this request is for the rig on `camera`.
    pub fn is_for(&self, camera: Entity) -> bool {
        self.camera.is_none_or(|c| c == camera)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_name_one_rig_or_all() {
        let (a, b) = (Entity::from_raw_u32(3).unwrap(), Entity::from_raw_u32(4).unwrap());
        assert!(CameraRigRequest::all(CameraRigAction::Cut).is_for(a));
        assert!(CameraRigRequest::on(a, CameraRigAction::Aim(true)).is_for(a));
        assert!(!CameraRigRequest::on(a, CameraRigAction::Aim(true)).is_for(b));
    }
}
