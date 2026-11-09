//! `editor.ui_layout`: where the game's UI is on screen. Every laid-out Bevy
//! UI node (the scene's UI objects, and with `all` a game's own code-built
//! UI) with its rectangle in the game's pixels and, while the Game view
//! shows, in pixels of a window screenshot (what `editor.ui_click` takes):
//! an LLM checks and clicks a layout without reading a screenshot. UI on a
//! world-space canvas is placed where the game camera sees it. Each
//! navigation target lists where Up / Down / Left / Right move the focus
//! (the Visualize arrows).

use bevy::input_focus::{InputFocus, InputFocusVisible};
use bevy::prelude::*;
use bevy::ui::auto_directional_navigation::AutoDirectionalNavigation;
use bevy::ui::{ComputedNode, ComputedStackIndex, ComputedUiRenderTargetInfo, ComputedUiTargetCamera, UiGlobalTransform};
use editor_runtime::ui_rect::{UiNavArrows, WorldCanvasCamera, WorldSpaceCanvas};
use editor_runtime::{EditorOnly, GameCamera};
use serde_json::{Value, json};

use crate::state::{EditorState, ViewMode};

/// The game camera the Game view shows (the active primary one Bevy
/// renders last), for placing world-space UI on screen.
fn game_view_camera(world: &mut World) -> Option<(Camera, GlobalTransform)> {
    let mut q = world.query::<(&Camera, &GlobalTransform, &GameCamera)>();
    q.iter(world)
        .filter(|(c, _, g)| c.is_active && g.primary)
        .max_by_key(|(c, ..)| c.order)
        .map(|(c, t, _)| (c.clone(), *t))
}

/// A world-space canvas's node on the window, in screenshot pixels: the box
/// around its four corners as the game camera sees them (None when one is
/// behind the camera).
fn world_node_on_window(
    world: &World,
    canvas: Entity,
    min: Vec2,
    size: Vec2,
    camera: &(Camera, GlobalTransform),
) -> Option<Value> {
    let placed = world.get::<WorldSpaceCanvas>(canvas)?;
    let at = world.get::<GlobalTransform>(canvas)?;
    let (cam, cam_t) = camera;
    let origin = cam.logical_viewport_rect().map_or(Vec2::ZERO, |r| r.min);
    let scale = cam.target_scaling_factor().unwrap_or(1.0);
    let mut lo = Vec2::splat(f32::INFINITY);
    let mut hi = Vec2::splat(f32::NEG_INFINITY);
    for corner in [min, min + Vec2::new(size.x, 0.0), min + size, min + Vec2::new(0.0, size.y)] {
        let p = at.transform_point(placed.local_point(corner));
        let on_screen = (cam.world_to_viewport(cam_t, p).ok()? + origin) * scale;
        lo = lo.min(on_screen);
        hi = hi.max(on_screen);
    }
    Some(json!([lo.x, lo.y, hi.x - lo.x, hi.y - lo.y]))
}

pub fn m_ui_layout(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let all = params.as_ref().and_then(|p| p.get("all")).and_then(Value::as_bool).unwrap_or(false);
    let name_filter = params.as_ref().and_then(|p| p.get("name")).and_then(Value::as_str).map(str::to_lowercase);
    if let Some(on) = params.as_ref().and_then(|p| p.get("visualize_navigation")).and_then(Value::as_bool) {
        crate::ui::ui_edit::UiEditSettings::set_visualize(world, on);
    }
    let (game_rect, ppp) = {
        let st = world.resource::<EditorState>();
        (st.game_rect.filter(|_| st.view == ViewMode::Game && !st.hidden), st.pixels_per_point)
    };
    let game_camera = game_rect.and_then(|_| game_view_camera(world));
    let arrows = world.get_resource::<UiNavArrows>().map(|a| a.0.clone()).unwrap_or_default();
    let mut q = world.query_filtered::<(
        Entity,
        Option<&Name>,
        &ComputedNode,
        Option<&ComputedStackIndex>,
        &UiGlobalTransform,
        &ComputedUiRenderTargetInfo,
        &InheritedVisibility,
        (Has<Transform>, Has<AutoDirectionalNavigation>, Option<&ComputedUiTargetCamera>),
    ), Without<EditorOnly>>();
    let found: Vec<_> = q
        .iter(world)
        .map(|(e, name, node, stack, gt, info, visible, (scene_object, navigable, camera))| {
            (e, name.map(|n| n.as_str().to_string()), *node, stack.map_or(0, |s| s.0), *gt, *info, visible.get(), scene_object, navigable, camera.and_then(|c| c.get()))
        })
        .collect();
    let mut nodes: Vec<(u32, Value)> = Vec::new();
    for (e, name, node, stack, gt, info, visible, scene_object, navigable, camera) in found {
        if !all && !scene_object {
            continue;
        }
        let name = name.unwrap_or_default();
        if let Some(f) = &name_filter
            && !name.to_lowercase().contains(f.as_str())
        {
            continue;
        }
        // Physical pixels of the camera's target, from its top-left corner.
        let size = node.size();
        let min = gt.translation - size / 2.0;
        let scale = info.scale_factor().max(1e-6);
        let target = info.physical_size().as_vec2();
        let world_canvas = camera.and_then(|c| world.get::<WorldCanvasCamera>(c)).map(|w| w.canvas);
        let window = match world_canvas {
            // On a world-space canvas: where the game camera shows it.
            Some(canvas) => game_camera.as_ref().and_then(|cam| world_node_on_window(world, canvas, min, size, cam)),
            None => game_rect.filter(|_| target.x > 0.0 && target.y > 0.0).map(|r| {
                let k = r.size() / target * ppp;
                let o = r.min * ppp;
                json!([o.x + min.x * k.x, o.y + min.y * k.y, size.x * k.x, size.y * k.y])
            }),
        };
        let mut v = json!({
            "id": e.to_bits(),
            "name": name,
            "rect": [min.x / scale, min.y / scale, size.x / scale, size.y / scale],
            "window_rect": window,
            "visible": visible && size.x > 0.0 && size.y > 0.0,
            "stack": stack,
            "navigable": navigable,
        });
        if let Some(canvas) = world_canvas {
            v["world_canvas"] = json!(canvas.to_bits());
        }
        if navigable {
            let way = |dir| arrows.iter().find(|a| a.from == e && a.direction == dir).map(|a| a.to.to_bits());
            let mut nav = serde_json::Map::new();
            for dir in editor_runtime::ui_rect::NavDirection::ALL {
                nav.insert(dir.name().to_string(), json!(way(dir)));
            }
            v["navigation"] = Value::Object(nav);
        }
        nodes.push((stack, v));
    }
    // Back to front: the last one under a point is the one a click hits.
    nodes.sort_by_key(|(stack, _)| *stack);
    let shown = world.get_resource::<InputFocusVisible>().is_some_and(|v| v.0);
    let focus = world.get_resource::<InputFocus>().and_then(InputFocus::get).map(|e| {
        let name = world.get::<Name>(e).map(|n| n.as_str().to_string()).unwrap_or_default();
        json!({ "id": e.to_bits(), "name": name, "shown": shown })
    });
    Ok(json!({
        "focus": focus,
        "game_view": game_rect.map(|r| json!([r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp])),
        "visualize_navigation": crate::ui::ui_edit::UiEditSettings::visualize(world),
        "nodes": nodes.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
    }))
}
