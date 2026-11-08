//! `editor.ui_layout`: where the game's UI is on screen. Every laid-out Bevy
//! UI node (the scene's UI objects, and with `all` a game's own code-built
//! UI) with its rectangle in the game's pixels and, while the Game view
//! shows, in pixels of a window screenshot (what `editor.ui_click` takes):
//! an LLM checks and clicks a layout without reading a screenshot.

use bevy::input_focus::{InputFocus, InputFocusVisible};
use bevy::prelude::*;
use bevy::ui::auto_directional_navigation::AutoDirectionalNavigation;
use bevy::ui::{ComputedNode, ComputedStackIndex, ComputedUiRenderTargetInfo, UiGlobalTransform};
use editor_runtime::EditorOnly;
use serde_json::{Value, json};

use crate::state::{EditorState, ViewMode};

pub fn m_ui_layout(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let all = params.as_ref().and_then(|p| p.get("all")).and_then(Value::as_bool).unwrap_or(false);
    let name_filter = params.as_ref().and_then(|p| p.get("name")).and_then(Value::as_str).map(str::to_lowercase);
    let (game_rect, ppp) = {
        let st = world.resource::<EditorState>();
        (st.game_rect.filter(|_| st.view == ViewMode::Game && !st.hidden), st.pixels_per_point)
    };
    let mut q = world.query_filtered::<(
        Entity,
        Option<&Name>,
        &ComputedNode,
        Option<&ComputedStackIndex>,
        &UiGlobalTransform,
        &ComputedUiRenderTargetInfo,
        &InheritedVisibility,
        Has<Transform>,
        Has<AutoDirectionalNavigation>,
    ), Without<EditorOnly>>();
    let mut nodes: Vec<(u32, Value)> = Vec::new();
    for (e, name, node, stack, gt, info, visible, scene_object, navigable) in q.iter(world) {
        let stack = stack.map_or(0, |s| s.0);
        if !all && !scene_object {
            continue;
        }
        let name = name.map(|n| n.as_str().to_string()).unwrap_or_default();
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
        let window = game_rect.filter(|_| target.x > 0.0 && target.y > 0.0).map(|r| {
            let k = r.size() / target * ppp;
            let o = r.min * ppp;
            json!([o.x + min.x * k.x, o.y + min.y * k.y, size.x * k.x, size.y * k.y])
        });
        nodes.push((
            stack,
            json!({
                "id": e.to_bits(),
                "name": name,
                "rect": [min.x / scale, min.y / scale, size.x / scale, size.y / scale],
                "window_rect": window,
                "visible": visible.get() && size.x > 0.0 && size.y > 0.0,
                "stack": stack,
                "navigable": navigable,
            }),
        ));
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
        "nodes": nodes.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
    }))
}
