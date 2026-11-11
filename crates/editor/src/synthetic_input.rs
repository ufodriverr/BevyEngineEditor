//! Synthetic mouse and keyboard input for the LLM API (`editor.ui_*`) and UI
//! tests. The events go into the editor's own input stream as the same Bevy
//! messages winit writes (`CursorMoved`, `MouseButtonInput`, `MouseWheel`,
//! `KeyboardInput`), so the real cursor never moves and the editor window can
//! stay in the background, unfocused. Like winit, each one is written twice:
//! as its own message (bevy_input, bevy_egui) and as a `WindowEvent`
//! (bevy_picking reads only those, so without them a game's bevy_ui buttons
//! never saw a synthetic click in the Game view).
//!
//! Events are queued in per-frame batches and fed one batch per frame in
//! `PreUpdate`, before bevy_egui reads input: egui needs a press and its
//! release in different frames to see a click, and a drag needs moves in
//! between. While batches are pending the editor requests redraws, so an
//! unfocused (reactive) window still runs them at full speed.

use std::collections::VecDeque;

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyCode, KeyboardInput, NativeKeyCode};
use bevy::input::mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel};
use bevy::input::touch::TouchPhase;
use bevy::prelude::*;
use bevy::window::{CursorMoved, PrimaryWindow, RequestRedraw, WindowEvent};
use bevy_egui::egui;

#[derive(Clone, Debug, PartialEq)]
pub enum Synth {
    /// Pointer to this window position (logical pixels, egui points).
    Move(Vec2),
    Button(MouseButton, bool),
    /// Scroll in lines (+y = up / away from the user).
    Wheel(Vec2),
    Key { code: KeyCode, key: Key, text: Option<String>, pressed: bool },
    /// Hold this batch until this many seconds have passed since the last
    /// synthetic button release. egui counts presses close together as one
    /// double / triple click, so separate clicks must not come too fast.
    Gap(f64),
}

/// egui's double-click window is 0.3 s, a triple click 0.6 s.
const SINGLE_CLICK_GAP: f64 = 0.32;
const DOUBLE_CLICK_GAP: f64 = 0.62;

pub type Frame = Vec<Synth>;

#[derive(Resource, Default)]
pub struct SyntheticInput {
    frames: VecDeque<Frame>,
    /// Where the last synthetic pointer move went.
    pub pointer: Option<Vec2>,
    /// Batches fed so far (for tests).
    pub fed: u64,
    /// Real time of the last fed batch.
    last_fed: f64,
    /// Real time of the last synthetic button release.
    last_release: f64,
    /// The editor window's OS cursor (physical pixels) while
    /// [`show_synthetic_cursor`] has replaced it for this frame.
    saved_os_cursor: Option<(Entity, Option<Vec2>)>,
    /// Synthetic mouse buttons that are down now.
    buttons_down: Vec<MouseButton>,
    /// Real time of the last synthetic button press.
    last_press: Option<f64>,
}

/// What [`draw_cursor`] paints: where the synthetic pointer is (logical
/// window pixels), whether a synthetic button is down, and how long ago the
/// last press was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawnCursor {
    pub at: Vec2,
    pub held: bool,
    pub since_press: Option<f64>,
}

impl SyntheticInput {
    pub fn queue(&mut self, frames: Vec<Frame>) -> usize {
        let n = frames.len();
        self.frames.extend(frames);
        n
    }

    pub fn pending(&self) -> usize {
        self.frames.len()
    }

    /// The synthetic pointer while synthetic input is in use (pending, or fed
    /// in the last 1.5 s): code that reads `Window::cursor_position` (the OS
    /// cursor) uses this instead, so Scene-view picking and drops follow it.
    pub fn pointer_override(&self, now: f64) -> Option<Vec2> {
        self.pointer.filter(|_| !self.frames.is_empty() || now - self.last_fed < 1.5)
    }

    /// A synthetic button went down or up at `now` (the feed says so).
    fn note_button(&mut self, button: MouseButton, pressed: bool, now: f64) {
        self.buttons_down.retain(|b| *b != button);
        if pressed {
            self.buttons_down.push(button);
            self.last_press = Some(now);
        } else {
            self.last_release = now;
        }
    }

    /// The cursor to draw: none until synthetic input has moved the pointer.
    pub fn drawn_cursor(&self, now: f64) -> Option<DrawnCursor> {
        let at = self.pointer?;
        Some(DrawnCursor { at, held: !self.buttons_down.is_empty(), since_press: self.last_press.map(|t| now - t) })
    }
}

/// The arrow's outline as two convex parts (head, tail), tip at `tip`,
/// `scale` 1 = 19 logical pixels tall (a standard pointer).
pub fn cursor_shape(tip: Vec2, scale: f32) -> [Vec<Vec2>; 2] {
    let at = |x: f32, y: f32| tip + Vec2::new(x, y) * scale;
    [vec![at(0.0, 0.0), at(0.0, 15.5), at(11.0, 11.2)], vec![at(3.4, 12.4), at(6.0, 11.2), at(9.2, 17.8), at(6.6, 19.0)]]
}

/// Seconds the ring that grows from a press stays.
const PRESS_RING_SECONDS: f64 = 0.35;

/// The cursor of synthetic input, painted over the whole editor UI while the
/// Recorder records: the real cursor never moves, and a window read back
/// from the GPU has no OS cursor in it, so without this a recorded demo
/// would not show what it clicks. An arrow at the synthetic pointer, a disc
/// while a synthetic button is down, and a ring that grows from each press.
/// (Screenshots are not recordings: they stay without it.)
pub fn draw_cursor(ctx: &egui::Context, world: &World) {
    if !crate::recorder::is_recording(world) {
        return;
    }
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let Some(cursor) = world.get_resource::<SyntheticInput>().and_then(|s| s.drawn_cursor(now)) else { return };
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::new("synthetic_cursor")));
    let tip = egui::pos2(cursor.at.x, cursor.at.y);
    let white = egui::Color32::WHITE;
    if cursor.held {
        painter.circle(tip, 11.0, white.gamma_multiply(0.22), egui::Stroke::new(1.5f32, white.gamma_multiply(0.85)));
    }
    if let Some(age) = cursor.since_press.filter(|a| (0.0..PRESS_RING_SECONDS).contains(a)) {
        let k = (age / PRESS_RING_SECONDS) as f32;
        painter.circle_stroke(tip, 7.0 + 17.0 * k, egui::Stroke::new(2.0f32, white.gamma_multiply(0.9 * (1.0 - k))));
        ctx.request_repaint();
    }
    const SCALE: f32 = 1.15;
    let parts = cursor_shape(cursor.at, SCALE).map(|part| part.into_iter().map(|p| egui::pos2(p.x, p.y)).collect::<Vec<_>>());
    // The dark outline first (both parts, grown by a stroke), then the white fill over it.
    let dark = egui::Color32::from_gray(16);
    for part in &parts {
        painter.add(egui::Shape::convex_polygon(part.clone(), dark, egui::Stroke::new(2.4f32, dark)));
    }
    for part in parts {
        painter.add(egui::Shape::convex_polygon(part, white, egui::Stroke::NONE));
    }
}

/// The editor window's cursor: the synthetic pointer while synthetic input is
/// in use, else the OS cursor. (Editor code runs outside the game's screen,
/// see [`crate::game_screen`], so the window is the editor's.)
pub fn cursor(synth: Option<&SyntheticInput>, now: f64, window: &Window) -> Option<Vec2> {
    synth.and_then(|s| s.pointer_override(now)).or_else(|| window.cursor_position())
}

/// [`cursor`] as a system parameter: the editor window's cursor in logical
/// window pixels (what `Camera::viewport_to_world` takes).
#[derive(bevy::ecs::system::SystemParam)]
pub struct EditorCursor<'w, 's> {
    windows: Query<'w, 's, &'static Window>,
    primary: Query<'w, 's, Entity, With<PrimaryWindow>>,
    editor_window: Res<'w, crate::EditorWindow>,
    synth: Option<Res<'w, SyntheticInput>>,
    time: Res<'w, Time<Real>>,
}

impl EditorCursor<'_, '_> {
    pub fn position(&self) -> Option<Vec2> {
        let window = self.editor_window.0.or_else(|| self.primary.iter().next())?;
        cursor(self.synth.as_deref(), self.time.elapsed_secs_f64(), self.windows.get(window).ok()?)
    }
}

/// A click: move there and press, hold the button for `hold` frames, then
/// release (twice for a double click), with modifier keys held around it.
/// A real click holds the button for a few frames; a press released the next
/// frame hid a bug where the editor took the pointer from the game mid-click.
pub fn click(at: Vec2, button: MouseButton, double: bool, hold: usize, modifiers: &[(KeyCode, Key)]) -> Vec<Frame> {
    let mut frames = Vec::new();
    if !modifiers.is_empty() {
        frames.push(modifiers.iter().map(|(c, k)| key_event(*c, k.clone(), None, true)).collect());
    }
    let gap = if double { DOUBLE_CLICK_GAP } else { SINGLE_CLICK_GAP };
    frames.push(vec![Synth::Gap(gap), Synth::Move(at), Synth::Button(button, true)]);
    frames.extend(std::iter::repeat_n(Vec::new(), hold));
    frames.push(vec![Synth::Button(button, false)]);
    if double {
        frames.push(vec![Synth::Button(button, true)]);
        frames.extend(std::iter::repeat_n(Vec::new(), hold));
        frames.push(vec![Synth::Button(button, false)]);
    }
    if !modifiers.is_empty() {
        frames.push(modifiers.iter().map(|(c, k)| key_event(*c, k.clone(), None, false)).collect());
    }
    frames
}

/// Rest the pointer at `at` for `frames` frames (no button), with modifier
/// keys held meanwhile: tooltips, hover cards, Ctrl+hover.
pub fn hover(at: Vec2, frames: usize, modifiers: &[(KeyCode, Key)]) -> Vec<Frame> {
    let mut out: Vec<Frame> = Vec::new();
    if !modifiers.is_empty() {
        out.push(modifiers.iter().map(|(c, k)| key_event(*c, k.clone(), None, true)).collect());
    }
    // A tiny wiggle so every frame has a pointer event (egui shows tooltips on still pointers too).
    for i in 0..frames.max(1) {
        out.push(vec![Synth::Move(at + Vec2::new(if i % 2 == 0 { 0.0 } else { 0.01 }, 0.0))]);
    }
    if !modifiers.is_empty() {
        out.push(modifiers.iter().map(|(c, k)| key_event(*c, k.clone(), None, false)).collect());
    }
    out
}

/// Press at `from`, move to `to` over `steps` frames, release there.
pub fn drag(from: Vec2, to: Vec2, button: MouseButton, steps: usize) -> Vec<Frame> {
    let steps = steps.max(2);
    let mut frames = vec![vec![Synth::Move(from)], vec![Synth::Button(button, true)]];
    for i in 1..=steps {
        frames.push(vec![Synth::Move(from.lerp(to, i as f32 / steps as f32))]);
    }
    // One still frame over the target, so drop targets see the hover first.
    frames.push(vec![Synth::Move(to)]);
    frames.push(vec![Synth::Button(button, false)]);
    frames
}

pub fn scroll(at: Vec2, lines: Vec2) -> Vec<Frame> {
    vec![vec![Synth::Move(at)], vec![Synth::Wheel(lines)]]
}

fn key_event(code: KeyCode, key: Key, text: Option<String>, pressed: bool) -> Synth {
    Synth::Key { code, key, text, pressed }
}

/// Type `text` character by character (press with the character, release).
pub fn type_text(text: &str) -> Vec<Frame> {
    let mut frames = Vec::new();
    for c in text.chars() {
        let (code, key) = match c {
            '\n' => (KeyCode::Enter, Key::Enter),
            '\t' => (KeyCode::Tab, Key::Tab),
            _ => (char_key_code(c), Key::Character(c.to_string().into())),
        };
        let text = (!c.is_control()).then(|| c.to_string());
        frames.push(vec![key_event(code, key.clone(), text, true)]);
        frames.push(vec![key_event(code, key, None, false)]);
    }
    frames
}

/// One key (`Enter`, `Escape`, `F5`, `S`…) with modifiers held.
/// Press and release a key; `hold` frames between the two keep it down (a
/// game sees `key_pressed` for that long, e.g. W to walk).
pub fn press_key(code: KeyCode, key: Key, modifiers: &[(KeyCode, Key)], hold: usize) -> Vec<Frame> {
    let mut frames = Vec::new();
    if !modifiers.is_empty() {
        frames.push(modifiers.iter().map(|(c, k)| key_event(*c, k.clone(), None, true)).collect());
    }
    // A printable key without Ctrl / Alt also types its character.
    let text = match &key {
        Key::Character(s) if !modifiers.iter().any(|(c, _)| is_command_modifier(*c)) => Some(s.to_string()),
        _ => None,
    };
    frames.push(vec![key_event(code, key.clone(), text, true)]);
    frames.extend(std::iter::repeat_n(Vec::new(), hold));
    frames.push(vec![key_event(code, key, None, false)]);
    if !modifiers.is_empty() {
        frames.push(modifiers.iter().map(|(c, k)| key_event(*c, k.clone(), None, false)).collect());
    }
    frames
}

fn is_command_modifier(code: KeyCode) -> bool {
    matches!(code, KeyCode::ControlLeft | KeyCode::ControlRight | KeyCode::AltLeft | KeyCode::AltRight | KeyCode::SuperLeft)
}

const LETTERS: [KeyCode; 26] = [
    KeyCode::KeyA, KeyCode::KeyB, KeyCode::KeyC, KeyCode::KeyD, KeyCode::KeyE, KeyCode::KeyF, KeyCode::KeyG,
    KeyCode::KeyH, KeyCode::KeyI, KeyCode::KeyJ, KeyCode::KeyK, KeyCode::KeyL, KeyCode::KeyM, KeyCode::KeyN,
    KeyCode::KeyO, KeyCode::KeyP, KeyCode::KeyQ, KeyCode::KeyR, KeyCode::KeyS, KeyCode::KeyT, KeyCode::KeyU,
    KeyCode::KeyV, KeyCode::KeyW, KeyCode::KeyX, KeyCode::KeyY, KeyCode::KeyZ,
];
const DIGITS: [KeyCode; 10] = [
    KeyCode::Digit0, KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4,
    KeyCode::Digit5, KeyCode::Digit6, KeyCode::Digit7, KeyCode::Digit8, KeyCode::Digit9,
];

fn char_key_code(c: char) -> KeyCode {
    let l = c.to_ascii_lowercase();
    match l {
        'a'..='z' => LETTERS[(l as u8 - b'a') as usize],
        '0'..='9' => DIGITS[(l as u8 - b'0') as usize],
        ' ' => KeyCode::Space,
        '-' => KeyCode::Minus,
        '.' => KeyCode::Period,
        ',' => KeyCode::Comma,
        '/' => KeyCode::Slash,
        _ => KeyCode::Unidentified(NativeKeyCode::Unidentified),
    }
}

/// A key name as an LLM would write it: `Enter`, `Escape`, `Tab`, `Backspace`,
/// `Delete`, `Space`, `ArrowUp`/`Up`…, `Home`, `End`, `PageUp`, `F1`–`F12`, or
/// a single character (`S`, `1`).
pub fn parse_key(name: &str) -> Option<(KeyCode, Key)> {
    let n = name.trim();
    let named = |code, key: Key| Some((code, key));
    match n.to_ascii_lowercase().as_str() {
        "enter" | "return" => named(KeyCode::Enter, Key::Enter),
        "escape" | "esc" => named(KeyCode::Escape, Key::Escape),
        "tab" => named(KeyCode::Tab, Key::Tab),
        "backspace" => named(KeyCode::Backspace, Key::Backspace),
        "delete" | "del" => named(KeyCode::Delete, Key::Delete),
        "space" => Some((KeyCode::Space, Key::Space)),
        "arrowup" | "up" => named(KeyCode::ArrowUp, Key::ArrowUp),
        "arrowdown" | "down" => named(KeyCode::ArrowDown, Key::ArrowDown),
        "arrowleft" | "left" => named(KeyCode::ArrowLeft, Key::ArrowLeft),
        "arrowright" | "right" => named(KeyCode::ArrowRight, Key::ArrowRight),
        "home" => named(KeyCode::Home, Key::Home),
        "end" => named(KeyCode::End, Key::End),
        "pageup" => named(KeyCode::PageUp, Key::PageUp),
        "pagedown" => named(KeyCode::PageDown, Key::PageDown),
        "f1" => named(KeyCode::F1, Key::F1),
        "f2" => named(KeyCode::F2, Key::F2),
        "f3" => named(KeyCode::F3, Key::F3),
        "f4" => named(KeyCode::F4, Key::F4),
        "f5" => named(KeyCode::F5, Key::F5),
        "f6" => named(KeyCode::F6, Key::F6),
        "f7" => named(KeyCode::F7, Key::F7),
        "f8" => named(KeyCode::F8, Key::F8),
        "f9" => named(KeyCode::F9, Key::F9),
        "f10" => named(KeyCode::F10, Key::F10),
        "f11" => named(KeyCode::F11, Key::F11),
        "f12" => named(KeyCode::F12, Key::F12),
        _ => {
            let mut chars = n.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            let c = c.to_ascii_lowercase();
            Some((char_key_code(c), Key::Character(c.to_string().into())))
        }
    }
}

/// `ctrl`, `shift`, `alt`.
pub fn parse_modifier(name: &str) -> Option<(KeyCode, Key)> {
    match name.trim().to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some((KeyCode::ControlLeft, Key::Control)),
        "shift" => Some((KeyCode::ShiftLeft, Key::Shift)),
        "alt" => Some((KeyCode::AltLeft, Key::Alt)),
        _ => None,
    }
}

/// PreUpdate, after Bevy reads input and before bevy_ui's focus pass: while
/// synthetic input is in use, the editor window's `Window` cursor is the
/// synthetic pointer for this frame, so bevy_ui `Interaction` (a game's
/// buttons in the Game view) and game code reading `Window::cursor_position`
/// follow it. Change detection is bypassed, and [`restore_os_cursor`] puts
/// the OS value back before bevy_winit compares the window with its cache in
/// `Last` (a changed cursor position there would move the real cursor).
pub fn show_synthetic_cursor(
    mut synth: ResMut<SyntheticInput>,
    time: Res<Time<Real>>,
    editor_window: Res<crate::EditorWindow>,
    primary: Query<Entity, With<PrimaryWindow>>,
    mut windows: Query<&mut Window>,
) {
    let Some(pointer) = synth.pointer_override(time.elapsed_secs_f64()) else { return };
    let Some(target) = editor_window.0.or_else(|| primary.iter().next()) else { return };
    let Ok(mut window) = windows.get_mut(target) else { return };
    let window = window.bypass_change_detection();
    synth.saved_os_cursor = Some((target, window.physical_cursor_position()));
    window.set_cursor_position(Some(pointer));
}

/// PostUpdate: the OS cursor position back (see [`show_synthetic_cursor`]).
pub fn restore_os_cursor(mut synth: ResMut<SyntheticInput>, mut windows: Query<&mut Window>) {
    let Some((target, saved)) = synth.saved_os_cursor.take() else { return };
    if let Ok(mut window) = windows.get_mut(target) {
        window.bypass_change_detection().set_physical_cursor_position(saved.map(|p| p.as_dvec2()));
    }
}

/// PreUpdate, before bevy_egui reads input: write the next batch of events.
pub fn feed_synthetic_input(world: &mut World) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let Some(mut s) = world.get_resource_mut::<SyntheticInput>() else { return };
    let wait = s.frames.front().and_then(|f| {
        f.iter().find_map(|e| match e {
            Synth::Gap(g) => Some(*g),
            _ => None,
        })
    });
    if wait.is_some_and(|g| now - s.last_release < g) {
        world.write_message(RequestRedraw);
        return;
    }
    let Some(batch) = s.frames.pop_front() else { return };
    let window = match world.get_resource::<crate::EditorWindow>().and_then(|w| w.0) {
        Some(w) => Some(w),
        None => world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next(),
    };
    let Some(window) = window else { return };
    for event in batch {
        match event {
            Synth::Move(position) => {
                let e = CursorMoved { window, position, delta: None };
                world.write_message(WindowEvent::CursorMoved(e.clone()));
                world.write_message(e);
                world.resource_mut::<SyntheticInput>().pointer = Some(position);
            }
            Synth::Button(button, pressed) => {
                let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
                let e = MouseButtonInput { button, state, window };
                world.write_message(WindowEvent::MouseButtonInput(e));
                world.write_message(e);
                world.resource_mut::<SyntheticInput>().note_button(button, pressed, now);
            }
            Synth::Gap(_) => {}
            Synth::Wheel(lines) => {
                let e = MouseWheel { unit: MouseScrollUnit::Line, x: lines.x, y: lines.y, window, phase: TouchPhase::Moved };
                world.write_message(WindowEvent::MouseWheel(e));
                world.write_message(e);
            }
            Synth::Key { code, key, text, pressed } => {
                let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
                let e = KeyboardInput { key_code: code, logical_key: key, state, text: text.map(Into::into), repeat: false, window };
                world.write_message(WindowEvent::KeyboardInput(e.clone()));
                world.write_message(e);
            }
        }
    }
    let mut s = world.resource_mut::<SyntheticInput>();
    s.fed += 1;
    s.last_fed = now;
    // Keep frames coming while the window is unfocused (reactive updates),
    // including one more after the last batch so its effect is drawn.
    world.write_message(RequestRedraw);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_and_drag_frames() {
        let c = click(Vec2::new(10.0, 20.0), MouseButton::Left, true, 0, &[parse_modifier("ctrl").unwrap()]);
        assert_eq!(c.len(), 6, "ctrl down, press, release, press, release, ctrl up: {c:?}");
        let held = click(Vec2::new(10.0, 20.0), MouseButton::Left, false, 3, &[]);
        assert_eq!(held.len(), 5, "press, three frames held, release: {held:?}");
        assert!(held[1..4].iter().all(Vec::is_empty));
        assert_eq!(held[4], vec![Synth::Button(MouseButton::Left, false)]);
        assert_eq!(
            c[1],
            vec![Synth::Gap(DOUBLE_CLICK_GAP), Synth::Move(Vec2::new(10.0, 20.0)), Synth::Button(MouseButton::Left, true)]
        );
        let d = drag(Vec2::ZERO, Vec2::new(100.0, 0.0), MouseButton::Left, 4);
        assert_eq!(d.first(), Some(&vec![Synth::Move(Vec2::ZERO)]));
        assert_eq!(d.last(), Some(&vec![Synth::Button(MouseButton::Left, false)]));
        assert!(d.contains(&vec![Synth::Move(Vec2::new(50.0, 0.0))]));
    }

    /// The drawn cursor follows the pointer and knows about presses.
    #[test]
    fn the_drawn_cursor_follows_presses() {
        let mut s = SyntheticInput::default();
        assert_eq!(s.drawn_cursor(1.0), None, "no pointer yet");
        s.pointer = Some(Vec2::new(40.0, 30.0));
        assert_eq!(s.drawn_cursor(1.0), Some(DrawnCursor { at: Vec2::new(40.0, 30.0), held: false, since_press: None }));
        s.note_button(MouseButton::Left, true, 2.0);
        assert_eq!(s.drawn_cursor(2.25), Some(DrawnCursor { at: Vec2::new(40.0, 30.0), held: true, since_press: Some(0.25) }));
        s.note_button(MouseButton::Left, false, 2.5);
        let after = s.drawn_cursor(3.0).unwrap();
        assert!(!after.held && after.since_press == Some(1.0));
        assert_eq!(s.last_release, 2.5, "a release still times the gap between clicks");
        // The arrow: its tip is the pointer, and it is a pointer's size.
        let [head, tail] = cursor_shape(Vec2::new(40.0, 30.0), 1.0);
        assert_eq!(head[0], Vec2::new(40.0, 30.0));
        let lowest = head.iter().chain(&tail).map(|p| p.y).fold(f32::MIN, f32::max);
        assert!((lowest - 49.0).abs() < 0.01, "19 pixels tall: {lowest}");
    }

    #[test]
    fn keys_and_text() {
        assert_eq!(parse_key("Enter").unwrap().0, KeyCode::Enter);
        assert_eq!(parse_key("s").unwrap().0, KeyCode::KeyS);
        assert_eq!(parse_key("F5").unwrap().0, KeyCode::F5);
        assert!(parse_key("NoSuchKey").is_none());
        let t = type_text("Hi");
        assert_eq!(t.len(), 4);
        assert!(matches!(&t[0][0], Synth::Key { code: KeyCode::KeyH, text: Some(s), pressed: true, .. } if s == "H"));
        // Ctrl+S does not type an "s".
        let k = press_key(KeyCode::KeyS, Key::Character("s".into()), &[parse_modifier("ctrl").unwrap()], 0);
        assert!(matches!(&k[1][0], Synth::Key { text: None, pressed: true, .. }));
    }
}
