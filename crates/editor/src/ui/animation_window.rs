//! The Animation window (Unity's, Window ▸ Animation, Ctrl+6): make and
//! edit property clips (`*.anim.ron`) of the selected object.
//!
//! - Toolbar: Preview (sample the clip on the object while editing; the
//!   scene goes back exactly when it ends, `anim_preview.rs`), Record (red:
//!   changes to the object or its children become keys at the playhead),
//!   go to start / previous key / previous frame / Play / next frame / next
//!   key / go to end, the playhead's frame, the clip dropdown (the clips of
//!   the object's Animation and its Animator's states; Create New Clip...),
//!   Samples (frame rate), wrap mode, Add Key (every track at the playhead),
//!   Add Event, Dopesheet / Curves, frames or seconds on the ruler.
//! - Left: the property list (one row per track, its value at the playhead:
//!   editing it sets a key), Add Property (every animatable field of the
//!   object and its children's components).
//! - Right: the time ruler (click or drag: the playhead; it turns Preview
//!   on), the events row, the summary row and a row of key diamonds per
//!   track (click / Ctrl-click / box-select, drag to move in time, Delete,
//!   Ctrl+C / Ctrl+V at the playhead, double-click a row: a key; right-click:
//!   tangents, delete), or the Curves view (the selected tracks' curves,
//!   keys draggable in time and value, tangent handles of selected keys).
//!
//! The wheel over the timeline zooms time about the pointer; Alt or middle
//! drag pans; over the property list it scrolls. Every edit goes through
//! `anim_clip_ops` (one undo step each; a drag is one).

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::animator::events::EventArgument;
use editor_runtime::property_clip::{ClipKey, PropertyClip, TangentMode, WrapMode};
use serde_json::{Value, json};

use super::{EditorTab, EditorUiState};
use crate::anim_clip_ops::{self as ops, FieldInfo};
use crate::anim_preview;
use crate::state::{Selection, set_status};

const ROW_H: f32 = 20.0;
const RULER_H: f32 = 22.0;
const EVENTS_H: f32 = 18.0;
const LEFT_W: f32 = 290.0;
const DIAMOND: f32 = 5.0;
const BACKGROUND: egui::Color32 = egui::Color32::from_gray(38);
const ROW_ALT: egui::Color32 = egui::Color32::from_gray(43);
const RULER_BG: egui::Color32 = egui::Color32::from_gray(52);
const TICK: egui::Color32 = egui::Color32::from_gray(120);
const TEXT: egui::Color32 = egui::Color32::from_gray(215);
const KEY: egui::Color32 = egui::Color32::from_gray(200);
const SUMMARY_KEY: egui::Color32 = egui::Color32::from_gray(150);
const SELECTED: egui::Color32 = egui::Color32::from_rgb(95, 170, 255);
const PLAYHEAD: egui::Color32 = egui::Color32::from_rgb(235, 70, 70);
const RECORDING: egui::Color32 = egui::Color32::from_rgb(200, 40, 40);
const EVENT: egui::Color32 = egui::Color32::from_gray(230);
const CLIP_END: egui::Color32 = egui::Color32::from_gray(90);

/// Dopesheet or Curves (Unity's two views).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CurveView {
    #[default]
    Dopesheet,
    Curves,
}

/// Which part of time the timeline shows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TimeView {
    /// Seconds at the left edge.
    start: f32,
    /// Points per second.
    pps: f32,
}

/// What the pointer is doing in the timeline (one at a time).
#[derive(Default)]
enum Gesture {
    #[default]
    Idle,
    /// Dragging the playhead on the ruler.
    Scrub,
    /// A selection rectangle from this point.
    BoxSelect { from: egui::Pos2 },
    /// Keys being moved: the clip when the drag began, the keys (track,
    /// key), where the drag started. Shown as a draft, saved on release.
    DragKeys { base: PropertyClip, keys: Vec<(usize, usize)>, origin: egui::Pos2 },
    /// A tangent handle of a key (Curves): out or in.
    DragTangent { base: PropertyClip, track: usize, key: usize, out: bool },
    /// An event being moved.
    DragEvent { base: PropertyClip, index: usize, origin: egui::Pos2 },
}

impl Gesture {
    fn name(&self) -> &'static str {
        match self {
            Gesture::Idle => "idle",
            Gesture::Scrub => "scrub",
            Gesture::BoxSelect { .. } => "box_select",
            Gesture::DragKeys { .. } => "drag_keys",
            Gesture::DragTangent { .. } => "drag_tangent",
            Gesture::DragEvent { .. } => "drag_event",
        }
    }
}

/// What a right-click was on (its context menu).
#[derive(Clone, Debug)]
enum MenuTarget {
    /// A key (the menu acts on the selection, which then holds it).
    Key,
    Row { track: usize, time: f32 },
    Event { index: usize },
    EventsRow { time: f32 },
}

/// The timeline as drawn last (screen points), for the API.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub clip: String,
    pub canvas: egui::Rect,
    pub ruler: egui::Rect,
    pub events_row: egui::Rect,
    pub summary: egui::Rect,
    pub origin_x: f32,
    pub view_start: f32,
    pub pps: f32,
    pub rows: Vec<(usize, String, egui::Rect, egui::Rect)>,
    pub keys: Vec<(usize, usize, f32, egui::Pos2)>,
    pub events: Vec<(usize, egui::Pos2)>,
    pub summary_keys: Vec<(f32, egui::Pos2)>,
    pub playhead_x: f32,
}

/// The window's state.
#[derive(Resource, Default)]
pub struct AnimationWindow {
    /// The object it shows, and the clip chosen for it.
    root: Option<Entity>,
    clip: Option<String>,
    /// The playhead while not previewing (seconds).
    time: f32,
    /// Selected keys: (track, time).
    selection: Vec<(usize, f32)>,
    /// Selected tracks (the Curves view shows them; none: all).
    tracks: Vec<usize>,
    /// The selected event (its editor is in the property list).
    event: Option<usize>,
    /// The event editor's text: (event, function, argument) being typed.
    event_text: Option<(usize, String, String)>,
    pub mode: CurveView,
    /// The ruler counts seconds, not frames.
    seconds: bool,
    /// None: fit the clip on the next draw.
    view: Option<TimeView>,
    /// The property list's scroll (points).
    scroll: f32,
    gesture: Gesture,
    menu: Option<MenuTarget>,
    /// Copied keys: (track, time from the first, key).
    clipboard: Vec<(usize, f32, ClipKey)>,
    /// The Create New Clip prompt (its name) while open.
    new_clip: Option<String>,
    /// The timeline was clicked last (its keys: Delete, Ctrl+C / V, Space).
    focused: bool,
    drawn: Option<Drawn>,
}

impl AnimationWindow {
    fn set_clip(&mut self, clip: Option<String>) {
        if self.clip != clip {
            self.selection.clear();
            self.tracks.clear();
            self.event = None;
            self.event_text = None;
            self.view = None;
            self.scroll = 0.0;
            self.gesture = Gesture::Idle;
        }
        self.clip = clip;
    }
}

/// Show the window on an object (selected) and a clip.
pub fn open(world: &mut World, root: Option<Entity>, clip: Option<&str>) {
    if let Some(e) = root {
        world.resource_mut::<Selection>().set(e);
    }
    let mut win = world.get_resource_or_insert_with(AnimationWindow::default);
    if root.is_some() {
        win.root = root;
    }
    if let Some(c) = clip {
        win.set_clip(Some(ops::normalize(c)));
    }
    super::request(world, super::UiRequest::ShowTab(EditorTab::Animation));
}

/// The object the window shows: the previewed one, else the selected
/// object's animated root (itself, or the nearest one above it with an
/// Animation or Animator).
fn shown_root(world: &mut World) -> Option<Entity> {
    if let Some(s) = anim_preview::session(world) {
        if world.get_entity(s.root).is_ok() {
            return Some(s.root);
        }
        // Its object is gone (deleted, another scene): the preview ends.
        if let Some(mut p) = world.get_resource_mut::<anim_preview::AnimPreview>() {
            p.state = anim_preview::PreviewState::Off;
        }
    }
    let sel = world.resource::<Selection>().primary().filter(|e| world.get_entity(*e).is_ok())?;
    if world.get::<editor_runtime::EditorOnly>(sel).is_some() {
        return None;
    }
    Some(ops::animated_root(world, sel))
}

/// Actions the UI asks for, run after drawing.
enum Action {
    SetTime(f32),
    TogglePreview,
    ToggleRecord,
    TogglePlay,
    SelectClip(String),
    SetKey { track: usize, value: f32, finished: bool },
    AddKeyAt { track: usize, time: f32 },
    AddKeysAtPlayhead,
    DeleteKeys(Vec<(usize, usize)>),
    SetTangents(Vec<(usize, usize)>, TangentMode),
    Draft(PropertyClip),
    Finish(&'static str),
    RemoveTrack(usize),
    AddProperty(FieldInfo),
    AddEvent(f32),
    DeleteEvent(usize),
    SetEvent { index: usize, function: String, argument: EventArgument },
    Settings { frame_rate: Option<f32>, wrap: Option<WrapMode>, length: Option<f32> },
    Paste,
}

pub fn animation_tab(ui: &mut egui::Ui, world: &mut World, _s: &mut EditorUiState) {
    world.get_resource_or_insert_with(AnimationWindow::default);
    let Some(root) = shown_root(world) else {
        world.resource_mut::<AnimationWindow>().drawn = None;
        ui.centered_and_justified(|ui| ui.weak("Select an object to animate it: its Animation's clips show here (Create adds one)."));
        return;
    };
    let root_name = crate::ops::entity_label(world, root);
    let clips = ops::clips_of(world, root);
    // The clip shown: the one chosen for this object, else its first.
    {
        let session_clip = anim_preview::session(world).map(|s| s.clip.clone());
        let mut win = world.resource_mut::<AnimationWindow>();
        if win.root != Some(root) {
            win.root = Some(root);
            let first = clips.first().cloned();
            win.set_clip(first);
        }
        if let Some(c) = session_clip {
            win.set_clip(Some(c));
        } else if win.clip.is_none() && !clips.is_empty() {
            win.set_clip(clips.first().cloned());
        }
    }
    let Some(rel) = world.resource::<AnimationWindow>().clip.clone() else {
        world.resource_mut::<AnimationWindow>().drawn = None;
        no_clip_ui(ui, world, root, &root_name);
        return;
    };
    let clip = match ops::current(world, &rel) {
        Ok(c) => c,
        Err(e) => {
            world.resource_mut::<AnimationWindow>().drawn = None;
            ui.colored_label(egui::Color32::from_rgb(230, 110, 110), e);
            if ui.button("Create New Clip...").clicked() {
                world.resource_mut::<AnimationWindow>().new_clip = Some("New Animation".into());
            }
            create_prompt(ui, world, root);
            return;
        }
    };
    let session = anim_preview::session(world).filter(|s| s.root == root && s.clip == rel).map(|s| (s.time, s.recording, s.playing, s.problems().to_vec()));
    let previewing = session.is_some();
    let (time, recording, playing) = session.as_ref().map_or((world.resource::<AnimationWindow>().time, false, false), |(t, r, p, _)| (*t, *r, *p));
    let problems = session.map(|s| s.3).unwrap_or_default();

    let mut actions: Vec<Action> = Vec::new();
    let mut win = std::mem::take(&mut *world.resource_mut::<AnimationWindow>());
    toolbar(ui, &mut win, &clip, &rel, &clips, time, previewing, recording, playing, &mut actions);
    if win.new_clip.is_some() {
        world.insert_resource(std::mem::take(&mut win));
        create_prompt(ui, world, root);
        win = std::mem::take(&mut *world.resource_mut::<AnimationWindow>());
    }
    if !problems.is_empty() {
        ui.colored_label(egui::Color32::from_rgb(230, 180, 90), format!("⚠ {} track(s) can't be bound on {root_name}: {}", problems.len(), problems.join("; ")));
    }
    let functions = script_functions(world, root);
    body(ui, world, &mut win, root, &rel, &clip, time, recording, &functions, &mut actions);
    world.insert_resource(win);
    apply(world, root, &rel, &clip, time, previewing, playing, recording, actions);
}

/// The object has no clip yet: Unity's "To begin animating ..., create an Animation Clip".
fn no_clip_ui(ui: &mut egui::Ui, world: &mut World, root: Entity, name: &str) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(format!("To begin animating {name}, create an Animation Clip."));
        ui.weak("It is saved under animations/ and played by the object's Animation component (added when missing).");
        if world.resource::<AnimationWindow>().new_clip.is_none() && ui.button("Create").clicked() {
            world.resource_mut::<AnimationWindow>().new_clip = Some(format!("{name} Animation").replace(['/', '\\'], "_"));
        }
    });
    create_prompt(ui, world, root);
}

/// The Create New Clip prompt (a name; the file goes to animations/).
fn create_prompt(ui: &mut egui::Ui, world: &mut World, root: Entity) {
    let Some(mut name) = world.resource::<AnimationWindow>().new_clip.clone() else { return };
    let mut create = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.label("New clip:");
        let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(200.0));
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            create = true;
        }
        ui.weak(".anim.ron in animations/");
        create |= ui.button("Create Clip").clicked();
        cancel = ui.button("Cancel").clicked();
    });
    world.resource_mut::<AnimationWindow>().new_clip = if cancel || create { None } else { Some(name.clone()) };
    if create {
        let file = name.trim().replace(['/', '\\', ':'], "_");
        if file.is_empty() {
            set_status(world, "Give the clip a name");
            return;
        }
        let rel = format!("animations/{file}.anim.ron");
        let clip = PropertyClip::new(&file, 1.0, 60.0);
        match ops::create_file(world, &rel, &clip).and_then(|_| ops::attach_to(world, root, &rel)) {
            Ok(()) => {
                world.resource_mut::<AnimationWindow>().set_clip(Some(rel.clone()));
                set_status(world, format!("Created {rel}"));
            }
            Err(e) => set_status(world, e),
        }
    }
}

fn frame_text(t: f32, clip: &PropertyClip, seconds: bool) -> String {
    if seconds {
        return format!("{t:.2}s");
    }
    let f = (t * clip.frame_rate).round() as i64;
    let fps = clip.frame_rate.round().max(1.0) as i64;
    format!("{}:{:02}", f / fps, f % fps)
}

#[allow(clippy::too_many_arguments)]
fn toolbar(
    ui: &mut egui::Ui,
    win: &mut AnimationWindow,
    clip: &PropertyClip,
    rel: &str,
    clips: &[String],
    time: f32,
    previewing: bool,
    recording: bool,
    playing: bool,
    actions: &mut Vec<Action>,
) {
    let frame = clip.frame_time();
    let key_times = all_key_times(clip);
    ui.horizontal_wrapped(|ui| {
        if ui.add(egui::Button::selectable(previewing, "Preview")).on_hover_text("Sample the clip on the object while editing (the scene goes back when it ends)").clicked() {
            actions.push(Action::TogglePreview);
        }
        let rec = egui::RichText::new("⏺").color(if recording { RECORDING } else { TEXT });
        if ui.add(egui::Button::selectable(recording, rec)).on_hover_text("Record: changes to the object or its children become keys at the playhead").clicked() {
            actions.push(Action::ToggleRecord);
        }
        ui.separator();
        if ui.button("|◀").on_hover_text("Go to the start").clicked() {
            actions.push(Action::SetTime(0.0));
        }
        if ui.button("◀ Key").on_hover_text("Previous key").clicked() {
            let prev = key_times.iter().rev().find(|t| **t < time - frame * 0.5).copied().unwrap_or(0.0);
            actions.push(Action::SetTime(prev));
        }
        if ui.button("◀").on_hover_text("Previous frame").clicked() {
            actions.push(Action::SetTime((time - frame).max(0.0)));
        }
        if ui.add(egui::Button::selectable(playing, if playing { "⏸" } else { "⏵" })).on_hover_text("Play the clip in the Scene view (Space)").clicked() {
            actions.push(Action::TogglePlay);
        }
        if ui.button("▶").on_hover_text("Next frame").clicked() {
            actions.push(Action::SetTime(time + frame));
        }
        if ui.button("Key ▶").on_hover_text("Next key").clicked() {
            let next = key_times.iter().find(|t| **t > time + frame * 0.5).copied().unwrap_or(clip.length);
            actions.push(Action::SetTime(next));
        }
        if ui.button("▶|").on_hover_text("Go to the end").clicked() {
            actions.push(Action::SetTime(clip.length));
        }
        let mut f = (time * clip.frame_rate).round() as i64;
        if ui.add(egui::DragValue::new(&mut f).range(0..=100_000).speed(0.5)).on_hover_text("The playhead's frame").changed() {
            actions.push(Action::SetTime(f as f32 / clip.frame_rate));
        }
        ui.separator();
        let name = crate::animator_ops::property_clip_name(rel).to_string();
        egui::ComboBox::from_id_salt("anim_window_clip").selected_text(name).width(150.0).show_ui(ui, |ui| {
            let mut listed: Vec<String> = clips.to_vec();
            if !listed.iter().any(|c| c == rel) {
                listed.push(rel.to_string());
            }
            for c in &listed {
                if ui.add(egui::Button::selectable(c == rel, crate::animator_ops::property_clip_name(c))).on_hover_text(c.as_str()).clicked() {
                    actions.push(Action::SelectClip(c.clone()));
                }
            }
            ui.separator();
            if ui.button("Create New Clip...").clicked() {
                win.new_clip = Some("New Animation".into());
            }
        });
        ui.label("Samples");
        let mut fps = clip.frame_rate;
        let r = ui.add(egui::DragValue::new(&mut fps).range(1.0..=240.0).speed(0.2).max_decimals(0));
        if r.changed() && (fps - clip.frame_rate).abs() > 1e-3 {
            actions.push(Action::Settings { frame_rate: Some(fps.round().max(1.0)), wrap: None, length: None });
        }
        ui.label("Length");
        let mut len = clip.length;
        if ui.add(egui::DragValue::new(&mut len).range(0.01..=3600.0).speed(0.01).max_decimals(3).suffix(" s")).changed() {
            actions.push(Action::Settings { frame_rate: None, wrap: None, length: Some(len.max(0.01)) });
        }
        egui::ComboBox::from_id_salt("anim_window_wrap").selected_text(clip.wrap_mode.label()).width(100.0).show_ui(ui, |ui| {
            for m in WrapMode::ALL {
                if ui.add(egui::Button::selectable(clip.wrap_mode == m, m.label())).clicked() {
                    actions.push(Action::Settings { frame_rate: None, wrap: Some(m), length: None });
                }
            }
        });
        ui.separator();
        if ui.button("Add Key").on_hover_text("A key on every property at the playhead").clicked() {
            actions.push(Action::AddKeysAtPlayhead);
        }
        if ui.button("Add Event").on_hover_text("An animation event at the playhead: the object's script gets fn on_anim_event(name, arg)").clicked() {
            actions.push(Action::AddEvent(time));
        }
        ui.separator();
        ui.selectable_value(&mut win.mode, CurveView::Dopesheet, "Dopesheet");
        ui.selectable_value(&mut win.mode, CurveView::Curves, "Curves");
        let units = if win.seconds { "Seconds" } else { "Frames" };
        if ui.button(units).on_hover_text("The ruler in frames (seconds:frames) or seconds").clicked() {
            win.seconds = !win.seconds;
        }
    });
}

/// Every key's time, sorted, without repeats.
fn all_key_times(clip: &PropertyClip) -> Vec<f32> {
    let mut v: Vec<f32> = clip.tracks.iter().flat_map(|t| t.keys.iter().map(|k| k.time)).collect();
    v.sort_by(|a, b| a.total_cmp(b));
    v.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
    v
}

/// The functions of the root's script (for events).
fn script_functions(world: &mut World, root: Entity) -> Vec<String> {
    let path = crate::ops::resolve_component_type(world, "Script").ok().and_then(|(t, _)| {
        let registry = world.resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        let rc = registry.get(t)?.data::<ReflectComponent>()?;
        let value = rc.reflect(world.get_entity(root).ok()?)?;
        value.reflect_path("path").ok()?.try_downcast_ref::<String>().cloned()
    });
    let Some(path) = path.filter(|p| !p.trim().is_empty()) else { return Vec::new() };
    let Ok(dir) = crate::project_ops::assets_dir(world) else { return Vec::new() };
    std::fs::read_to_string(dir.join(path)).map(|text| super::object_field::rhai_functions(&text).into_iter().map(|(n, _)| n).collect()).unwrap_or_default()
}

/// The colour of a curve: x / r red, y / g green, z / b blue, else yellow.
fn channel_color(field: &str) -> egui::Color32 {
    match field.rsplit('.').next().unwrap_or("") {
        "x" | "r" => egui::Color32::from_rgb(230, 90, 90),
        "y" | "g" => egui::Color32::from_rgb(110, 210, 110),
        "z" | "b" => egui::Color32::from_rgb(100, 150, 240),
        "w" | "a" => egui::Color32::from_gray(210),
        _ => egui::Color32::from_rgb(230, 200, 90),
    }
}

fn diamond(painter: &egui::Painter, c: egui::Pos2, size: f32, fill: egui::Color32) {
    let pts = vec![egui::pos2(c.x, c.y - size), egui::pos2(c.x + size, c.y), egui::pos2(c.x, c.y + size), egui::pos2(c.x - size, c.y)];
    painter.add(egui::Shape::convex_polygon(pts, fill, egui::Stroke::new(1.0f32, egui::Color32::from_gray(20))));
}

/// The ruler's step in frames for labels about 60 points apart.
fn tick_step(fps: f32, pps: f32) -> f32 {
    let frame_pts = pps / fps.max(1.0);
    for frames in [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1200.0, 3600.0] {
        if frames * frame_pts >= 60.0 {
            return frames;
        }
    }
    7200.0
}

#[allow(clippy::too_many_arguments)]
fn body(
    ui: &mut egui::Ui,
    world: &mut World,
    win: &mut AnimationWindow,
    root: Entity,
    rel: &str,
    clip: &PropertyClip,
    time: f32,
    recording: bool,
    functions: &[String],
    actions: &mut Vec<Action>,
) {
    let (area, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
    let left = egui::Rect::from_min_max(area.min, egui::pos2((area.left() + LEFT_W).min(area.right() - 120.0), area.bottom()));
    let canvas = egui::Rect::from_min_max(egui::pos2(left.right() + 1.0, area.top()), area.max);
    if canvas.width() < 40.0 || canvas.height() < RULER_H + EVENTS_H + ROW_H {
        return;
    }
    let ruler = egui::Rect::from_min_size(canvas.min, egui::vec2(canvas.width(), RULER_H));
    let events_row = egui::Rect::from_min_size(egui::pos2(canvas.left(), ruler.bottom()), egui::vec2(canvas.width(), EVENTS_H));
    let rows_top = events_row.bottom();
    let summary = egui::Rect::from_min_size(egui::pos2(canvas.left(), rows_top), egui::vec2(canvas.width(), ROW_H));
    let tracks_top = summary.bottom() - win.scroll;
    let view = *win.view.get_or_insert_with(|| {
        let pps = ((canvas.width() - 30.0) / clip.length.max(clip.frame_time())).clamp(20.0, 5000.0);
        TimeView { start: -10.0 / pps, pps }
    });
    let x_of = |t: f32| canvas.left() + (t - view.start) * view.pps;
    let t_of = |x: f32| view.start + (x - canvas.left()) / view.pps;
    let row_rect = |i: usize| egui::Rect::from_min_size(egui::pos2(canvas.left(), tracks_top + ROW_H * i as f32), egui::vec2(canvas.width(), ROW_H));
    let modifiers = ui.input(|i| i.modifiers);
    let toggle = modifiers.ctrl || modifiers.command || modifiers.shift;

    // ---- the property list (left) ----
    let painter = ui.painter_at(area);
    painter.rect_filled(left, 0.0, egui::Color32::from_gray(33));
    painter.text(egui::pos2(left.left() + 6.0, ruler.center().y), egui::Align2::LEFT_CENTER, format!("{}  ({} tracks)", clip.name, clip.tracks.len()), egui::FontId::proportional(12.0), TEXT);
    painter.text(egui::pos2(left.left() + 6.0, events_row.center().y), egui::Align2::LEFT_CENTER, "Events", egui::FontId::proportional(11.0), SUMMARY_KEY);
    let mut row_rects: Vec<(usize, String, egui::Rect, egui::Rect)> = Vec::new();
    let list_clip = egui::Rect::from_min_max(egui::pos2(left.left(), summary.bottom()), egui::pos2(left.right(), left.bottom() - 26.0));
    for (i, t) in clip.tracks.iter().enumerate() {
        let r = row_rect(i);
        let lr = egui::Rect::from_min_max(egui::pos2(left.left(), r.top()), egui::pos2(left.right(), r.bottom()));
        if lr.bottom() < list_clip.top() || lr.top() > list_clip.bottom() {
            continue;
        }
        let selected = win.tracks.contains(&i);
        if selected {
            painter.rect_filled(lr, 0.0, SELECTED.gamma_multiply(0.25));
        } else if i % 2 == 1 {
            painter.rect_filled(lr, 0.0, ROW_ALT);
        }
        if recording {
            painter.rect_filled(lr, 0.0, RECORDING.gamma_multiply(0.12));
        }
        let label_rect = egui::Rect::from_min_max(lr.min, egui::pos2(lr.right() - 86.0, lr.bottom()));
        let label = t.label();
        painter.with_clip_rect(label_rect).text(
            egui::pos2(label_rect.left() + 6.0, lr.center().y),
            egui::Align2::LEFT_CENTER,
            &label,
            egui::FontId::proportional(12.0),
            channel_color(&t.field).lerp_to_gamma(TEXT, 0.6),
        );
        let resp = ui.interact(label_rect, ui.id().with(("anim_track", i)), egui::Sense::click());
        if resp.clicked() {
            if toggle {
                if let Some(p) = win.tracks.iter().position(|x| *x == i) {
                    win.tracks.remove(p);
                } else {
                    win.tracks.push(i);
                }
            } else {
                win.tracks = vec![i];
            }
        }
        resp.on_hover_text(format!("{label}\nClick: select (the Curves view shows it) · Right-click: Remove Property")).context_menu(|ui| {
            if ui.button("Remove Property").clicked() {
                actions.push(Action::RemoveTrack(i));
                ui.close();
            }
            if ui.button("Add Key at the playhead").clicked() {
                actions.push(Action::AddKeyAt { track: i, time });
                ui.close();
            }
        });
        // Its value at the playhead: editing it sets a key there.
        let value_rect = egui::Rect::from_min_max(egui::pos2(lr.right() - 84.0, lr.top() + 1.0), egui::pos2(lr.right() - 22.0, lr.bottom() - 1.0));
        let mut v = t.sample(time).unwrap_or(0.0);
        let before = v;
        let r = ui.put(value_rect, egui::DragValue::new(&mut v).speed(if t.stepped { 0.05 } else { 0.01 }).max_decimals(3));
        if r.changed() && v != before {
            actions.push(Action::SetKey { track: i, value: v, finished: false });
        }
        if r.drag_stopped() || r.lost_focus() {
            actions.push(Action::Finish("Set Key"));
        }
        let key_btn = egui::Rect::from_min_max(egui::pos2(lr.right() - 20.0, lr.top() + 1.0), egui::pos2(lr.right() - 2.0, lr.bottom() - 1.0));
        let on_key = t.key_at(time, clip.frame_time() * 0.5).is_some();
        let kr = ui.interact(key_btn, ui.id().with(("anim_track_key", i)), egui::Sense::click());
        diamond(&painter, key_btn.center(), 4.0, if on_key { KEY } else { egui::Color32::from_gray(80) });
        if kr.on_hover_text("Add a key here at the playhead").clicked() {
            actions.push(Action::AddKeyAt { track: i, time });
        }
        row_rects.push((i, label, lr, value_rect));
    }
    // Scroll the list with the wheel over it.
    if ui.rect_contains_pointer(left) {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        let max = (clip.tracks.len() as f32 * ROW_H - (list_clip.height() - 4.0)).max(0.0);
        win.scroll = (win.scroll - dy).clamp(0.0, max);
    }
    // Add Property and the selected event's editor, at the bottom.
    let bottom = egui::Rect::from_min_max(egui::pos2(left.left() + 4.0, left.bottom() - 24.0), egui::pos2(left.right() - 4.0, left.bottom() - 2.0));
    let mut bottom_ui = ui.new_child(egui::UiBuilder::new().max_rect(bottom).layout(egui::Layout::left_to_right(egui::Align::Center)));
    add_property_menu(&mut bottom_ui, world, root, clip, actions);
    if let Some(i) = win.event.filter(|i| *i < clip.events.len()) {
        event_editor(&mut bottom_ui, i, clip, functions, &mut win.event_text, actions);
    }

    // ---- the timeline (right) ----
    let resp = ui.interact(canvas, ui.id().with("anim_timeline"), egui::Sense::click_and_drag());
    if ui.input(|i| i.pointer.any_pressed()) {
        win.focused = ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| canvas.contains(p));
    }
    // Zoom (wheel, about the pointer) and pan (Alt / middle drag).
    let mut new_view = view;
    if resp.contains_pointer() {
        let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let factor = pinch * (scroll * 0.0015).exp();
        if (factor - 1.0).abs() > 1e-4
            && let Some(p) = ui.ctx().pointer_hover_pos()
        {
            let under = t_of(p.x);
            new_view.pps = (view.pps * factor).clamp(5.0, 20000.0);
            new_view.start = under - (p.x - canvas.left()) / new_view.pps;
        }
    }
    if resp.dragged_by(egui::PointerButton::Middle) || (resp.dragged_by(egui::PointerButton::Primary) && modifiers.alt) {
        new_view.start -= resp.drag_delta().x / view.pps;
    }
    win.view = Some(new_view);

    let paint = ui.painter_at(canvas);
    paint.rect_filled(canvas, 0.0, BACKGROUND);
    if recording {
        paint.rect_filled(canvas, 0.0, RECORDING.gamma_multiply(0.08));
    }
    // Ruler.
    paint.rect_filled(ruler, 0.0, RULER_BG);
    let step_frames = tick_step(clip.frame_rate, view.pps);
    let step = step_frames / clip.frame_rate.max(1.0);
    let first = (view.start / step).floor() as i64;
    let last = (t_of(canvas.right()) / step).ceil() as i64;
    for k in first..=last.min(first + 400) {
        let t = k as f32 * step;
        if t < 0.0 {
            continue;
        }
        let x = x_of(t);
        paint.line_segment([egui::pos2(x, ruler.bottom() - 8.0), egui::pos2(x, ruler.bottom())], egui::Stroke::new(1.0f32, TICK));
        paint.line_segment([egui::pos2(x, ruler.bottom()), egui::pos2(x, canvas.bottom())], egui::Stroke::new(1.0f32, egui::Color32::from_gray(46)));
        paint.text(egui::pos2(x + 3.0, ruler.top() + 2.0), egui::Align2::LEFT_TOP, frame_text(t, clip, win.seconds), egui::FontId::proportional(10.0), TEXT);
    }
    // The clip's end.
    let end_x = x_of(clip.length);
    if end_x < canvas.right() {
        paint.rect_filled(egui::Rect::from_min_max(egui::pos2(end_x, ruler.bottom()), canvas.max), 0.0, egui::Color32::from_black_alpha(50));
        paint.line_segment([egui::pos2(end_x, ruler.top()), egui::pos2(end_x, canvas.bottom())], egui::Stroke::new(1.0f32, CLIP_END));
    }

    let pointer = ui.ctx().pointer_hover_pos();
    let press = ui.input(|i| i.pointer.press_origin());
    let mut drawn = Drawn {
        clip: rel.to_string(),
        canvas,
        ruler,
        events_row,
        summary,
        origin_x: canvas.left(),
        view_start: view.start,
        pps: view.pps,
        rows: row_rects,
        keys: Vec::new(),
        events: Vec::new(),
        summary_keys: Vec::new(),
        playhead_x: 0.0,
    };
    let snap = |t: f32| clip.snap(t.max(0.0));

    // Events row.
    paint.rect_filled(events_row, 0.0, egui::Color32::from_gray(44));
    for (i, e) in clip.events.iter().enumerate() {
        let x = x_of(e.time);
        let c = egui::pos2(x, events_row.center().y);
        let sel = win.event == Some(i);
        let flag = vec![egui::pos2(x - 3.0, events_row.top() + 2.0), egui::pos2(x + 3.0, events_row.top() + 2.0), egui::pos2(x + 3.0, events_row.bottom() - 6.0), egui::pos2(x, events_row.bottom() - 2.0), egui::pos2(x - 3.0, events_row.bottom() - 6.0)];
        paint.add(egui::Shape::convex_polygon(flag, if sel { SELECTED } else { EVENT }, egui::Stroke::new(1.0f32, egui::Color32::from_gray(20))));
        drawn.events.push((i, c));
    }
    let event_at = |p: egui::Pos2| -> Option<usize> {
        if !events_row.contains(p) {
            return None;
        }
        clip.events.iter().enumerate().filter(|(_, e)| (x_of(e.time) - p.x).abs() <= 5.0).map(|(i, _)| i).next()
    };

    // Summary row and track rows (Dopesheet) or the curves.
    paint.rect_filled(summary, 0.0, egui::Color32::from_gray(48));
    let key_times = all_key_times(clip);
    for t in &key_times {
        let c = egui::pos2(x_of(*t), summary.center().y);
        let all_sel = clip.tracks.iter().enumerate().all(|(ti, tr)| tr.key_at(*t, 1e-4).is_none() || win.selection.iter().any(|(s, st)| *s == ti && (st - t).abs() < 1e-4));
        diamond(&paint, c, DIAMOND, if all_sel && !win.selection.is_empty() { SELECTED } else { SUMMARY_KEY });
        drawn.summary_keys.push((*t, c));
    }
    let rows_area = egui::Rect::from_min_max(egui::pos2(canvas.left(), summary.bottom()), canvas.max);
    let rows_paint = ui.painter_at(rows_area);
    let curves = win.mode == CurveView::Curves;
    // The Curves view's value range: every shown curve (with a margin).
    let shown: Vec<usize> = if win.tracks.is_empty() { (0..clip.tracks.len()).collect() } else { win.tracks.iter().copied().filter(|i| *i < clip.tracks.len()).collect() };
    let (vmin, vmax) = value_range(clip, &shown);
    let plot = rows_area.shrink2(egui::vec2(0.0, 10.0));
    let y_of_v = |v: f32| plot.bottom() - (v - vmin) / (vmax - vmin) * plot.height();
    let v_of_y = |y: f32| vmin + (plot.bottom() - y) / plot.height() * (vmax - vmin);
    let vscale = plot.height() / (vmax - vmin);
    if curves {
        // Zero line and the curves.
        if vmin < 0.0 && vmax > 0.0 {
            rows_paint.line_segment([egui::pos2(rows_area.left(), y_of_v(0.0)), egui::pos2(rows_area.right(), y_of_v(0.0))], egui::Stroke::new(1.0f32, egui::Color32::from_gray(70)));
        }
        rows_paint.text(egui::pos2(rows_area.left() + 4.0, plot.top()), egui::Align2::LEFT_TOP, format!("{vmax:.2}"), egui::FontId::proportional(10.0), SUMMARY_KEY);
        rows_paint.text(egui::pos2(rows_area.left() + 4.0, plot.bottom()), egui::Align2::LEFT_BOTTOM, format!("{vmin:.2}"), egui::FontId::proportional(10.0), SUMMARY_KEY);
        for &ti in &shown {
            let t = &clip.tracks[ti];
            let color = channel_color(&t.field);
            let mut pts = Vec::new();
            let mut x = rows_area.left();
            while x <= rows_area.right() {
                if let Some(v) = t.sample(t_of(x)) {
                    pts.push(egui::pos2(x, y_of_v(v)));
                }
                x += 2.0;
            }
            rows_paint.add(egui::Shape::line(pts, egui::Stroke::new(1.5f32, color)));
            for (ki, k) in t.keys.iter().enumerate() {
                let c = egui::pos2(x_of(k.time), y_of_v(k.value));
                let sel = win.selection.iter().any(|(s, st)| *s == ti && (st - k.time).abs() < 1e-4);
                rows_paint.circle_filled(c, if sel { 4.5 } else { 3.5 }, if sel { SELECTED } else { color });
                drawn.keys.push((ti, ki, k.time, c));
                if sel && !t.stepped && k.mode != TangentMode::Constant {
                    for (out, slope) in [(false, k.in_tangent), (true, k.out_tangent)] {
                        let h = tangent_handle(c, slope, view.pps, vscale, out);
                        rows_paint.line_segment([c, h], egui::Stroke::new(1.0f32, egui::Color32::from_gray(180)));
                        rows_paint.circle_filled(h, 3.0, egui::Color32::from_gray(220));
                    }
                }
            }
        }
    } else {
        for (ti, t) in clip.tracks.iter().enumerate() {
            let r = row_rect(ti);
            if r.bottom() < rows_area.top() || r.top() > rows_area.bottom() {
                continue;
            }
            if ti % 2 == 1 {
                rows_paint.rect_filled(r, 0.0, ROW_ALT);
            }
            for (ki, k) in t.keys.iter().enumerate() {
                let c = egui::pos2(x_of(k.time), r.center().y);
                let sel = win.selection.iter().any(|(s, st)| *s == ti && (st - k.time).abs() < 1e-4);
                diamond(&rows_paint, c, DIAMOND, if sel { SELECTED } else { KEY });
                drawn.keys.push((ti, ki, k.time, c));
            }
        }
    }
    let key_at = |p: egui::Pos2| -> Option<(usize, usize)> {
        if !rows_area.contains(p) {
            return None;
        }
        drawn.keys.iter().filter(|(.., c)| (c.x - p.x).abs() <= DIAMOND + 2.0 && (c.y - p.y).abs() <= DIAMOND + 2.0).map(|(t, k, ..)| (*t, *k)).next()
    };
    let summary_at = |p: egui::Pos2| -> Option<f32> {
        if !summary.contains(p) {
            return None;
        }
        key_times.iter().copied().find(|t| (x_of(*t) - p.x).abs() <= DIAMOND + 2.0)
    };
    let track_row_at = |p: egui::Pos2| -> Option<usize> {
        if curves || !rows_area.contains(p) || p.y < tracks_top {
            return None;
        }
        let i = ((p.y - tracks_top) / ROW_H).floor() as usize;
        (i < clip.tracks.len()).then_some(i)
    };
    // A selected key's tangent handle under the pointer (Curves).
    let handle_at = |p: egui::Pos2| -> Option<(usize, usize, bool)> {
        if !curves {
            return None;
        }
        for &(ti, ki, _, c) in &drawn.keys {
            let sel = win.selection.iter().any(|(s, st)| *s == ti && (st - clip.tracks[ti].keys[ki].time).abs() < 1e-4);
            if !sel {
                continue;
            }
            let k = clip.tracks[ti].keys[ki];
            for (out, slope) in [(false, k.in_tangent), (true, k.out_tangent)] {
                if tangent_handle(c, slope, view.pps, vscale, out).distance(p) <= 5.0 {
                    return Some((ti, ki, out));
                }
            }
        }
        None
    };

    // ---- pointer ----
    if resp.drag_started_by(egui::PointerButton::Primary) && !modifiers.alt {
        let from = press.unwrap_or(canvas.center());
        win.gesture = if ruler.contains(from) {
            Gesture::Scrub
        } else if let Some((track, key, out)) = handle_at(from) {
            Gesture::DragTangent { base: clip.clone(), track, key, out }
        } else if let Some(i) = event_at(from) {
            win.event = Some(i);
            Gesture::DragEvent { base: clip.clone(), index: i, origin: from }
        } else if let Some((ti, ki)) = key_at(from) {
            let time_of = clip.tracks[ti].keys[ki].time;
            if !win.selection.iter().any(|(s, st)| *s == ti && (st - time_of).abs() < 1e-4) {
                if !toggle {
                    win.selection.clear();
                }
                win.selection.push((ti, time_of));
            }
            Gesture::DragKeys { base: clip.clone(), keys: selected_keys(clip, &win.selection), origin: from }
        } else if let Some(t) = summary_at(from) {
            win.selection = keys_at_time(clip, t);
            Gesture::DragKeys { base: clip.clone(), keys: selected_keys(clip, &win.selection), origin: from }
        } else {
            Gesture::BoxSelect { from }
        };
    }
    let mut box_rect = None;
    let stopped = resp.drag_stopped();
    win.gesture = match std::mem::take(&mut win.gesture) {
        Gesture::Idle => Gesture::Idle,
        Gesture::Scrub => {
            if let Some(p) = pointer {
                actions.push(Action::SetTime(snap(t_of(p.x))));
            }
            if stopped { Gesture::Idle } else { Gesture::Scrub }
        }
        Gesture::BoxSelect { from } => {
            let r = egui::Rect::from_two_pos(from, pointer.unwrap_or(from));
            if stopped {
                if !toggle {
                    win.selection.clear();
                }
                for &(ti, _, t, c) in &drawn.keys {
                    if r.contains(c) && !win.selection.iter().any(|(s, st)| *s == ti && (st - t).abs() < 1e-4) {
                        win.selection.push((ti, t));
                    }
                }
                Gesture::Idle
            } else {
                box_rect = Some(r);
                Gesture::BoxSelect { from }
            }
        }
        Gesture::DragKeys { base, keys, origin } => {
            let to = pointer.unwrap_or(origin);
            let dt = base.snap(t_of(to.x) - t_of(origin.x));
            let dv = if curves { v_of_y(to.y) - v_of_y(origin.y) } else { 0.0 };
            // Keys can't go before 0: the leftmost stops there.
            let earliest = keys.iter().filter_map(|(t, k)| base.tracks.get(*t).and_then(|tr| tr.keys.get(*k)).map(|k| k.time)).fold(f32::INFINITY, f32::min);
            let dt = if earliest.is_finite() { dt.max(-earliest) } else { dt };
            let mut c = base.clone();
            c.move_keys(&keys, dt, dv);
            if stopped {
                win.selection = keys.iter().filter_map(|(t, k)| base.tracks.get(*t).and_then(|tr| tr.keys.get(*k)).map(|k| (*t, base.snap(k.time + dt)))).collect();
                actions.push(Action::Draft(c));
                actions.push(Action::Finish("Move Keys"));
                Gesture::Idle
            } else {
                if dt != 0.0 || dv != 0.0 {
                    actions.push(Action::Draft(c));
                }
                Gesture::DragKeys { base, keys, origin }
            }
        }
        Gesture::DragTangent { base, track, key, out } => {
            if let (Some(p), Some(k)) = (pointer, base.tracks.get(track).and_then(|t| t.keys.get(key))) {
                let kc = egui::pos2(x_of(k.time), y_of_v(k.value));
                let d = p - kc;
                let dx = if out { d.x.max(1.0) } else { d.x.min(-1.0) };
                let slope = (-d.y / vscale) / (dx / view.pps);
                let mut c = base.clone();
                // Shift (or a Broken key) moves one side only.
                if k.mode == TangentMode::Broken || modifiers.shift {
                    let (i, o) = if out { (None, Some(slope)) } else { (Some(slope), None) };
                    c.set_tangent(track, key, TangentMode::Broken, i, o);
                } else {
                    c.set_tangent(track, key, TangentMode::Free, Some(slope), None);
                }
                actions.push(Action::Draft(c));
            }
            if stopped {
                actions.push(Action::Finish("Edit Tangent"));
                Gesture::Idle
            } else {
                Gesture::DragTangent { base, track, key, out }
            }
        }
        Gesture::DragEvent { base, index, origin } => {
            let to = pointer.unwrap_or(origin);
            let dt = t_of(to.x) - t_of(origin.x);
            let mut c = base.clone();
            if let Some(e) = c.events.get_mut(index) {
                e.time = base.snap((e.time + dt).max(0.0));
            }
            if stopped {
                c.refresh();
                actions.push(Action::Draft(c));
                actions.push(Action::Finish("Move Event"));
                Gesture::Idle
            } else {
                if dt != 0.0 {
                    actions.push(Action::Draft(c));
                }
                Gesture::DragEvent { base, index, origin }
            }
        }
    };
    if resp.clicked() {
        let p = resp.interact_pointer_pos().unwrap_or(canvas.center());
        if ruler.contains(p) {
            actions.push(Action::SetTime(snap(t_of(p.x))));
        } else if let Some(i) = event_at(p) {
            win.event = Some(i);
        } else if let Some((ti, ki)) = key_at(p) {
            let t = clip.tracks[ti].keys[ki].time;
            let already = win.selection.iter().position(|(s, st)| *s == ti && (st - t).abs() < 1e-4);
            match (toggle, already) {
                (true, Some(i)) => {
                    win.selection.remove(i);
                }
                (true, None) => win.selection.push((ti, t)),
                (false, _) => win.selection = vec![(ti, t)],
            }
            win.event = None;
        } else if let Some(t) = summary_at(p) {
            win.selection = keys_at_time(clip, t);
        } else if !toggle {
            win.selection.clear();
            win.event = None;
        }
    }
    if resp.double_clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        if let Some(track) = track_row_at(p).filter(|_| key_at(p).is_none()) {
            actions.push(Action::AddKeyAt { track, time: snap(t_of(p.x)) });
        } else if curves
            && key_at(p).is_none()
            && let Some(&track) = shown.first()
        {
            actions.push(Action::AddKeyAt { track, time: snap(t_of(p.x)) });
        } else if events_row.contains(p) && event_at(p).is_none() {
            actions.push(Action::AddEvent(snap(t_of(p.x))));
        }
    }
    if resp.secondary_clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        win.menu = if let Some((track, key)) = key_at(p) {
            let t = clip.tracks[track].keys[key].time;
            if !win.selection.iter().any(|(s, st)| *s == track && (st - t).abs() < 1e-4) {
                win.selection = vec![(track, t)];
            }
            Some(MenuTarget::Key)
        } else if let Some(index) = event_at(p) {
            win.event = Some(index);
            Some(MenuTarget::Event { index })
        } else if events_row.contains(p) {
            Some(MenuTarget::EventsRow { time: snap(t_of(p.x)) })
        } else {
            track_row_at(p).map(|track| MenuTarget::Row { track, time: snap(t_of(p.x)) })
        };
    }
    let menu = win.menu.clone();
    let selection = selected_keys(clip, &win.selection);
    resp.context_menu(|ui| match &menu {
        Some(MenuTarget::Key) => {
            if ui.button("Delete Key").clicked() {
                actions.push(Action::DeleteKeys(selection.clone()));
                ui.close();
            }
            ui.separator();
            ui.weak("Both Tangents");
            for m in TangentMode::ALL {
                let name = match m {
                    TangentMode::Auto => "Clamped Auto",
                    TangentMode::Free => "Free Smooth",
                    TangentMode::Linear => "Linear",
                    TangentMode::Constant => "Constant",
                    TangentMode::Broken => "Broken",
                };
                if ui.button(name).clicked() {
                    actions.push(Action::SetTangents(selection.clone(), m));
                    ui.close();
                }
            }
        }
        Some(MenuTarget::Row { track, time }) => {
            if ui.button("Add Key").clicked() {
                actions.push(Action::AddKeyAt { track: *track, time: *time });
                ui.close();
            }
            if !selection.is_empty() && ui.button("Delete Keys").clicked() {
                actions.push(Action::DeleteKeys(selection.clone()));
                ui.close();
            }
        }
        Some(MenuTarget::Event { index }) => {
            if ui.button("Delete Event").clicked() {
                actions.push(Action::DeleteEvent(*index));
                ui.close();
            }
        }
        Some(MenuTarget::EventsRow { time }) => {
            if ui.button("Add Animation Event").clicked() {
                actions.push(Action::AddEvent(*time));
                ui.close();
            }
        }
        None => {
            ui.weak("Right-click a key, a row or the events row");
        }
    });

    // Keys (the timeline was clicked last).
    if win.focused && !ui.ctx().egui_wants_keyboard_input() {
        if !selection.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete) || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)) {
            actions.push(Action::DeleteKeys(selection.clone()));
        } else if win.event.is_some() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
            actions.push(Action::DeleteEvent(win.event.unwrap_or(0)));
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::C)) && !selection.is_empty() {
            let first = selection.iter().filter_map(|(t, k)| clip.tracks.get(*t).and_then(|tr| tr.keys.get(*k))).map(|k| k.time).fold(f32::INFINITY, f32::min);
            win.clipboard = selection.iter().filter_map(|(t, k)| clip.tracks.get(*t).and_then(|tr| tr.keys.get(*k)).map(|key| (*t, key.time - first, *key))).collect();
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::V)) && !win.clipboard.is_empty() {
            actions.push(Action::Paste);
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
            actions.push(Action::TogglePlay);
        }
    }

    // Box and playhead on top.
    if let Some(r) = box_rect {
        paint.rect_filled(r, 0.0, SELECTED.gamma_multiply(0.12));
        paint.rect_stroke(r, 0.0, egui::Stroke::new(1.0f32, SELECTED), egui::StrokeKind::Inside);
    }
    let px = x_of(time);
    let ph = if recording { RECORDING } else { PLAYHEAD };
    paint.line_segment([egui::pos2(px, ruler.top()), egui::pos2(px, canvas.bottom())], egui::Stroke::new(1.5f32, ph));
    paint.rect_filled(egui::Rect::from_center_size(egui::pos2(px, ruler.center().y), egui::vec2(8.0, RULER_H - 6.0)), 2.0, ph);
    drawn.playhead_x = px;
    win.drawn = Some(drawn);
}

/// A tangent handle's end (screen), 40 points from the key along its slope.
fn tangent_handle(key: egui::Pos2, slope: f32, pps: f32, vscale: f32, out: bool) -> egui::Pos2 {
    let d = egui::vec2(pps, -slope * vscale);
    let d = if d.length() > 1e-6 { d.normalized() * 40.0 } else { egui::vec2(40.0, 0.0) };
    if out { key + d } else { key - d }
}

/// The lowest and highest value the shown curves reach (a margin around).
fn value_range(clip: &PropertyClip, shown: &[usize]) -> (f32, f32) {
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for &i in shown {
        let t = &clip.tracks[i];
        for k in &t.keys {
            lo = lo.min(k.value);
            hi = hi.max(k.value);
        }
        for s in 0..=64 {
            if let Some(v) = t.sample(clip.length * s as f32 / 64.0) {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
    }
    if !lo.is_finite() {
        return (-1.0, 1.0);
    }
    if hi - lo < 1e-3 {
        return (lo - 1.0, hi + 1.0);
    }
    let m = (hi - lo) * 0.1;
    (lo - m, hi + m)
}

/// The selected keys as (track, key index) now.
fn selected_keys(clip: &PropertyClip, sel: &[(usize, f32)]) -> Vec<(usize, usize)> {
    sel.iter().filter_map(|(t, time)| Some((*t, clip.tracks.get(*t)?.key_at(*time, 1e-4)?))).collect()
}

/// Every track's key at `t` (a summary diamond).
fn keys_at_time(clip: &PropertyClip, t: f32) -> Vec<(usize, f32)> {
    clip.tracks.iter().enumerate().filter_map(|(i, tr)| tr.key_at(t, 1e-4).map(|k| (i, tr.keys[k].time))).collect()
}

/// Add Property: every animatable field of the object and its children,
/// by object and component.
fn add_property_menu(ui: &mut egui::Ui, world: &mut World, root: Entity, clip: &PropertyClip, actions: &mut Vec<Action>) {
    ui.menu_button("Add Property", |ui| {
        let fields = ops::animatable_fields(world, root);
        let mut objects: Vec<String> = Vec::new();
        for f in &fields {
            if !objects.contains(&f.path) {
                objects.push(f.path.clone());
            }
        }
        let root_name = crate::ops::entity_label(world, root);
        for obj in objects {
            let title = if obj.is_empty() { root_name.clone() } else { obj.clone() };
            ui.menu_button(title, |ui| {
                let mut components: Vec<&str> = Vec::new();
                for f in fields.iter().filter(|f| f.path == obj) {
                    if !components.contains(&f.component.as_str()) {
                        components.push(&f.component);
                    }
                }
                for comp in components {
                    ui.menu_button(comp, |ui| {
                        for f in fields.iter().filter(|f| f.path == obj && f.component == comp) {
                            let animated = f.channel_fields().iter().all(|ch| clip.find_track(&f.path, &f.component, ch).is_some());
                            if ui.add_enabled(!animated, egui::Button::new(f.label())).on_hover_text(f.channel_fields().join(", ")).clicked() {
                                actions.push(Action::AddProperty(f.clone()));
                                ui.close();
                            }
                        }
                    });
                }
            });
        }
    });
}

/// The selected event's function (from the object's script, or typed) and argument.
fn event_editor(
    ui: &mut egui::Ui,
    index: usize,
    clip: &PropertyClip,
    functions: &[String],
    text: &mut Option<(usize, String, String)>,
    actions: &mut Vec<Action>,
) {
    let e = &clip.events[index];
    let arg_of = |a: &EventArgument| match a {
        EventArgument::None => String::new(),
        EventArgument::Float(v) => format!("{v}"),
        EventArgument::Int(v) => format!("{v}"),
        EventArgument::String(s) => s.clone(),
    };
    if text.as_ref().is_none_or(|(i, ..)| *i != index) {
        *text = Some((index, e.function.clone(), arg_of(&e.argument)));
    }
    let Some((_, function, arg)) = text.as_mut() else { return };
    let mut picked: Option<String> = None;
    ui.label("Event");
    egui::ComboBox::from_id_salt("anim_event_function").selected_text(if function.is_empty() { "(function)" } else { function.as_str() }).width(80.0).show_ui(ui, |ui| {
        if functions.is_empty() {
            ui.weak("The object has no Script with functions: type a name");
        }
        for f in functions {
            if ui.add(egui::Button::selectable(f == function, f.as_str())).clicked() {
                picked = Some(f.clone());
            }
        }
    });
    let r = ui.add(egui::TextEdit::singleline(function).desired_width(70.0).hint_text("name"));
    let ra = ui.add(egui::TextEdit::singleline(arg).desired_width(50.0).hint_text("arg"));
    if let Some(p) = picked {
        *function = p;
    }
    let commit = r.lost_focus() || ra.lost_focus() || *function != e.function && !r.has_focus();
    if !commit {
        return;
    }
    let argument = match arg.trim() {
        "" => EventArgument::None,
        s => match (s.parse::<i32>(), s.parse::<f32>()) {
            (Ok(i), _) => EventArgument::Int(i),
            (_, Ok(f)) => EventArgument::Float(f),
            _ => EventArgument::String(s.to_string()),
        },
    };
    if *function != e.function || argument != e.argument {
        actions.push(Action::SetEvent { index, function: function.trim().to_string(), argument });
    }
}

/// Run the UI's actions (after drawing, with the whole world).
#[allow(clippy::too_many_arguments)]
fn apply(world: &mut World, root: Entity, rel: &str, clip: &PropertyClip, time: f32, previewing: bool, playing: bool, recording: bool, actions: Vec<Action>) {
    let report = |world: &mut World, r: Result<(), String>| {
        if let Err(e) = r {
            set_status(world, e);
        }
    };
    for a in actions {
        match a {
            Action::SetTime(t) => {
                let t = clip.snap(t.max(0.0));
                if previewing {
                    anim_preview::set_time(world, t);
                } else {
                    world.resource_mut::<AnimationWindow>().time = t;
                    // Unity: moving the playhead turns Preview on.
                    let r = anim_preview::start(world, root, rel, t);
                    report(world, r);
                }
            }
            Action::TogglePreview => {
                if previewing {
                    anim_preview::stop(world);
                } else {
                    let r = anim_preview::start(world, root, rel, time);
                    report(world, r);
                }
            }
            Action::ToggleRecord => {
                if !previewing && let Err(e) = anim_preview::start(world, root, rel, time) {
                    set_status(world, e);
                    continue;
                }
                let r = anim_preview::set_recording(world, !recording);
                report(world, r);
            }
            Action::TogglePlay => {
                if !previewing && let Err(e) = anim_preview::start(world, root, rel, time) {
                    set_status(world, e);
                    continue;
                }
                anim_preview::set_playing(world, !playing);
            }
            Action::SelectClip(c) => {
                if anim_preview::session(world).is_some() {
                    anim_preview::stop(world);
                }
                world.resource_mut::<AnimationWindow>().set_clip(Some(c));
            }
            Action::SetKey { track, value, finished } => {
                let Ok(mut c) = ops::current(world, rel) else { continue };
                c.set_key(track, time, value);
                ops::draft(world, rel, c);
                if finished {
                    ops::finish_draft(world, rel, "Set Key");
                }
            }
            Action::AddKeyAt { track, time: t } => {
                let Some(tr) = clip.tracks.get(track).cloned() else { continue };
                // The curve's value there, else the property's value now.
                let v = tr.sample(t).or_else(|| ops::read_field(world, root, &tr.path, &tr.component, &tr.field).ok().map(|x| x.0)).unwrap_or(0.0);
                let r = ops::edit(world, rel, "Add Key", |c| {
                    c.set_key(track, t, v);
                    Ok(())
                });
                report(world, r);
            }
            Action::AddKeysAtPlayhead => {
                let values: Vec<Option<f32>> = clip
                    .tracks
                    .iter()
                    .map(|t| t.sample(time).or_else(|| ops::read_field(world, root, &t.path, &t.component, &t.field).ok().map(|x| x.0)))
                    .collect();
                let r = ops::edit(world, rel, "Add Key", |c| {
                    for (i, v) in values.iter().enumerate() {
                        if let Some(v) = v {
                            c.set_key(i, time, *v);
                        }
                    }
                    Ok(())
                });
                report(world, r);
            }
            Action::DeleteKeys(keys) => {
                let r = ops::edit(world, rel, "Delete Keys", |c| {
                    let mut keys = keys.clone();
                    // Highest index first, so the others stay where they are.
                    keys.sort_by(|a, b| b.cmp(a));
                    for (t, k) in keys {
                        c.remove_key(t, k);
                    }
                    Ok(())
                });
                world.resource_mut::<AnimationWindow>().selection.clear();
                report(world, r);
            }
            Action::SetTangents(keys, mode) => {
                let r = ops::edit(world, rel, "Set Tangents", |c| {
                    for (t, k) in &keys {
                        c.set_tangent(*t, *k, mode, None, None);
                    }
                    Ok(())
                });
                report(world, r);
            }
            Action::Draft(c) => ops::draft(world, rel, c),
            Action::Finish(label) => ops::finish_draft(world, rel, label),
            Action::RemoveTrack(i) => {
                let r = ops::edit(world, rel, "Remove Property", |c| {
                    if i < c.tracks.len() {
                        c.tracks.remove(i);
                    }
                    Ok(())
                });
                {
                    let mut win = world.resource_mut::<AnimationWindow>();
                    win.selection.clear();
                    win.tracks.clear();
                }
                report(world, r);
            }
            Action::AddProperty(f) => {
                let r = ops::add_property(world, rel, root, &f.path, &f.component, &f.property);
                report(world, r.map(|_| ()));
            }
            Action::AddEvent(t) => {
                let r = ops::edit(world, rel, "Add Event", |c| Ok(c.add_event(t, "", EventArgument::None)));
                if let Ok(i) = &r {
                    world.resource_mut::<AnimationWindow>().event = Some(*i);
                }
                report(world, r.map(|_| ()));
            }
            Action::DeleteEvent(i) => {
                let r = ops::edit(world, rel, "Delete Event", |c| {
                    if i < c.events.len() {
                        c.events.remove(i);
                    }
                    Ok(())
                });
                world.resource_mut::<AnimationWindow>().event = None;
                report(world, r);
            }
            Action::SetEvent { index, function, argument } => {
                let r = ops::edit(world, rel, "Edit Event", |c| {
                    let e = c.events.get_mut(index).ok_or("no such event")?;
                    e.function = function.clone();
                    e.argument = argument.clone();
                    Ok(())
                });
                report(world, r);
            }
            Action::Settings { frame_rate, wrap, length } => {
                let r = ops::edit(world, rel, "Clip Settings", |c| {
                    if let Some(f) = frame_rate {
                        c.frame_rate = f;
                    }
                    if let Some(w) = wrap {
                        c.wrap_mode = w;
                    }
                    if let Some(l) = length {
                        c.length = l;
                    }
                    Ok(())
                });
                report(world, r);
            }
            Action::Paste => {
                let board = world.resource::<AnimationWindow>().clipboard.clone();
                let r = ops::edit(world, rel, "Paste Keys", |c| {
                    for (t, dt, k) in &board {
                        if let Some(i) = c.set_key(*t, time + dt, k.value) {
                            let mode = k.mode;
                            c.set_tangent(*t, i, mode, Some(k.in_tangent), Some(k.out_tangent));
                        }
                    }
                    Ok(())
                });
                report(world, r);
            }
        }
    }
}

/// The window as drawn last, when it shows `rel` (window pixels, for
/// `editor.ui_click` / `ui_drag` on an `editor.screenshot region=window`).
pub fn drawn_json(world: &World, rel: &str) -> Option<Value> {
    let win = world.get_resource::<AnimationWindow>()?;
    let d = win.drawn.as_ref().filter(|d| d.clip == rel)?;
    let ppp = world.resource::<crate::state::EditorState>().pixels_per_point.max(0.1);
    let pt = |p: egui::Pos2| json!([p.x * ppp, p.y * ppp]);
    let rect = |r: egui::Rect| json!([r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp]);
    Some(json!({
        "canvas": rect(d.canvas),
        "ruler": rect(d.ruler),
        "events_row": rect(d.events_row),
        "summary": rect(d.summary),
        "mode": match win.mode { CurveView::Dopesheet => "dopesheet", CurveView::Curves => "curves" },
        "gesture": win.gesture.name(),
        // x of a time t (pixels): origin_x + (t - view_start) * pixels_per_second.
        "origin_x": d.origin_x * ppp,
        "view_start": d.view_start,
        "pixels_per_second": d.pps * ppp,
        "playhead_x": d.playhead_x * ppp,
        "rows": d.rows.iter().map(|(t, label, r, v)| json!({ "track": t, "label": label, "rect": rect(*r), "value_field": rect(*v) })).collect::<Vec<_>>(),
        "keys": d.keys.iter().map(|(t, k, time, c)| json!({ "track": t, "key": k, "time": time, "center": pt(*c) })).collect::<Vec<_>>(),
        "summary_keys": d.summary_keys.iter().map(|(t, c)| json!({ "time": t, "center": pt(*c) })).collect::<Vec<_>>(),
        "events": d.events.iter().map(|(i, c)| json!({ "index": i, "center": pt(*c) })).collect::<Vec<_>>(),
        "selection": win.selection.iter().map(|(t, time)| json!({ "track": t, "time": time })).collect::<Vec<_>>(),
        "selected_event": win.event,
    }))
}
