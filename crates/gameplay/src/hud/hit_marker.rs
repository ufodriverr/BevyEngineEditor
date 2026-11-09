//! [`HudHitMarker`]: an X round the crosshair that flashes when a shot lands.

use bevy::prelude::*;
use bevy::ui::UiTransform;
use editor_runtime::SimulationState;
use editor_scripting::ScriptEvent;

use super::{HudAnchor, HudElement, HudUi};
use crate::{EventTarget, GameplaySystems, event_target, event_vec3};

/// A hit marker: four short ticks in an X round a point (the crosshair),
/// hidden until a [`ShowHitMarker`] message (or a script's `hit_marker()`)
/// flashes it; it then fades out over `duration`. Drawn over the game
/// camera's view while the game is playing.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
// Saved scenes name the HUD types by this path.
#[type_path = "editor_gameplay::hud"]
pub struct HudHitMarker {
    /// Length of each tick, logical pixels.
    pub size: f32,
    /// Width of each tick, logical pixels.
    pub thickness: f32,
    /// From the centre to where each tick starts, logical pixels.
    pub gap: f32,
    pub color: Color,
    /// Seconds it shows after a hit, fading out.
    pub duration: f32,
    /// Where on the screen it sits (the crosshair's place: Center).
    pub anchor: HudAnchor,
    /// Anchored: pixels from the anchored screen edges; on a centred axis,
    /// from the centre (x right, y up). Following: pixels from the object's
    /// point on screen (x right, y up).
    pub offset: Vec2,
    /// `Name` of the game camera to draw on. Empty = the primary game camera.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub camera: String,
    /// `Name` of a world object to follow. Empty = anchored to the screen.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub follow: String,
    /// Following: world units added to the followed object's position.
    pub world_offset: Vec3,
}

impl Default for HudHitMarker {
    fn default() -> Self {
        Self {
            size: 9.0,
            thickness: 2.0,
            gap: 5.0,
            color: Color::WHITE,
            duration: 0.25,
            anchor: HudAnchor::Center,
            offset: Vec2::ZERO,
            camera: String::new(),
            follow: String::new(),
            world_offset: Vec3::ZERO,
        }
    }
}

/// Flash hit markers: the one on `marker`, or every [`HudHitMarker`] when it
/// is `None`.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct ShowHitMarker {
    pub marker: Option<Entity>,
    /// This flash's colour (red for a critical hit); `None`: the marker's own.
    pub color: Option<Color>,
}

impl ShowHitMarker {
    /// Every hit marker, in its own colour.
    pub fn all() -> Self {
        Self { marker: None, color: None }
    }

    /// This flash in another colour.
    pub fn with_color(self, color: Color) -> Self {
        Self { color: Some(color), ..self }
    }
}

/// Runtime: a hit marker showing (on its object), fading out.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct HitMarkerFlash {
    /// Seconds left.
    pub left: f32,
    pub duration: f32,
    pub color: Color,
}

/// The side of the square box holding the ticks.
pub fn hit_marker_box(size: f32, gap: f32) -> f32 {
    2.0 * (gap.max(0.0) + size.max(0.0))
}

/// The four ticks in a [`hit_marker_box`]: each one's top-left corner
/// before it turns (pixels from the box's top left) and its clockwise turn
/// in degrees. Their middles lie on the diagonals, `gap + size / 2` from the
/// box's centre.
pub fn hit_marker_ticks(size: f32, thickness: f32, gap: f32) -> [(Vec2, f32); 4] {
    let (size, gap) = (size.max(0.0), gap.max(0.0));
    let half = hit_marker_box(size, gap) * 0.5;
    let d = (gap + size * 0.5) * std::f32::consts::FRAC_1_SQRT_2;
    // Screen y points down: the top-left and bottom-right ticks turn
    // clockwise, the other two the other way.
    [(-1.0, -1.0, 45.0), (1.0, -1.0, -45.0), (1.0, 1.0, 45.0), (-1.0, 1.0, -45.0)].map(|(sx, sy, degrees)| {
        let middle = Vec2::new(half + sx * d, half + sy * d);
        (middle - Vec2::new(size, thickness.max(0.0)) * 0.5, degrees)
    })
}

/// Opacity with `left` of `duration` seconds to go.
pub fn hit_marker_alpha(left: f32, duration: f32) -> f32 {
    if duration <= 0.0 { 0.0 } else { (left / duration).clamp(0.0, 1.0) }
}

impl HudHitMarker {
    fn frame(&self) -> Node {
        let side = Val::Px(hit_marker_box(self.size, self.gap));
        Node { width: side, height: side, ..default() }
    }

    fn spawn_ticks(&self, commands: &mut Commands, content: Entity) {
        for (corner, degrees) in hit_marker_ticks(self.size, self.thickness, self.gap) {
            let tick = commands
                .spawn((
                    Name::new("Hit marker tick"),
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(corner.x),
                        top: Val::Px(corner.y),
                        width: Val::Px(self.size.max(0.0)),
                        height: Val::Px(self.thickness.max(0.0)),
                        ..default()
                    },
                    UiTransform::from_rotation(Rot2::degrees(degrees)),
                    BackgroundColor(self.color),
                ))
                .id();
            commands.entity(content).add_child(tick);
        }
    }
}

impl HudElement for HudHitMarker {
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
        // Hidden until a hit flashes it.
        let content = commands.spawn((Name::new(format!("{label} (HUD hit marker)")), self.frame(), Visibility::Hidden)).id();
        self.spawn_ticks(commands, content);
        content
    }

    fn update_content(&self, commands: &mut Commands, _: &AssetServer, content: Entity, _: &Query<&Children>) {
        commands.entity(content).insert(self.frame()).despawn_children();
        self.spawn_ticks(commands, content);
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_message::<ShowHitMarker>()
        .add_systems(Update, hit_marker_events.in_set(GameplaySystems::ScriptEvents))
        .add_systems(
            Update,
            (show_hit_markers, fade_hit_markers)
                .chain()
                .after(GameplaySystems::ScriptEvents)
                .after(super::update_hud::<HudHitMarker>)
                .run_if(not(in_state(SimulationState::Editing))),
        );
}

/// Script event `hit_marker` (data: nothing for every marker, a name or an
/// entity, or `#{ target, color: [r, g, b] }`).
fn hit_marker_events(
    mut events: MessageReader<ScriptEvent>,
    mut show: MessageWriter<ShowHitMarker>,
    markers: Query<(Entity, Option<&Name>), With<HudHitMarker>>,
) {
    for ev in events.read().filter(|ev| ev.name == "hit_marker") {
        let color = event_vec3(&ev.data, "color").map(|c| Color::srgb(c.x, c.y, c.z));
        let target: Option<EventTarget> = event_target(&ev.data);
        match target {
            None => {
                show.write(ShowHitMarker { marker: None, color });
            }
            Some(target) => {
                let mut found = false;
                for (e, _) in markers.iter().filter(|(e, n)| target.matches(*e, *n)) {
                    found = true;
                    show.write(ShowHitMarker { marker: Some(e), color });
                }
                if !found {
                    warn_once!("hit_marker: no HudHitMarker {target}");
                }
            }
        }
    }
}

/// Requests → markers showing at full strength.
fn show_hit_markers(
    mut commands: Commands,
    mut requests: MessageReader<ShowHitMarker>,
    markers: Query<(Entity, &HudHitMarker, &HudUi<HudHitMarker>)>,
) {
    for r in requests.read() {
        for (e, marker, ui) in markers.iter().filter(|(e, _, _)| r.marker.is_none_or(|m| m == *e)) {
            let duration = marker.duration.max(0.0);
            commands.entity(e).insert(HitMarkerFlash { left: duration, duration, color: r.color.unwrap_or(marker.color) });
            commands.entity(ui.content).insert(Visibility::Inherited);
        }
    }
}

/// Showing markers fade out; at the end they hide and the flash goes (no
/// work while none shows).
fn fade_hit_markers(
    mut commands: Commands,
    time: Res<Time>,
    mut flashes: Query<(Entity, &mut HitMarkerFlash, &HudUi<HudHitMarker>)>,
    children: Query<&Children>,
    mut ticks: Query<&mut BackgroundColor>,
) {
    for (e, mut flash, ui) in &mut flashes {
        if flash.left <= 0.0 {
            commands.entity(ui.content).insert(Visibility::Hidden);
            commands.entity(e).remove::<HitMarkerFlash>();
            continue;
        }
        let color = flash.color.with_alpha(flash.color.alpha() * hit_marker_alpha(flash.left, flash.duration));
        for tick in children.get(ui.content).into_iter().flatten() {
            if let Ok(mut back) = ticks.get_mut(*tick) {
                back.0 = color;
            }
        }
        flash.left -= time.delta_secs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_sit_on_the_diagonals_round_the_centre() {
        let (size, thickness, gap) = (10.0, 2.0, 6.0);
        let side = hit_marker_box(size, gap);
        assert_eq!(side, 32.0);
        let centre = Vec2::splat(side / 2.0);
        let ticks = hit_marker_ticks(size, thickness, gap);
        for (corner, degrees) in ticks {
            let middle = corner + Vec2::new(size, thickness) / 2.0;
            let from_centre = middle - centre;
            assert!((from_centre.length() - (gap + size / 2.0)).abs() < 1e-4, "{from_centre}");
            assert!((from_centre.x.abs() - from_centre.y.abs()).abs() < 1e-4, "on a diagonal");
            // Each tick points along its diagonal (away from the centre).
            let along = Vec2::from_angle(degrees.to_radians());
            assert!(along.dot(from_centre.normalize()).abs() > 0.999, "{degrees} {from_centre}");
        }
        // One tick per corner.
        let quadrants: Vec<(bool, bool)> = ticks.iter().map(|(c, _)| (c.x + size / 2.0 > side / 2.0, c.y + 1.0 > side / 2.0)).collect();
        assert_eq!(quadrants, vec![(false, false), (true, false), (true, true), (false, true)]);
    }

    #[test]
    fn a_flash_fades_out_over_its_duration() {
        assert_eq!(hit_marker_alpha(0.25, 0.25), 1.0);
        assert!((hit_marker_alpha(0.1, 0.2) - 0.5).abs() < 1e-6);
        assert_eq!(hit_marker_alpha(-0.01, 0.25), 0.0);
        assert_eq!(hit_marker_alpha(0.1, 0.0), 0.0);
        let red = Color::srgb(1.0, 0.2, 0.2);
        assert_eq!(ShowHitMarker::all().with_color(red), ShowHitMarker { marker: None, color: Some(red) });
    }
}
