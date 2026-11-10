//! Screen-space HUD elements drawn with Bevy UI over the game camera's view:
//! [`HudText`], [`HudBar`], [`HudImage`] and [`HudHitMarker`]. Each one sits
//! at a screen anchor, or follows a world object by name (`follow`: name
//! plates, health bars over heads). [`FloatingText`] messages make damage
//! numbers that rise and fade at a world point.
//!
//! The shared part lives here: where an element sits, which camera it draws
//! on, hiding it with its entity, and building / removing its UI with Play.
//! Each kind ([`HudElement`]) only builds and updates its own content node.

mod bar;
mod floating;
mod hit_marker;
mod image;
mod text;

use std::marker::PhantomData;

use bevy::ecs::component::Mutable;
use bevy::prelude::*;
use bevy::ui::UiTargetCamera;
use editor_runtime::{GameCamera, SimulationState};
use editor_scripting::ScriptEvent;

pub use bar::HudBar;
pub use floating::{FloatingText, FloatingTextUi};
pub use hit_marker::{HudHitMarker, ShowHitMarker};
pub use image::HudImage;
pub use text::HudText;

use crate::{EventTarget, GameplaySystems, event_target};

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
    /// Anchored: pixels from the anchored screen edges; on a centred axis,
    /// from the centre (x right, y up: Unity's anchored position).
    /// Following: pixels from the followed object's point on screen (x
    /// right, y up).
    fn offset(&self) -> Vec2;
    /// `Name` of the game camera to draw on; empty = the primary one.
    fn camera(&self) -> &str;
    /// `Name` of the world object to follow; empty = anchored to the screen.
    fn follow(&self) -> &str;
    /// Following: world units added to the followed object's position before
    /// it is put on screen ((0, 2.2, 0): over the head of a character whose
    /// origin is at its feet).
    fn world_offset(&self) -> Vec3;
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
    /// World units added to the target's position.
    pub world_offset: Vec3,
    found: Option<Entity>,
}

pub(crate) fn build(app: &mut App) {
    app.register_type::<HudRoot>().register_type::<HudFollow>();
    add_kind::<HudText>(app);
    add_kind::<HudBar>(app);
    add_kind::<HudImage>(app);
    add_kind::<HudHitMarker>(app);
    app.add_systems(
        PostUpdate,
        follow_world_objects
            .after(bevy::transform::TransformSystems::Propagate)
            // This frame's camera values (and the editor's Game view scale),
            // shaken by impulses: followers stay on their objects.
            .after(bevy::camera::CameraUpdateSystems)
            .after(crate::camera_fx::apply_camera_shake)
            .before(bevy::ui::UiSystems::Layout)
            .run_if(not(in_state(SimulationState::Editing))),
    )
    .add_systems(Update, handle_hud_events.in_set(GameplaySystems::ScriptEvents).before(update_hud::<HudText>))
    .add_systems(OnEnter(SimulationState::Editing), clear_hud_roots);
    hit_marker::build(app);
    floating::build(app);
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

/// Padding (left, right, top, bottom) of a full-screen box that puts its
/// content at `anchor` moved by `offset`: from an edge on an anchored axis
/// (x from left / right, y from top / bottom, inward), from the centre on a
/// centred axis (x right, y up). A centred axis pads one side by twice the
/// offset, which moves the centre of what is left by the offset.
pub fn anchor_padding(anchor: HudAnchor, offset: Vec2) -> [f32; 4] {
    let (h, v) = anchor.axes();
    let (mut left, mut right, mut top, mut bottom) = (0.0, 0.0, 0.0, 0.0);
    match h {
        -1 => left = offset.x,
        1 => right = offset.x,
        _ if offset.x >= 0.0 => left = 2.0 * offset.x,
        _ => right = -2.0 * offset.x,
    }
    match v {
        -1 => top = offset.y,
        1 => bottom = offset.y,
        _ if offset.y >= 0.0 => bottom = 2.0 * offset.y,
        _ => top = -2.0 * offset.y,
    }
    [left, right, top, bottom]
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
    let [left, right, top, bottom] = anchor_padding(anchor, offset);
    Node {
        position_type: PositionType::Absolute,
        width: Val::Percent(100.0),
        height: Val::Percent(100.0),
        flex_direction: FlexDirection::Row,
        justify_content: align(h),
        align_items: items(v),
        padding: UiRect { left: Val::Px(left), right: Val::Px(right), top: Val::Px(top), bottom: Val::Px(bottom) },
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
pub(crate) fn follow_node() -> Node {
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

pub(crate) fn find_camera(wanted: &str, cams: &Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>) -> Option<Entity> {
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
        commands.entity(root).insert(HudFollow {
            target: target.to_string(),
            offset: el.offset(),
            world_offset: el.world_offset(),
            found: None,
        });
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
        let screen = found
            .and_then(|e| positions.get(e).ok())
            .zip(cams.get(target_cam.0).ok())
            .and_then(|(at, (cam, cam_t))| ui_point(cam, cam_t, at.translation() + follow.world_offset, ui_scale.0));
        place_follow_node(&mut node, screen, follow.offset);
    }
}

/// Where a world point is in the UI of `cam` (logical pixels from its
/// viewport's top left), or `None` behind the camera.
pub(crate) fn ui_point(cam: &Camera, cam_t: &GlobalTransform, world: Vec3, ui_scale: f32) -> Option<Vec2> {
    let p = cam.world_to_viewport(cam_t, world).ok()?;
    // UI under a target camera is laid out in that camera's viewport.
    let origin = cam.logical_viewport_rect()?.min;
    Some((p - origin) / ui_scale.max(1e-3))
}

/// Centre a [`follow_node`] on `screen` moved by `offset` (x right, y up),
/// or hide it (`None`); writes only what changed.
pub(crate) fn place_follow_node(node: &mut Node, screen: Option<Vec2>, offset: Vec2) {
    let (display, left, top) = match screen {
        Some(p) => (Display::Flex, Val::Px(p.x + offset.x - FOLLOW_HALF), Val::Px(p.y - offset.y - FOLLOW_HALF)),
        None => (Display::None, node.left, node.top),
    };
    if node.display != display || node.left != left || node.top != top {
        node.display = display;
        node.left = left;
        node.top = top;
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

/// The [`HudText`]s and [`HudBar`]s of the scene, by object: the Rhai
/// `set_text(target, text)` / `set_bar(target, value)` for Rust game code.
/// The object is a name (every object with that name) or an entity:
///
/// ```ignore
/// fn show_score(mut hud: Hud, score: Res<Score>) {
///     if score.is_changed() {
///         hud.set_text("Score", format!("Coins: {}", score.0));
///         hud.set_bar("Health", score.health / score.max_health);
///     }
/// }
/// ```
///
/// A text or value that is already shown changes nothing (no change
/// detection, no UI rebuild). No such object: an error naming it, once.
/// (With the entity at hand, editing the component is as short:
/// `texts.get_mut(e)?.text = ..` on a `Query<&mut HudText>`.)
#[derive(bevy::ecs::system::SystemParam)]
pub struct Hud<'w, 's> {
    texts: Query<'w, 's, (Entity, Option<&'static Name>, &'static mut HudText)>,
    bars: Query<'w, 's, (Entity, Option<&'static Name>, &'static mut HudBar)>,
    reported: Local<'s, editor_runtime::report::ReportOnce>,
}

impl Hud<'_, '_> {
    /// The text of the HudText on the object. Returns whether there was one.
    pub fn set_text<'a>(&mut self, object: impl Into<EventTarget<'a>>, text: impl Into<String>) -> bool {
        let object = object.into();
        let found = set_hud_text(&mut self.texts, object, text.into());
        if !found {
            self.reported.error(format!("set_text: no HudText {object}"));
        }
        found
    }

    /// The value (0..1) of the HudBar on the object. Returns whether there was one.
    pub fn set_bar<'a>(&mut self, object: impl Into<EventTarget<'a>>, value: f32) -> bool {
        let object = object.into();
        let found = set_hud_bar(&mut self.bars, object, value);
        if !found {
            self.reported.error(format!("set_bar: no HudBar {object}"));
        }
        found
    }
}

/// Set the text of every HudText `target` names (only where it differs);
/// whether there was one.
fn set_hud_text(texts: &mut Query<(Entity, Option<&Name>, &mut HudText)>, target: EventTarget, text: String) -> bool {
    let mut found = false;
    for (_, _, mut hud) in texts.iter_mut().filter(|(e, n, _)| target.matches(*e, *n)) {
        found = true;
        if hud.text != text {
            hud.text = text.clone();
        }
    }
    found
}

/// Set the value (clamped to 0..1) of every HudBar `target` names (only
/// where it differs); whether there was one.
fn set_hud_bar(bars: &mut Query<(Entity, Option<&Name>, &mut HudBar)>, target: EventTarget, value: f32) -> bool {
    let value = value.clamp(0.0, 1.0);
    let mut found = false;
    for (_, _, mut bar) in bars.iter_mut().filter(|(e, n, _)| target.matches(*e, *n)) {
        found = true;
        if bar.value != value {
            bar.value = value;
        }
    }
    found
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
                if !set_hud_text(&mut texts, target, text) {
                    warn_once!("set_text: no HudText {target}");
                }
            }
            "set_bar" => {
                let value = obj.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                if !set_hud_bar(&mut bars, target, value) {
                    warn_once!("set_bar: no HudBar {target}");
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_place_by_edge_and_centres_move_by_offset() {
        // Corner anchors: pixels in from the two edges (as before).
        assert_eq!(anchor_padding(HudAnchor::TopLeft, Vec2::new(16.0, 8.0)), [16.0, 0.0, 8.0, 0.0]);
        assert_eq!(anchor_padding(HudAnchor::BottomRight, Vec2::new(16.0, 8.0)), [0.0, 16.0, 0.0, 8.0]);
        // Centre: x right, y up from the middle (twice the offset on one side).
        assert_eq!(anchor_padding(HudAnchor::Center, Vec2::new(10.0, 20.0)), [20.0, 0.0, 0.0, 40.0]);
        assert_eq!(anchor_padding(HudAnchor::Center, Vec2::new(-10.0, -20.0)), [0.0, 20.0, 40.0, 0.0]);
        assert_eq!(anchor_padding(HudAnchor::Center, Vec2::ZERO), [0.0; 4]);
        // Mixed: a centred x, an edge y.
        assert_eq!(anchor_padding(HudAnchor::TopCenter, Vec2::new(0.0, 120.0)), [0.0, 0.0, 120.0, 0.0]);
        assert_eq!(anchor_padding(HudAnchor::BottomCenter, Vec2::new(30.0, 46.0)), [60.0, 0.0, 0.0, 46.0]);
        assert_eq!(anchor_padding(HudAnchor::CenterLeft, Vec2::new(12.0, -5.0)), [12.0, 0.0, 10.0, 0.0]);
        // The middle of what the padding leaves is the centre moved by the offset.
        let (w, h) = (1280.0, 720.0);
        let [l, r, t, b] = anchor_padding(HudAnchor::Center, Vec2::new(0.0, -40.0));
        let centre = Vec2::new(l + (w - l - r) / 2.0, t + (h - t - b) / 2.0);
        assert_eq!(centre, Vec2::new(640.0, 400.0), "40 px under the crosshair");
    }

    #[test]
    fn hud_sets_texts_and_bars_by_name_or_entity() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let score = world.spawn((Name::new("Score"), HudText::default())).id();
        let health = world.spawn((Name::new("Health"), HudBar::default())).id();
        world
            .run_system_once(move |mut hud: Hud| {
                assert!(hud.set_text("Score", "Coins: 3"));
                assert!(hud.set_bar(health, 2.0));
                assert!(!hud.set_text("Nope", "x"), "no such text: reported");
                assert!(!hud.set_text("Nope", "y"));
                assert_eq!(hud.reported.reported(), ["set_text: no HudText named 'Nope'"], "once");
            })
            .unwrap();
        assert_eq!(world.get::<HudText>(score).unwrap().text, "Coins: 3");
        assert_eq!(world.get::<HudBar>(health).unwrap().value, 1.0, "clamped to 0..1");
    }

    #[test]
    fn follow_nodes_centre_on_the_point_and_hide_behind_the_camera() {
        let mut node = follow_node();
        place_follow_node(&mut node, Some(Vec2::new(100.0, 50.0)), Vec2::new(0.0, 10.0));
        assert_eq!(node.display, Display::Flex);
        assert_eq!((node.left, node.top), (Val::Px(100.0 - FOLLOW_HALF), Val::Px(40.0 - FOLLOW_HALF)), "y up");
        place_follow_node(&mut node, None, Vec2::ZERO);
        assert_eq!(node.display, Display::None);
    }
}
