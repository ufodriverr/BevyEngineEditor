//! [`FloatingText`]: text that rises and fades at a world point (damage
//! numbers, "+10", "Blocked").

use bevy::prelude::*;
use bevy::text::FontSize;
use bevy::ui::UiTargetCamera;
use editor_runtime::{GameCamera, SimulationState};
use editor_scripting::ScriptEvent;

use super::{find_camera, follow_node, place_follow_node, ui_point};
use crate::{GameplaySystems, event_f32, event_str, event_vec3};

/// Show text at a world point that rises and fades out (a damage number).
/// Write it from game code (`MessageWriter<FloatingText>`) or call
/// `floating_text(position, text)` from a script; it lives for `duration`
/// seconds while the game is playing (there is no Unity built-in; this is
/// the usual world-space Canvas text).
#[derive(Message, Clone, Debug, PartialEq)]
pub struct FloatingText {
    /// World point it starts at.
    pub position: Vec3,
    pub text: String,
    pub color: Color,
    /// Logical pixels.
    pub font_size: f32,
    /// Seconds it shows (opaque for the first half, fading in the second).
    pub duration: f32,
    /// Pixels it rises on the screen over its life.
    pub rise: f32,
    /// `Name` of the game camera to draw on. Empty = the primary one.
    pub camera: String,
}

impl FloatingText {
    /// White, 26 px, 0.8 s, rising 50 px, on the primary camera.
    pub fn new(position: Vec3, text: impl Into<String>) -> Self {
        Self { position, text: text.into(), color: Color::WHITE, font_size: 26.0, duration: 0.8, rise: 50.0, camera: String::new() }
    }

    pub fn with_color(self, color: Color) -> Self {
        Self { color, ..self }
    }

    pub fn with_font_size(self, font_size: f32) -> Self {
        Self { font_size, ..self }
    }
}

/// Runtime: the UI root of a floating text (despawned when it ends, and on Stop).
#[derive(Component, Clone, Debug, PartialEq)]
pub struct FloatingTextUi {
    pub position: Vec3,
    /// Seconds since it appeared.
    pub age: f32,
    pub duration: f32,
    pub rise: f32,
    pub color: Color,
    /// The text node under the root.
    pub text: Entity,
}

/// Pixels risen and opacity `age` seconds into a floating text's life: it
/// rises fast and slows down, stays opaque for the first half and fades out
/// over the second.
pub fn floating_pose(age: f32, duration: f32, rise: f32) -> (f32, f32) {
    if duration <= 0.0 {
        return (rise, 0.0);
    }
    let t = (age / duration).clamp(0.0, 1.0);
    let up = rise * (1.0 - (1.0 - t) * (1.0 - t));
    let alpha = if t < 0.5 { 1.0 } else { 2.0 * (1.0 - t) };
    (up, alpha)
}

const SHADOW: TextShadow = TextShadow { offset: Vec2::splat(2.0), color: Color::srgba(0.0, 0.0, 0.0, 0.7) };

pub(crate) fn build(app: &mut App) {
    app.add_message::<FloatingText>()
        .add_systems(Update, floating_text_events.in_set(GameplaySystems::ScriptEvents))
        .add_systems(
            Update,
            spawn_floating_texts.after(GameplaySystems::ScriptEvents).run_if(not(in_state(SimulationState::Editing))),
        )
        .add_systems(
            PostUpdate,
            animate_floating_texts
                .after(bevy::transform::TransformSystems::Propagate)
                .after(bevy::camera::CameraUpdateSystems)
                .after(crate::camera_fx::apply_camera_shake)
                .before(bevy::ui::UiSystems::Layout)
                .run_if(not(in_state(SimulationState::Editing))),
        )
        .add_systems(OnEnter(SimulationState::Editing), clear_floating_texts);
}

/// Script event `floating_text`: `#{ position: [x, y, z], text, color: [r, g, b], size, duration, rise }`.
fn floating_text_events(mut events: MessageReader<ScriptEvent>, mut out: MessageWriter<FloatingText>) {
    for ev in events.read().filter(|ev| ev.name == "floating_text") {
        let data = &ev.data;
        let Some(position) = event_vec3(data, "position") else {
            warn_once!("floating_text: needs a position");
            continue;
        };
        let text = match data.as_object().and_then(|m| m.get("text")) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        let mut ft = FloatingText::new(position, text);
        if let Some(c) = event_vec3(data, "color") {
            ft.color = Color::srgb(c.x, c.y, c.z);
        }
        if let Some(size) = event_f32(data, "size") {
            ft.font_size = size;
        }
        if let Some(d) = event_f32(data, "duration") {
            ft.duration = d;
        }
        if let Some(r) = event_f32(data, "rise") {
            ft.rise = r;
        }
        if let Some(cam) = event_str(data, "camera") {
            ft.camera = cam.to_string();
        }
        out.write(ft);
    }
}

fn spawn_floating_texts(
    mut commands: Commands,
    mut requests: MessageReader<FloatingText>,
    cams: Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>,
) {
    for ft in requests.read() {
        let Some(camera) = find_camera(&ft.camera, &cams) else {
            warn_once!("floating_text: no game camera '{}' to draw on", ft.camera);
            continue;
        };
        let text = commands
            .spawn((
                Name::new("Floating text (HUD text)"),
                Text::new(ft.text.clone()),
                TextFont::from_font_size(FontSize::Px(ft.font_size.max(1.0))),
                TextColor(ft.color),
                TextLayout::justify(Justify::Center),
                SHADOW,
            ))
            .id();
        commands
            .spawn((
                Name::new("Floating text (HUD)"),
                follow_node(),
                UiTargetCamera(camera),
                Pickable::IGNORE,
                FloatingTextUi {
                    position: ft.position,
                    age: 0.0,
                    duration: ft.duration.max(0.0),
                    rise: ft.rise,
                    color: ft.color,
                    text,
                },
            ))
            .add_child(text);
    }
}

/// PostUpdate (after the camera moved and shook): rise, fade, end.
fn animate_floating_texts(
    mut commands: Commands,
    time: Res<Time>,
    mut roots: Query<(Entity, &mut FloatingTextUi, &mut Node, &UiTargetCamera)>,
    mut colors: Query<&mut TextColor>,
    cams: Query<(&Camera, &GlobalTransform)>,
    ui_scale: Res<UiScale>,
) {
    let dt = time.delta_secs();
    for (e, mut ft, mut node, target_cam) in &mut roots {
        if ft.age >= ft.duration {
            commands.entity(e).despawn();
            continue;
        }
        let (up, alpha) = floating_pose(ft.age, ft.duration, ft.rise);
        let screen = cams.get(target_cam.0).ok().and_then(|(cam, cam_t)| ui_point(cam, cam_t, ft.position, ui_scale.0));
        place_follow_node(&mut node, screen, Vec2::new(0.0, up));
        if let Ok(mut c) = colors.get_mut(ft.text) {
            c.0 = ft.color.with_alpha(ft.color.alpha() * alpha);
        }
        ft.age += dt;
    }
}

fn clear_floating_texts(mut commands: Commands, roots: Query<Entity, With<FloatingTextUi>>) {
    for e in &roots {
        commands.entity(e).try_despawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_text_rises_then_fades() {
        assert_eq!(floating_pose(0.0, 1.0, 50.0), (0.0, 1.0));
        let (up_q, a_q) = floating_pose(0.25, 1.0, 50.0);
        let (up_h, a_h) = floating_pose(0.5, 1.0, 50.0);
        assert!(up_q > 50.0 * 0.25 && up_h > up_q, "rises fast first: {up_q} {up_h}");
        assert_eq!((a_q, a_h), (1.0, 1.0), "opaque for the first half");
        let (up_e, a_e) = floating_pose(1.0, 1.0, 50.0);
        assert_eq!((up_e, a_e), (50.0, 0.0));
        assert!((floating_pose(0.75, 1.0, 50.0).1 - 0.5).abs() < 1e-6);
        assert_eq!(floating_pose(5.0, 1.0, 50.0), (50.0, 0.0), "past the end stays there");
        assert_eq!(floating_pose(0.0, 0.0, 50.0).1, 0.0);
        let ft = FloatingText::new(Vec3::Y, "12").with_color(Color::BLACK).with_font_size(30.0);
        assert_eq!((ft.text.as_str(), ft.color, ft.font_size, ft.camera.as_str()), ("12", Color::BLACK, 30.0, ""));
    }
}
