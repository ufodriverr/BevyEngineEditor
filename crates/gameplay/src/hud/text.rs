//! [`HudText`]: text on the screen.

use bevy::prelude::*;
use bevy::text::FontSize;

use super::{HudAnchor, HudElement};

/// Text on the screen (score, title, hints, a name plate…), drawn over the
/// game camera's view while the game is playing. Scripts change it with
/// `set_text("Name", text)`.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
// Saved scenes name the type by this path (it lived in `hud.rs`).
#[type_path = "editor_gameplay::hud"]
pub struct HudText {
    pub text: String,
    /// Logical pixels.
    pub font_size: f32,
    pub color: Color,
    /// Where on the screen the text sits.
    pub anchor: HudAnchor,
    /// Anchored: pixels from the anchored screen edges (x from left/right, y
    /// from top/bottom); on a centred axis, from the centre (x right, y up).
    /// Following: pixels from the object's point on screen (x right, y up).
    pub offset: Vec2,
    /// Draw a soft drop shadow behind the text.
    pub shadow: bool,
    /// `Name` of the game camera to draw on. Empty = the primary game camera.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub camera: String,
    /// `Name` of a world object to follow (centred on its point on screen,
    /// moved by `offset`). Empty = anchored to the screen.
    #[reflect(default)]
    #[reflect(@editor_runtime::AssetField::Object)]
    pub follow: String,
    /// Following: world units added to the followed object's position (a bar
    /// over a head: (0, 2.2, 0) for a character whose origin is at its feet).
    #[reflect(default)]
    pub world_offset: Vec3,
}

impl Default for HudText {
    fn default() -> Self {
        Self {
            text: "Text".into(),
            font_size: 24.0,
            color: Color::WHITE,
            anchor: HudAnchor::TopLeft,
            offset: Vec2::new(16.0, 16.0),
            shadow: true,
            camera: String::new(),
            follow: String::new(),
            world_offset: Vec3::ZERO,
        }
    }
}

impl HudText {
    fn justify(&self) -> Justify {
        if !self.follow.trim().is_empty() {
            return Justify::Center;
        }
        match self.anchor.axes().0 {
            -1 => Justify::Left,
            0 => Justify::Center,
            _ => Justify::Right,
        }
    }

    fn look(&self) -> (Text, TextFont, TextColor, TextLayout) {
        (
            Text::new(self.text.clone()),
            TextFont::from_font_size(FontSize::Px(self.font_size.max(1.0))),
            TextColor(self.color),
            TextLayout::justify(self.justify()),
        )
    }
}

const SHADOW: TextShadow = TextShadow { offset: Vec2::splat(2.0), color: Color::srgba(0.0, 0.0, 0.0, 0.7) };

impl HudElement for HudText {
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
        let mut text = commands.spawn((Name::new(format!("{label} (HUD text)")), self.look()));
        if self.shadow {
            text.insert(SHADOW);
        }
        text.id()
    }

    fn update_content(&self, commands: &mut Commands, _: &AssetServer, content: Entity, _: &Query<&Children>) {
        let mut text = commands.entity(content);
        text.insert(self.look());
        if self.shadow {
            text.insert(SHADOW);
        } else {
            text.remove::<TextShadow>();
        }
    }
}
