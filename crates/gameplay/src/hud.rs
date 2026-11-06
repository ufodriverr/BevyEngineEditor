//! [`HudText`]: screen-space text drawn with Bevy UI over the game camera's view.

use bevy::prelude::*;
use bevy::text::FontSize;
use bevy::ui::UiTargetCamera;
use editor_runtime::{GameCamera, SimulationState};
use editor_scripting::ScriptEvent;

use crate::GameplaySystems;

/// Text on the screen (score, title, hints…), drawn over the game camera's
/// view while the game is playing. Scripts change it with `set_text("Name", text)`.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct HudText {
    pub text: String,
    /// Logical pixels.
    pub font_size: f32,
    pub color: Color,
    /// Where on the screen the text sits.
    pub anchor: HudAnchor,
    /// Distance in pixels from the anchored screen edges (x from left/right, y from top/bottom).
    pub offset: Vec2,
    /// Draw a soft drop shadow behind the text.
    pub shadow: bool,
    /// `Name` of the game camera to draw on. Empty = the primary game camera.
    pub camera: String,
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
        }
    }
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum HudAnchor {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    CenterLeft,
    Center,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl HudAnchor {
    /// (horizontal, vertical): -1 = start, 0 = center, 1 = end.
    fn axes(self) -> (i8, i8) {
        match self {
            HudAnchor::TopLeft => (-1, -1),
            HudAnchor::TopCenter => (0, -1),
            HudAnchor::TopRight => (1, -1),
            HudAnchor::CenterLeft => (-1, 0),
            HudAnchor::Center => (0, 0),
            HudAnchor::CenterRight => (1, 0),
            HudAnchor::BottomLeft => (-1, 1),
            HudAnchor::BottomCenter => (0, 1),
            HudAnchor::BottomRight => (1, 1),
        }
    }
}

/// Runtime: the UI entities showing a [`HudText`] (despawned with this component).
#[derive(Component, Clone, Copy, Debug)]
pub struct HudTextUi {
    pub root: Entity,
    pub text: Entity,
    pub camera: Entity,
}

/// Runtime marker on the UI root node of a [`HudText`].
#[derive(Component, Clone, Copy, Debug)]
pub struct HudRoot {
    pub owner: Entity,
}

pub(crate) fn build(app: &mut App) {
    app.add_observer(despawn_hud_ui)
        .add_systems(
            Update,
            (spawn_hud_ui, update_hud_ui)
                .chain()
                .run_if(not(in_state(SimulationState::Editing))),
        )
        .add_systems(Update, handle_text_events.in_set(GameplaySystems::ScriptEvents).before(update_hud_ui))
        .add_systems(OnEnter(SimulationState::Editing), clear_hud_ui);
}

fn root_node(hud: &HudText) -> Node {
    let (h, v) = hud.anchor.axes();
    let align = |a: i8| match a {
        -1 => JustifyContent::FlexStart,
        0 => JustifyContent::Center,
        _ => JustifyContent::FlexEnd,
    };
    let items = |a: i8| match a {
        -1 => AlignItems::FlexStart,
        0 => AlignItems::Center,
        _ => AlignItems::FlexEnd,
    };
    let (ox, oy) = (Val::Px(hud.offset.x), Val::Px(hud.offset.y));
    Node {
        position_type: PositionType::Absolute,
        width: Val::Percent(100.0),
        height: Val::Percent(100.0),
        flex_direction: FlexDirection::Row,
        justify_content: align(h),
        align_items: items(v),
        padding: UiRect {
            left: if h < 0 { ox } else { Val::Px(0.0) },
            right: if h > 0 { ox } else { Val::Px(0.0) },
            top: if v < 0 { oy } else { Val::Px(0.0) },
            bottom: if v > 0 { oy } else { Val::Px(0.0) },
        },
        ..default()
    }
}

fn text_justify(hud: &HudText) -> Justify {
    match hud.anchor.axes().0 {
        -1 => Justify::Left,
        0 => Justify::Center,
        _ => Justify::Right,
    }
}

fn find_camera(hud: &HudText, cams: &Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>) -> Option<Entity> {
    let wanted = hud.camera.trim();
    if wanted.is_empty() {
        cams.iter().find(|(_, c, _)| c.primary).or_else(|| cams.iter().next()).map(|(e, _, _)| e)
    } else {
        cams.iter().find(|(_, _, n)| n.is_some_and(|n| n.as_str() == wanted)).map(|(e, _, _)| e)
    }
}

fn spawn_hud_ui(
    mut commands: Commands,
    q: Query<(Entity, &HudText, Option<&Name>), Without<HudTextUi>>,
    cams: Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>,
) {
    for (owner, hud, name) in &q {
        // The camera gets its `Camera` in PostUpdate; try again next frame.
        let Some(camera) = find_camera(hud, &cams) else { continue };
        let label = name.map(|n| n.as_str()).unwrap_or("HUD");
        let text = commands
            .spawn((
                Name::new(format!("{label} (HUD text)")),
                Text::new(hud.text.clone()),
                TextFont::from_font_size(FontSize::Px(hud.font_size.max(1.0))),
                TextColor(hud.color),
                TextLayout::justify(text_justify(hud)),
            ))
            .id();
        if hud.shadow {
            commands.entity(text).insert(TextShadow { offset: Vec2::splat(2.0), color: Color::srgba(0.0, 0.0, 0.0, 0.7) });
        }
        let root = commands
            .spawn((
                Name::new(format!("{label} (HUD)")),
                root_node(hud),
                UiTargetCamera(camera),
                Pickable::IGNORE,
                HudRoot { owner },
            ))
            .add_child(text)
            .id();
        commands.entity(owner).insert(HudTextUi { root, text, camera });
    }
}

fn update_hud_ui(
    mut commands: Commands,
    q: Query<(Entity, Ref<HudText>, &HudTextUi, Option<Ref<Visibility>>)>,
    mut nodes: Query<&mut Node, With<HudRoot>>,
    mut texts: Query<(&mut Text, &mut TextFont, &mut TextColor, &mut TextLayout)>,
    mut vis: Query<&mut Visibility, (With<HudRoot>, Without<HudText>)>,
    cams: Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>,
) {
    for (owner, hud, ui, visibility) in &q {
        if hud.is_changed() && !hud.is_added() {
            // Camera changed (or gone): rebuild.
            if find_camera(&hud, &cams) != Some(ui.camera) {
                commands.entity(owner).remove::<HudTextUi>();
                continue;
            }
            if let Ok(mut node) = nodes.get_mut(ui.root) {
                *node = root_node(&hud);
            }
            if let Ok((mut text, mut font, mut color, mut layout)) = texts.get_mut(ui.text) {
                if text.0 != hud.text {
                    text.0.clone_from(&hud.text);
                }
                font.font_size = FontSize::Px(hud.font_size.max(1.0));
                color.0 = hud.color;
                layout.justify = text_justify(&hud);
            }
            if hud.shadow {
                commands
                    .entity(ui.text)
                    .insert(TextShadow { offset: Vec2::splat(2.0), color: Color::srgba(0.0, 0.0, 0.0, 0.7) });
            } else {
                commands.entity(ui.text).remove::<TextShadow>();
            }
        }
        // Hiding the HUD entity (inspector or a script's `visible = false`) hides the text.
        if let Some(visibility) = visibility
            && (visibility.is_changed() || hud.is_added())
            && let Ok(mut v) = vis.get_mut(ui.root)
        {
            let want = if *visibility == Visibility::Hidden { Visibility::Hidden } else { Visibility::Inherited };
            if *v != want {
                *v = want;
            }
        }
    }
}

/// The HUD component went away (Play stopped, entity despawned…): remove its UI.
fn despawn_hud_ui(ev: On<Remove, HudTextUi>, q: Query<&HudTextUi>, mut commands: Commands) {
    if let Ok(ui) = q.get(ev.entity) {
        commands.entity(ui.root).try_despawn();
    }
}

fn clear_hud_ui(mut commands: Commands, owners: Query<Entity, With<HudTextUi>>, roots: Query<Entity, With<HudRoot>>) {
    for e in &owners {
        commands.entity(e).remove::<HudTextUi>();
    }
    for e in &roots {
        commands.entity(e).try_despawn();
    }
}

/// Script event `set_text(target, text)`: sets the text of the `HudText` named `target`.
fn handle_text_events(mut events: MessageReader<ScriptEvent>, mut q: Query<(&Name, &mut HudText)>) {
    for ev in events.read() {
        if ev.name != "set_text" {
            continue;
        }
        let Some(obj) = ev.data.as_object() else { continue };
        let Some(target) = obj.get("target").and_then(|v| v.as_str()) else { continue };
        let text = match obj.get("text") {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        let mut found = false;
        for (_, mut hud) in q.iter_mut().filter(|(n, _)| n.as_str() == target) {
            found = true;
            if hud.text != text {
                hud.text = text.clone();
            }
        }
        if !found {
            warn_once!("set_text: no entity named '{target}' with a HudText component");
        }
    }
}
