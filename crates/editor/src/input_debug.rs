//! What the game's input devices report right now (Unity's Input Debugger):
//! the keyboard, the mouse and each connected gamepad. Read by the Input
//! Debugger panel as it draws and by `editor.input_actions`; nothing is
//! collected while neither asks.

use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct GamepadSnapshot {
    pub entity: Entity,
    pub name: String,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    pub left_stick: Vec2,
    pub right_stick: Vec2,
    pub dpad: Vec2,
    /// Analog triggers, 0..1.
    pub left_trigger: f32,
    pub right_trigger: f32,
    pub buttons: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceSnapshot {
    /// Keys held, by Bevy's names (`KeyW`, `Space`).
    pub keys: Vec<String>,
    pub mouse_buttons: Vec<String>,
    /// In the window, in pixels (none while the cursor is outside it).
    pub cursor: Option<Vec2>,
    /// This frame's movement (pixels) and wheel.
    pub mouse_motion: Vec2,
    pub scroll: Vec2,
    pub gamepads: Vec<GamepadSnapshot>,
}

pub fn snapshot(world: &mut World) -> DeviceSnapshot {
    let mut s = DeviceSnapshot::default();
    if let Some(keys) = world.get_resource::<ButtonInput<KeyCode>>() {
        s.keys = keys.get_pressed().map(|k| format!("{k:?}")).collect();
        s.keys.sort();
    }
    if let Some(mouse) = world.get_resource::<ButtonInput<MouseButton>>() {
        s.mouse_buttons = mouse.get_pressed().map(|b| format!("{b:?}")).collect();
    }
    s.mouse_motion = world.get_resource::<AccumulatedMouseMotion>().map_or(Vec2::ZERO, |m| m.delta);
    s.scroll = world.get_resource::<AccumulatedMouseScroll>().map_or(Vec2::ZERO, |m| m.delta);
    let mut windows = world.query_filtered::<&Window, With<PrimaryWindow>>();
    s.cursor = windows.iter(world).next().and_then(Window::cursor_position);
    let mut pads = world.query::<(Entity, &Gamepad, Option<&Name>)>();
    for (entity, pad, name) in pads.iter(world) {
        let mut buttons: Vec<String> = pad.get_pressed().map(|b| format!("{b:?}")).collect();
        buttons.sort();
        s.gamepads.push(GamepadSnapshot {
            entity,
            name: name.map_or_else(|| format!("Gamepad {entity}"), |n| n.as_str().to_string()),
            vendor_id: pad.vendor_id(),
            product_id: pad.product_id(),
            left_stick: pad.left_stick(),
            right_stick: pad.right_stick(),
            dpad: pad.dpad(),
            left_trigger: pad.get(GamepadButton::LeftTrigger2).unwrap_or(0.0),
            right_trigger: pad.get(GamepadButton::RightTrigger2).unwrap_or(0.0),
            buttons,
        });
    }
    s
}

pub fn to_json(s: &DeviceSnapshot) -> Value {
    let v2 = |v: Vec2| json!([v.x, v.y]);
    json!({
        "keyboard": s.keys,
        "mouse": {
            "buttons": s.mouse_buttons,
            "cursor": s.cursor.map(v2),
            "motion": v2(s.mouse_motion),
            "scroll": v2(s.scroll),
        },
        "gamepads": s.gamepads.iter().map(|g| json!({
            "id": g.entity.to_bits(),
            "name": g.name,
            "vendor_id": g.vendor_id,
            "product_id": g.product_id,
            "left_stick": v2(g.left_stick),
            "right_stick": v2(g.right_stick),
            "dpad": v2(g.dpad),
            "left_trigger": g.left_trigger,
            "right_trigger": g.right_trigger,
            "buttons": g.buttons,
        })).collect::<Vec<_>>(),
    })
}
