//! [`HudBar`]: a bar on the screen (health, stamina, progress).

use bevy::prelude::*;

use super::{HudAnchor, HudElement};

/// A bar on the screen (health, stamina, a progress or loading bar), drawn
/// over the game camera's view while the game is playing: `background`,
/// filled from the left up to `value` (0..1) with `fill`. Scripts change it
/// with `set_bar("HpBar", hp / max_hp)`.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
// Saved scenes name the type by this path (it lived in `hud.rs`).
#[type_path = "editor_gameplay::hud"]
pub struct HudBar {
    /// How full, 0..1.
    pub value: f32,
    /// Width and height in logical pixels.
    pub size: Vec2,
    pub fill: Color,
    pub background: Color,
    /// Where on the screen the bar sits.
    pub anchor: HudAnchor,
    /// Anchored: pixels from the anchored screen edges (x from left/right, y
    /// from top/bottom); on a centred axis, from the centre (x right, y up).
    /// Following: pixels from the object's point on screen (x right, y up).
    pub offset: Vec2,
    /// `Name` of the game camera to draw on. Empty = the primary game camera.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub camera: String,
    /// `Name` of a world object to follow (a health bar over a head).
    /// Empty = anchored to the screen.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub follow: String,
    /// Following: world units added to the followed object's position (a bar
    /// over a head: (0, 2.2, 0) for a character whose origin is at its feet).
    #[reflect(default)]
    pub world_offset: Vec3,
}

impl Default for HudBar {
    fn default() -> Self {
        Self {
            value: 1.0,
            size: Vec2::new(200.0, 16.0),
            fill: Color::srgb(0.85, 0.2, 0.2),
            background: Color::srgba(0.0, 0.0, 0.0, 0.6),
            anchor: HudAnchor::TopLeft,
            offset: Vec2::new(16.0, 16.0),
            camera: String::new(),
            follow: String::new(),
            world_offset: Vec3::ZERO,
        }
    }
}

impl HudBar {
    fn back(&self) -> (Node, BackgroundColor) {
        let node = Node { width: Val::Px(self.size.x.max(0.0)), height: Val::Px(self.size.y.max(0.0)), ..default() };
        (node, BackgroundColor(self.background))
    }

    fn front(&self) -> (Node, BackgroundColor) {
        let node = Node { width: Val::Percent(self.value.clamp(0.0, 1.0) * 100.0), height: Val::Percent(100.0), ..default() };
        (node, BackgroundColor(self.fill))
    }
}

impl HudElement for HudBar {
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

    fn spawn_content(&self, commands: &mut Commands, _: &AssetServer, label: &str) -> Entity {
        let fill = commands.spawn((Name::new(format!("{label} (HUD bar fill)")), self.front())).id();
        commands.spawn((Name::new(format!("{label} (HUD bar)")), self.back())).add_child(fill).id()
    }

    fn update_content(&self, commands: &mut Commands, _: &AssetServer, content: Entity, children: &Query<&Children>) {
        commands.entity(content).insert(self.back());
        if let Some(fill) = children.get(content).ok().and_then(|c| c.first().copied()) {
            commands.entity(fill).insert(self.front());
        }
    }
}
