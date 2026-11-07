//! Screen-space HUD elements drawn with Bevy UI over the game camera's view:
//! [`HudText`], [`HudBar`] and [`HudImage`]. Each one sits at a screen anchor,
//! or follows a world object by name (`follow`: name plates, health bars over
//! heads, damage numbers).
//!
//! The shared part lives here: where an element sits, which camera it draws
//! on, hiding it with its entity, and building / removing its UI with Play.
//! Each kind ([`HudElement`]) only builds and updates its own content node.

mod bar;
mod image;
mod text;

use std::marker::PhantomData;

use bevy::ecs::component::Mutable;
use bevy::prelude::*;
use bevy::ui::UiTargetCamera;
use editor_runtime::{GameCamera, SimulationState};
use editor_scripting::ScriptEvent;

pub use bar::HudBar;
pub use image::HudImage;
pub use text::HudText;

use crate::{GameplaySystems, event_target};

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

/// A kind of HUD element: its placement fields and its content node.
pub trait HudElement: Component<Mutability = Mutable> + TypePath + Sized {
    fn anchor(&self) -> HudAnchor;
    /// Anchored: pixels from the anchored screen edges. Following: pixels
    /// from the followed object's point on screen (x right, y up).
    fn offset(&self) -> Vec2;
    /// `Name` of the game camera to draw on; empty = the primary one.
    fn camera(&self) -> &str;
    /// `Name` of the world object to follow; empty = anchored to the screen.
    fn follow(&self) -> &str;
    /// Build the content node (it becomes the root's child).
    fn spawn_content(&self, commands: &mut Commands, assets: &AssetServer, label: &str) -> Entity;
    /// Bring the content up to date after the component changed.
    fn update_content(&self, commands: &mut Commands, assets: &AssetServer, content: Entity, children: &Query<&Children>);
}

/// Runtime: the UI entities showing a HUD element of kind `T` (despawned
/// with the component). Reflected so `editor.entity` on a HUD object names
/// its UI root.
#[derive(Component, Debug, Reflect)]
#[reflect(Component)]
pub struct HudUi<T: HudElement> {
    pub root: Entity,
    pub content: Entity,
    pub camera: Entity,
    #[reflect(ignore)]
    _kind: PhantomData<fn() -> T>,
}

/// The UI of a [`HudText`] (the name it had before bars and images).
pub type HudTextUi = HudUi<HudText>;

/// Runtime marker on the UI root node of a HUD element: `owner` is the object
/// with the HudText / HudBar / HudImage (`editor.find {component: "HudRoot"}`
/// lists them while playing).
#[derive(Component, Clone, Copy, Debug, Reflect)]
#[reflect(Component)]
pub struct HudRoot {
    pub owner: Entity,
}

/// Runtime: a HUD root that follows a world object (`found` is the one it
/// resolved `target` to).
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component)]
pub struct HudFollow {
    pub target: String,
    pub offset: Vec2,
    found: Option<Entity>,
}

pub(crate) fn build(app: &mut App) {
    app.register_type::<HudRoot>().register_type::<HudFollow>();
    add_kind::<HudText>(app);
    add_kind::<HudBar>(app);
    add_kind::<HudImage>(app);
    app.add_systems(
        PostUpdate,
        follow_world_objects
            .after(bevy::transform::TransformSystems::Propagate)
            // This frame's camera values (and the editor's Game view scale).
            .after(bevy::camera::CameraUpdateSystems)
            .before(bevy::ui::UiSystems::Layout)
            .run_if(not(in_state(SimulationState::Editing))),
    )
    .add_systems(Update, handle_hud_events.in_set(GameplaySystems::ScriptEvents).before(update_hud::<HudText>))
    .add_systems(OnEnter(SimulationState::Editing), clear_hud_roots);
}

fn add_kind<T: HudElement>(app: &mut App) {
    app.register_type::<HudUi<T>>()
        .add_observer(despawn_hud_ui::<T>)
        .add_systems(
            Update,
            (spawn_hud::<T>, update_hud::<T>)
                .chain()
                .run_if(not(in_state(SimulationState::Editing))),
        )
        .add_systems(OnEnter(SimulationState::Editing), clear_hud_ui::<T>);
}

/// A full-screen node that puts its content at the anchor.
fn anchored_node(anchor: HudAnchor, offset: Vec2) -> Node {
    let (h, v) = anchor.axes();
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
    let (ox, oy) = (Val::Px(offset.x), Val::Px(offset.y));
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

/// Half the size of a following element's box. The box is centred on the
/// followed point and its content centred in it: content keeps its own size
/// (in a zero-size box text would wrap at every space and bars would shrink
/// to nothing).
const FOLLOW_HALF: f32 = 2048.0;

/// A box whose content is centred on its middle; [`follow_world_objects`]
/// moves that middle to the followed object's point on screen.
fn follow_node() -> Node {
    Node {
        position_type: PositionType::Absolute,
        width: Val::Px(FOLLOW_HALF * 2.0),
        height: Val::Px(FOLLOW_HALF * 2.0),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        // Off screen until the first follow update.
        display: Display::None,
        ..default()
    }
}

fn find_camera(wanted: &str, cams: &Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>) -> Option<Entity> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        cams.iter().find(|(_, c, _)| c.primary).or_else(|| cams.iter().next()).map(|(e, _, _)| e)
    } else {
        cams.iter().find(|(_, _, n)| n.is_some_and(|n| n.as_str() == wanted)).map(|(e, _, _)| e)
    }
}

/// Anchored or following, as the element says.
fn place(commands: &mut Commands, root: Entity, node: &mut Node, el: &impl HudElement) {
    let target = el.follow().trim();
    if target.is_empty() {
        *node = anchored_node(el.anchor(), el.offset());
        commands.entity(root).remove::<HudFollow>();
    } else {
        *node = follow_node();
        commands.entity(root).insert(HudFollow { target: target.to_string(), offset: el.offset(), found: None });
    }
}

fn spawn_hud<T: HudElement>(
    mut commands: Commands,
    q: Query<(Entity, &T, Option<&Name>), Without<HudUi<T>>>,
    cams: Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>,
    assets: Res<AssetServer>,
) {
    for (owner, el, name) in &q {
        // The camera gets its `Camera` in PostUpdate; try again next frame.
        let Some(camera) = find_camera(el.camera(), &cams) else { continue };
        let label = name.map(|n| n.as_str()).unwrap_or("HUD");
        let content = el.spawn_content(&mut commands, &assets, label);
        let mut node = Node::default();
        let root = commands
            .spawn((Name::new(format!("{label} (HUD)")), UiTargetCamera(camera), Pickable::IGNORE, HudRoot { owner }))
            .add_child(content)
            .id();
        place(&mut commands, root, &mut node, el);
        commands.entity(root).insert(node);
        commands.entity(owner).insert(HudUi::<T> { root, content, camera, _kind: PhantomData });
    }
}

#[allow(clippy::too_many_arguments)]
fn update_hud<T: HudElement>(
    mut commands: Commands,
    q: Query<(Entity, Ref<T>, &HudUi<T>, Option<Ref<Visibility>>)>,
    mut nodes: Query<&mut Node, With<HudRoot>>,
    mut vis: Query<&mut Visibility, (With<HudRoot>, Without<T>)>,
    cams: Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>,
    assets: Res<AssetServer>,
    children: Query<&Children>,
) {
    for (owner, el, ui, visibility) in &q {
        // Not `&& !is_added()`: on this system's first run of a Play session
        // every element counts as added, so a text a script set in that frame
        // was skipped and, if never changed again, stayed blank (the arena's
        // MP / class / gear lines). A fresh UI just gets its content twice.
        if el.is_changed() {
            // Camera changed (or gone): rebuild.
            if find_camera(el.camera(), &cams) != Some(ui.camera) {
                commands.entity(owner).remove::<HudUi<T>>();
                continue;
            }
            if let Ok(mut node) = nodes.get_mut(ui.root) {
                place(&mut commands, ui.root, &mut node, &*el);
            }
            el.update_content(&mut commands, &assets, ui.content, &children);
        }
        // Hiding the HUD entity (Inspector or a script's `visible = false`) hides the element.
        if let Some(visibility) = visibility
            && (visibility.is_changed() || el.is_added())
            && let Ok(mut v) = vis.get_mut(ui.root)
        {
            let want = if *visibility == Visibility::Hidden { Visibility::Hidden } else { Visibility::Inherited };
            if *v != want {
                *v = want;
            }
        }
    }
}

/// PostUpdate, after transforms and before UI layout: a following element
/// sits on its object's point on screen, and is not shown while the object
/// is behind the camera or missing.
fn follow_world_objects(
    mut roots: Query<(&mut HudFollow, &mut Node, &UiTargetCamera)>,
    named: Query<(Entity, &Name), With<GlobalTransform>>,
    positions: Query<&GlobalTransform>,
    cams: Query<(&Camera, &GlobalTransform)>,
    ui_scale: Res<UiScale>,
) {
    for (mut follow, mut node, target_cam) in &mut roots {
        // An entity ("5v0", or the id a script passes with `follow: other`),
        // else the first object with that name.
        let found = follow.found.filter(|e| positions.contains(*e)).or_else(|| {
            editor_runtime::reflect_json::parse_entity_ref(&follow.target)
                .filter(|e| positions.contains(*e))
                .or_else(|| named.iter().find(|(_, n)| n.as_str() == follow.target).map(|(e, _)| e))
        });
        if follow.found != found {
            follow.found = found;
        }
        let screen = found.and_then(|e| positions.get(e).ok()).zip(cams.get(target_cam.0).ok()).and_then(|(at, (cam, cam_t))| {
            let p = cam.world_to_viewport(cam_t, at.translation()).ok()?;
            // UI under a target camera is laid out in that camera's viewport.
            let origin = cam.logical_viewport_rect()?.min;
            Some((p - origin) / ui_scale.0.max(1e-3))
        });
        let (display, left, top) = match screen {
            Some(p) => (Display::Flex, Val::Px(p.x + follow.offset.x - FOLLOW_HALF), Val::Px(p.y - follow.offset.y - FOLLOW_HALF)),
            None => (Display::None, node.left, node.top),
        };
        if node.display != display || node.left != left || node.top != top {
            node.display = display;
            node.left = left;
            node.top = top;
        }
    }
}

/// The HUD component went away (Play stopped, entity despawned…): remove its UI.
fn despawn_hud_ui<T: HudElement>(ev: On<Remove, HudUi<T>>, q: Query<&HudUi<T>>, mut commands: Commands) {
    if let Ok(ui) = q.get(ev.entity) {
        commands.entity(ui.root).try_despawn();
    }
}

fn clear_hud_ui<T: HudElement>(mut commands: Commands, owners: Query<Entity, With<HudUi<T>>>) {
    for e in &owners {
        commands.entity(e).remove::<HudUi<T>>();
    }
}

fn clear_hud_roots(mut commands: Commands, roots: Query<Entity, With<HudRoot>>) {
    for e in &roots {
        commands.entity(e).try_despawn();
    }
}

/// Script events: `set_text(target, text)` sets a [`HudText`]'s text,
/// `set_bar(target, value)` a [`HudBar`]'s value (target: a name or an entity).
fn handle_hud_events(
    mut events: MessageReader<ScriptEvent>,
    mut texts: Query<(Entity, Option<&Name>, &mut HudText)>,
    mut bars: Query<(Entity, Option<&Name>, &mut HudBar)>,
) {
    for ev in events.read() {
        let Some(obj) = ev.data.as_object() else { continue };
        let Some(target) = event_target(&ev.data) else { continue };
        match ev.name.as_str() {
            "set_text" => {
                let text = match obj.get("text") {
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                };
                let mut found = false;
                for (_, _, mut hud) in texts.iter_mut().filter(|(e, n, _)| target.matches(*e, *n)) {
                    found = true;
                    if hud.text != text {
                        hud.text = text.clone();
                    }
                }
                if !found {
                    warn_once!("set_text: no HudText {target}");
                }
            }
            "set_bar" => {
                let value = obj.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let value = value.clamp(0.0, 1.0);
                let mut found = false;
                for (_, _, mut bar) in bars.iter_mut().filter(|(e, n, _)| target.matches(*e, *n)) {
                    found = true;
                    if bar.value != value {
                        bar.value = value;
                    }
                }
                if !found {
                    warn_once!("set_bar: no HudBar {target}");
                }
            }
            _ => {}
        }
    }
}
