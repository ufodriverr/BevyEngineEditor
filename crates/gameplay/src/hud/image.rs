//! [`HudImage`]: an image on the screen.

use bevy::prelude::*;

use super::{HudAnchor, HudElement};

/// An image on the screen (an icon, a crosshair, a portrait, a key prompt),
/// drawn over the game camera's view while the game is playing.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
// Saved scenes name the type by this path (it lived in `hud.rs`).
#[type_path = "editor_gameplay::hud"]
pub struct HudImage {
    /// Asset path, e.g. "ui/heart.png" (drop one from the Assets panel).
    /// Empty = a plain rectangle of `color`.
    #[reflect(@editor_runtime::AssetField::Image)]
    pub image: String,
    /// Size in logical pixels; [0, 0] = the image's own size.
    pub size: Vec2,
    /// Tint (the rectangle's colour without an image).
    pub color: Color,
    /// Where on the screen the image sits.
    pub anchor: HudAnchor,
    /// Anchored: pixels from the anchored screen edges (x from left/right, y
    /// from top/bottom); on a centred axis, from the centre (x right, y up).
    /// Following: pixels from the object's point on screen (x right, y up).
    pub offset: Vec2,
    /// `Name` of the game camera to draw on. Empty = the primary game camera.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub camera: String,
    /// `Name` of a world object to follow (a marker over a target). Empty =
    /// anchored to the screen.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub follow: String,
    /// Following: world units added to the followed object's position (a bar
    /// over a head: (0, 2.2, 0) for a character whose origin is at its feet).
    #[reflect(default)]
    pub world_offset: Vec3,
}

impl Default for HudImage {
    fn default() -> Self {
        Self {
            image: String::new(),
            size: Vec2::new(64.0, 64.0),
            color: Color::WHITE,
            anchor: HudAnchor::TopLeft,
            offset: Vec2::new(16.0, 16.0),
            camera: String::new(),
            follow: String::new(),
            world_offset: Vec3::ZERO,
        }
    }
}

impl HudImage {
    fn look(&self, assets: &AssetServer) -> (ImageNode, Node) {
        let path = self.image.trim();
        // The default handle is Bevy's white pixel: a plain rectangle.
        let image = if path.is_empty() { Handle::default() } else { assets.load(path.to_string()) };
        let px = |v: f32| if self.size == Vec2::ZERO { Val::Auto } else { Val::Px(v.max(0.0)) };
        (ImageNode::new(image).with_color(self.color), Node { width: px(self.size.x), height: px(self.size.y), ..default() })
    }
}

impl HudElement for HudImage {
    fn anchor(&self) -> HudAnchor {
        self.anchor
    }
    fn offset(&self) -> Vec2 {
        self.offset
    }
    fn camera(&self) -> &str {
        &self.camera
    }
    fn follow(&self) -> &str {
        &self.follow
    }
    fn world_offset(&self) -> Vec3 {
        self.world_offset
    }

    fn spawn_content(&self, commands: &mut Commands, assets: &AssetServer, label: &str) -> Entity {
        commands.spawn((Name::new(format!("{label} (HUD image)")), self.look(assets))).id()
    }

    fn update_content(&self, commands: &mut Commands, assets: &AssetServer, content: Entity, _: &Query<&Children>) {
        commands.entity(content).insert(self.look(assets));
    }
}
