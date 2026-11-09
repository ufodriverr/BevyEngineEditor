//! Turning the saved UI components into Bevy UI nodes. Each system reacts
//! to what changed (Bevy's change detection on the saved components, a
//! canvas's new scale, a new parent), never to a timer.

use bevy::ecs::entity::EntityHashSet;
use bevy::prelude::*;
use bevy::ui::experimental::GhostNode;

use crate::canvas::{CanvasScale, UiCanvas};
use crate::graphic::{UiText, UiTextContent, UiTextParts, apply_text};
use crate::layout::UiLayoutGroup;
use crate::mask::UiMask;
use crate::rect::{Content, Placement, RectTransform, node_for, pivot_translation};
use crate::scroll::{UiScrollState, UiScrollView};
use crate::scrollbar::UiScrollbar;

/// Logical pixels per canvas pixel for `e`: its nearest canvas's scale (1
/// outside a canvas).
pub(crate) fn scale_of(e: Entity, parents: &Query<&ChildOf>, canvases: &Query<&CanvasScale, With<UiCanvas>>) -> f32 {
    let mut at = Some(e);
    while let Some(x) = at {
        if let Ok(s) = canvases.get(x) {
            return s.0;
        }
        at = parents.get(x).ok().map(|c| c.parent());
    }
    1.0
}

fn descendants(root: Entity, children: &Query<&Children>, out: &mut EntityHashSet) {
    let mut stack: Vec<Entity> = children.get(root).into_iter().flatten().copied().collect();
    while let Some(e) = stack.pop() {
        if out.insert(e) {
            stack.extend(children.get(e).into_iter().flatten().copied());
        }
    }
}

/// The node (and text look) of every UI object whose placement inputs
/// changed: its RectTransform, layout group, scroll view, mask or text, its
/// parent or the parent's layout group, or its canvas's scale. A scrollbar
/// under a scroll view is placed by its own anchors.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn sync_nodes(
    changed: Query<
        Entity,
        (
            With<RectTransform>,
            Or<(
                Changed<RectTransform>,
                Changed<UiLayoutGroup>,
                Changed<UiScrollView>,
                Changed<UiMask>,
                Changed<UiText>,
                Added<UiTextParts>,
                Changed<ChildOf>,
            )>,
        ),
    >,
    rescaled: Query<Entity, (With<UiCanvas>, Changed<CanvasScale>)>,
    regrouped: Query<Entity, Or<(Changed<UiLayoutGroup>, Changed<UiScrollView>)>>,
    mut ungrouped: RemovedComponents<UiLayoutGroup>,
    mut unscrolled: RemovedComponents<UiScrollView>,
    mut unmasked: RemovedComponents<UiMask>,
    children: Query<&Children>,
    parents: Query<&ChildOf>,
    canvases: Query<&CanvasScale, With<UiCanvas>>,
    objects: Query<
        (
            &RectTransform,
            Option<&UiLayoutGroup>,
            (Option<&UiScrollView>, Option<&UiScrollState>),
            Option<&UiText>,
            Option<&UiTextParts>,
            (Has<UiMask>, Has<UiScrollbar>),
        ),
        Without<UiCanvas>,
    >,
    groups: Query<&UiLayoutGroup>,
    scrolls: Query<(&UiScrollView, Option<&UiScrollState>)>,
    mut nodes: Query<&mut Node>,
    mut text_nodes: Query<(&mut Text, &mut TextFont, &mut TextColor, &mut TextLayout), With<UiTextContent>>,
    assets: Res<AssetServer>,
) {
    let mut dirty: EntityHashSet = changed.iter().chain(unmasked.read()).collect();
    for canvas in &rescaled {
        descendants(canvas, &children, &mut dirty);
    }
    // A group's or scroll view's children are placed by it: they change with it.
    for group in regrouped.iter().chain(ungrouped.read()).chain(unscrolled.read()) {
        dirty.insert(group);
        dirty.extend(children.get(group).into_iter().flatten().copied());
    }
    for e in dirty {
        let Ok((rect, group, (scroll, scroll_state), text, parts, (masked, scrollbar))) = objects.get(e) else { continue };
        let scale = scale_of(e, &parents, &canvases);
        let parent = parents.get(e).ok().map(|p| p.parent());
        let scroll_parent = parent.filter(|_| !scrollbar).and_then(|p| scrolls.get(p).ok());
        let placement = match (parent, scroll_parent) {
            (Some(p), _) if groups.contains(p) => Placement::Group(groups.get(p).expect("checked")),
            (_, Some((view, state))) => Placement::Scroll(view, state.map_or(Vec2::ZERO, |s| s.offset)),
            _ => Placement::Anchors,
        };
        let content = match (group, scroll, text) {
            (Some(g), ..) => Content::Group(g),
            (None, Some(v), _) => Content::Scroll(v, scroll_state.map_or(Vec2::ZERO, |s| s.reserve)),
            (None, None, Some(t)) => Content::Text(t.alignment),
            (None, None, None) => Content::Free,
        };
        let mut want = node_for(rect, placement, content, scale);
        if masked {
            // Unity's Mask / RectMask2D: what is under it shows only inside it.
            want.overflow = Overflow::clip();
        }
        if let Ok(mut node) = nodes.get_mut(e) {
            node.set_if_neq(want);
        }
        if let (Some(text), Some(parts)) = (text, parts)
            && let Ok((mut t, mut font, mut color, mut layout)) = text_nodes.get_mut(parts.content)
        {
            apply_text(text, scale, &assets, (&mut t, &mut font, &mut color, &mut layout));
        }
    }
}

/// Rotation and scale turn around the pivot: Bevy turns a node around its
/// centre, so the node is shifted by what that moves the pivot. Needs the
/// laid-out size, so it runs after layout when the rect or the size changed
/// (the shift shows from the next frame).
#[allow(clippy::type_complexity)]
pub(crate) fn pivot_transforms(
    mut q: Query<(&RectTransform, &ComputedNode, &mut UiTransform), Or<(Changed<RectTransform>, Changed<ComputedNode>)>>,
) {
    for (rect, computed, mut transform) in &mut q {
        let size = computed.size() * computed.inverse_scale_factor();
        let t = pivot_translation(rect, size);
        transform.set_if_neq(UiTransform {
            translation: Val2::px(t.x, t.y),
            scale: rect.scale,
            rotation: Rot2::degrees(-rect.rotation),
        });
    }
}

/// A prefab instance (`Prefab`: the file's objects spawned as its children)
/// that holds UI objects becomes a [`GhostNode`]: Bevy UI looks through it, so
/// a menu prefab lays out in the canvas the instance sits under, and a prefab
/// that is a whole canvas is a UI root, as if there were no instance object
/// (Unity has none). Decided when a UI node arrives under the instance (the
/// file's objects spawning, or a reparent); 3D prefabs stay plain.
#[allow(clippy::type_complexity)]
pub fn ghost_ui_prefab_instances(
    mut commands: Commands,
    arrived: Query<&ChildOf, (With<Node>, Or<(Added<Node>, Changed<ChildOf>)>)>,
    instances: Query<(), (With<editor_runtime::Prefab>, Without<GhostNode>, Without<Node>)>,
) {
    for child_of in &arrived {
        let instance = child_of.parent();
        if instances.contains(instance) {
            commands.entity(instance).insert(GhostNode);
        }
    }
}
