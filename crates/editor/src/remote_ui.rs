//! `editor.ui_click` / `ui_drag` / `ui_scroll` / `ui_type` / `ui_key`:
//! synthetic mouse and keyboard input for the LLM and for UI tests (see
//! [`crate::synthetic_input`]). Coordinates are pixels of an
//! `editor.screenshot region=window` image; the real cursor never moves.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use serde_json::{Value, json};

use crate::remote::{p_bool, p_f32, p_str};
use crate::synthetic_input::{self as synth, Frame, SyntheticInput};
use crate::ui_tree::{self, UiWidget};

/// Screenshot pixels → window logical coordinates (what egui and `CursorMoved` use).
fn scale_factor(world: &mut World) -> f32 {
    let window = world.resource::<crate::EditorWindow>().0;
    let window = match window {
        Some(w) => world.get::<Window>(w),
        None => world.query_filtered::<&Window, With<PrimaryWindow>>().iter(world).next(),
    };
    window.map_or(1.0, |w| w.resolution.scale_factor())
}

fn point(world: &mut World, params: &Option<Value>, xk: &str, yk: &str) -> Result<Vec2, String> {
    let x = p_f32(params, xk).ok_or_else(|| format!("'{xk}' (pixels) is required"))?;
    let y = p_f32(params, yk).ok_or_else(|| format!("'{yk}' (pixels) is required"))?;
    Ok(Vec2::new(x, y) / scale_factor(world))
}

fn widget_json(w: &UiWidget) -> Value {
    let mut v = json!({
        "role": w.role,
        "text": w.text,
        "rect": w.rect.map(|f| f.round()),
        "center": w.center().map(|f| f.round()),
    });
    if let Some(x) = &w.value {
        v["value"] = json!(x);
    }
    if let Some(x) = &w.placeholder {
        v["placeholder"] = json!(x);
    }
    if !w.enabled {
        v["enabled"] = json!(false);
    }
    if let Some(c) = w.checked {
        v["checked"] = json!(c);
    }
    v
}

/// A widget named by its text: `target` plus optional `role` / `index`.
fn find_target(world: &World, query: &str, params: &Option<Value>) -> Result<UiWidget, String> {
    let widgets = ui_tree::widgets(world)?;
    let role = p_str(params, "role");
    let index = p_f32(params, "index").map(|i| i.max(0.0) as usize);
    ui_tree::resolve(&widgets, query, role.as_deref(), index).cloned()
}

/// `editor.ui_find`: the visible widgets, optionally filtered by text / role.
pub fn m_ui_find(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let widgets = ui_tree::widgets(world)?;
    let text = p_str(&params, "text").filter(|t| !t.trim().is_empty());
    let role = p_str(&params, "role");
    let limit = p_f32(&params, "limit").map_or(150, |l| l.max(1.0) as usize);
    let mut matched: Vec<(u8, &UiWidget)> = widgets
        .iter()
        .filter(|w| role.as_deref().is_none_or(|r| w.role == r))
        .filter_map(|w| match &text {
            Some(t) => ui_tree::match_rank(w, t).map(|r| (r, w)),
            None => Some((0, w)),
        })
        .collect();
    // With a text: best matches first (stable, so reading order within a rank).
    matched.sort_by_key(|(r, _)| *r);
    let total = matched.len();
    let list: Vec<Value> = matched.iter().take(limit).map(|(_, w)| widget_json(w)).collect();
    Ok(json!({ "widgets": list, "count": list.len(), "total": total, "truncated": total > limit }))
}

fn pair(world: &mut World, params: &Option<Value>, key: &str) -> Result<Vec2, String> {
    // A widget's text instead of pixels: its center.
    if let Some(query) = params.as_ref().and_then(|p| p.get(key)).and_then(Value::as_str) {
        let c = find_target(world, query, &None)?.center();
        return Ok(Vec2::new(c[0], c[1]) / scale_factor(world));
    }
    let a = params
        .as_ref()
        .and_then(|p| p.get(key))
        .and_then(Value::as_array)
        .filter(|a| a.len() == 2)
        .ok_or_else(|| format!("'{key}' must be [x, y] in pixels, or a widget's text"))?;
    let n = |v: &Value| v.as_f64().map(|f| f as f32).ok_or_else(|| format!("'{key}' must hold numbers"));
    Ok(Vec2::new(n(&a[0])?, n(&a[1])?) / scale_factor(world))
}

fn button(params: &Option<Value>) -> Result<MouseButton, String> {
    match p_str(params, "button").as_deref().unwrap_or("left") {
        "left" => Ok(MouseButton::Left),
        "right" => Ok(MouseButton::Right),
        "middle" => Ok(MouseButton::Middle),
        other => Err(format!("unknown button '{other}' (left, right, middle)")),
    }
}

fn modifiers(params: &Option<Value>) -> Result<Vec<(KeyCode, bevy::input::keyboard::Key)>, String> {
    let Some(list) = params.as_ref().and_then(|p| p.get("modifiers")).and_then(Value::as_array) else { return Ok(Vec::new()) };
    list.iter()
        .map(|m| {
            let name = m.as_str().unwrap_or_default();
            synth::parse_modifier(name).ok_or_else(|| format!("unknown modifier '{name}' (ctrl, shift, alt)"))
        })
        .collect()
}

fn queue(world: &mut World, frames: Vec<Frame>) -> Value {
    let mut s = world.get_resource_or_insert_with(SyntheticInput::default);
    let queued = s.queue(frames);
    json!({ "queued_frames": queued, "pending_frames": s.pending() })
}

/// Frames `editor.ui_click` holds the button down by default, as a real click does.
const CLICK_HOLD_FRAMES: usize = 2;

pub fn m_ui_click(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let (at, target) = match p_str(&params, "target") {
        Some(query) => {
            let w = find_target(world, &query, &params)?;
            let c = w.center();
            (Vec2::new(c[0], c[1]) / scale_factor(world), Some(w))
        }
        None => (point(world, &params, "x", "y").map_err(|e| format!("{e}, or give 'target' (a widget's text)"))?, None),
    };
    let hold = params.as_ref().and_then(|p| p.get("hold")).and_then(Value::as_u64).map_or(CLICK_HOLD_FRAMES, |h| h.min(120) as usize);
    let frames = synth::click(at, button(&params)?, p_bool(&params, "double").unwrap_or(false), hold, &modifiers(&params)?);
    let mut result = queue(world, frames);
    if let Some(w) = target {
        result["clicked"] = widget_json(&w);
    }
    Ok(result)
}

pub fn m_ui_hover(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let (at, target) = match p_str(&params, "target") {
        Some(query) => {
            let w = find_target(world, &query, &params)?;
            let c = w.center();
            (Vec2::new(c[0], c[1]) / scale_factor(world), Some(w))
        }
        None => (point(world, &params, "x", "y").map_err(|e| format!("{e}, or give 'target' (a widget's text)"))?, None),
    };
    let frames = p_f32(&params, "frames").map_or(20, |f| f.clamp(1.0, 600.0) as usize);
    let mut result = queue(world, synth::hover(at, frames, &modifiers(&params)?));
    if let Some(w) = target {
        result["hovered"] = widget_json(&w);
    }
    Ok(result)
}

pub fn m_ui_drag(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let from = pair(world, &params, "from")?;
    let to = pair(world, &params, "to")?;
    let steps = p_f32(&params, "steps").map_or(8, |s| s.clamp(2.0, 120.0) as usize);
    let mods = modifiers(&params)?;
    let mut frames = synth::drag(from, to, button(&params)?, steps);
    if !mods.is_empty() {
        // Hold the modifiers for the whole drag.
        let down: Frame = mods.iter().map(|(c, k)| synth::Synth::Key { code: *c, key: k.clone(), text: None, pressed: true }).collect();
        let up: Frame = mods.iter().map(|(c, k)| synth::Synth::Key { code: *c, key: k.clone(), text: None, pressed: false }).collect();
        frames.insert(0, down);
        frames.push(up);
    }
    Ok(queue(world, frames))
}

pub fn m_ui_scroll(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let at = point(world, &params, "x", "y")?;
    let lines = Vec2::new(p_f32(&params, "horizontal").unwrap_or(0.0), p_f32(&params, "lines").unwrap_or(-3.0));
    Ok(queue(world, synth::scroll(at, lines)))
}

pub fn m_ui_type(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let text = p_str(&params, "text").ok_or("'text' is required")?;
    if text.chars().count() > 2000 {
        return Err("'text' is limited to 2000 characters per call".into());
    }
    Ok(queue(world, synth::type_text(&text)))
}

pub fn m_ui_key(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let name = p_str(&params, "key").ok_or("'key' is required, e.g. Enter, Escape, Delete, F, S")?;
    let (code, key) = synth::parse_key(&name).ok_or_else(|| format!("unknown key '{name}'"))?;
    let hold = p_f32(&params, "hold_frames").map_or(0, |f| f.clamp(0.0, 3600.0) as usize);
    Ok(queue(world, synth::press_key(code, key, &modifiers(&params)?, hold)))
}
