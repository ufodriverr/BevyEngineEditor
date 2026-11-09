//! Property clips (`*.anim.ron`): Unity's Animation clips made in the
//! Animation window. A clip animates any field of an object and its
//! children (a door's rotation, a light's intensity, a UI image's colour, a
//! material parameter) with curves of keys, and can fire animation events.
//!
//! - [`clip`]: the file (tracks, keys with tangents, wrap mode, events),
//!   sampling (Hermite curves like Unity's) and the edits the editor makes.
//! - [`binding`]: tracks resolved to the fields they write, through
//!   reflection, once per root (not per frame).
//! - [`player`]: Unity's `Animation` component and the system that writes
//!   every playing clip (also the Animator's property-clip states).
//!
//! ```ron
//! (
//!     name: "door_open",
//!     length: 1.0,
//!     frame_rate: 60.0,
//!     wrap_mode: Once,
//!     tracks: [
//!         (component: "Transform", field: "rotation.y", keys: [(time: 0.0, value: 0.0), (time: 1.0, value: 90.0)]),
//!         (path: "Lamp", component: "PointLight", field: "intensity", keys: [(time: 0.0, value: 0.0), (time: 0.5, value: 800.0)]),
//!     ],
//!     events: [(time: 1.0, function: "DoorOpened")],
//! )
//! ```

use bevy::prelude::*;

use crate::scene::SceneAppExt;

pub mod binding;
pub mod clip;
pub mod player;

pub use binding::{Binding, BoundTrack, PoseRef, PropertyKind, RootBindings};
pub use clip::{ClipEvent, ClipKey, ClipTrack, PROPERTY_CLIP_EXTENSION, PropertyClip, PropertyClipAsset, PropertyClipLoader, TangentMode, WrapMode, is_property_clip, wrap_time};
pub use player::{Animation, AnimationLive, AnimationRuntime, AnimationWrapMode, ClipDrive, ClipPlayback, ClipPose, EventSpan, PropertyClipBindings, PropertyClipCommand, PropertyClipRequest};

pub(crate) fn build(app: &mut App) {
    app.init_asset::<PropertyClipAsset>()
        .init_asset_loader::<PropertyClipLoader>()
        .register_scene_component::<Animation>("Animation");
    player::build(app);
}
