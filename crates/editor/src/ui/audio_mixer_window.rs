//! The Audio Mixer window (Window > Audio > Audio Mixer, Unity's Audio
//! Mixer): a `*.mixer.ron` file as channel strips.
//!
//! * Toolbar: which mixer (the project's mixer files), + New Mixer.
//! * Left: Snapshots (click one: the faders edit it, and while playing the
//!   game moves to it; "(start)" is the one the game starts at; + adds a copy
//!   of the selected one; right-click: Set as Start Snapshot, Rename,
//!   Delete), Groups (the tree; + adds a group under the selected one;
//!   right-click: Add Child Group, Rename, Move Under, Expose Volume to
//!   Scripts, Delete), Exposed Parameters (what scripts set with
//!   `mixer_set`; right-click: Rename, Remove).
//! * Strips: one per group, in tree order: a dB fader (-80 .. +20; -80 is
//!   off) and a typed value for the selected snapshot, M(ute) S(olo)
//!   B(ypass), and while playing the volume the game uses now. bevy_audio
//!   gives no sound levels, so there is no level meter.
//!
//! Every change goes through `mixer_ops::apply_ops`: a fader drag is one
//! undo step when let go, and the running game hears it at once (Unity's
//! Edit in Play Mode; the file keeps it).

use std::sync::Arc;

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::audio_mixer::{AudioMixer, AudioMixers, MAX_DB, MIN_DB, MixerAction, MixerLive, MixerOp, split_output};
use serde_json::{Value, json};

use super::{EditorTab, EditorUiState};
use crate::mixer_ops;

/// What is being renamed in the lists.
#[derive(Clone, Debug, PartialEq)]
enum Renaming {
    Group(String),
    Snapshot(String),
    Param(String),
}

impl Renaming {
    fn op(&self, new_name: String) -> MixerOp {
        match self {
            Renaming::Group(name) => MixerOp::RenameGroup { name: name.clone(), new_name },
            Renaming::Snapshot(name) => MixerOp::RenameSnapshot { name: name.clone(), new_name },
            Renaming::Param(name) => MixerOp::RenameExposed { name: name.clone(), new_name },
        }
    }
}

struct Rename {
    target: Renaming,
    text: String,
    /// The text field takes the keys on its first frame.
    focus: bool,
}

/// One group's strip as drawn last (screen points).
#[derive(Clone, Debug)]
struct Strip {
    group: String,
    fader: egui::Rect,
    mute: egui::Rect,
    solo: egui::Rect,
    bypass: egui::Rect,
}

/// The window as drawn last, for `editor.mixer_info`.
#[derive(Clone, Debug, Default)]
struct Drawn {
    rel: String,
    strips: Vec<Strip>,
    snapshots: Vec<(String, egui::Rect)>,
    groups: Vec<(String, egui::Rect)>,
}

#[derive(Resource, Default)]
pub struct AudioMixerWindow {
    /// The mixer shown (relative to assets/).
    pub path: Option<String>,
    /// The snapshot the faders edit (None: the start snapshot).
    pub snapshot: Option<String>,
    /// The group selected in the tree (+ adds under it).
    group: Option<String>,
    renaming: Option<Rename>,
    drawn: Option<Drawn>,
}

/// What the window asked for this frame (done after drawing, with the world).
enum Action {
    Open(String),
    Create,
    Ops { ops: Vec<MixerOp>, finished: bool },
    /// A fader was let go: write the draft (one undo step).
    Flush,
    SelectSnapshot(String),
    Live(MixerAction),
}

/// Show `rel` in the Audio Mixer window.
pub fn open(world: &mut World, rel: &str) {
    let rel = mixer_ops::normalize(rel);
    let mut win = world.get_resource_or_insert_with(AudioMixerWindow::default);
    if win.path.as_deref() != Some(rel.as_str()) {
        win.snapshot = None;
        win.group = None;
        win.renaming = None;
    }
    win.path = Some(rel);
    super::request(world, super::UiRequest::ShowTab(EditorTab::AudioMixer));
}

fn playing(world: &World) -> bool {
    world.get_resource::<State<editor_runtime::SimulationState>>().is_some_and(|s| *s.get() != editor_runtime::SimulationState::Editing)
}

pub fn audio_mixer_tab(ui: &mut egui::Ui, world: &mut World, _s: &mut EditorUiState) {
    world.get_resource_or_insert_with(AudioMixerWindow::default);
    let files = mixer_ops::project_mixers(world);
    let rel = world.resource::<AudioMixerWindow>().path.clone();
    let is_playing = playing(world);
    let mut actions: Vec<Action> = Vec::new();

    ui.horizontal(|ui| {
        let shown = rel.clone().unwrap_or_else(|| "Pick a mixer".to_string());
        egui::ComboBox::from_id_salt("audio_mixer_file").selected_text(shown).width(220.0).show_ui(ui, |ui| {
            for f in &files {
                let label = match &f.error {
                    Some(_) => format!("{} (can't be read)", f.path),
                    None => f.path.clone(),
                };
                if ui.selectable_label(rel.as_deref() == Some(f.path.as_str()), label).clicked() {
                    actions.push(Action::Open(f.path.clone()));
                }
            }
            if files.is_empty() {
                ui.weak("No mixers in the project yet");
            }
        });
        if ui.button("+ New Mixer").on_hover_text("A mixer in assets/audio/: Master with Music, SFX, UI and Voice, their volumes exposed to scripts").clicked() {
            actions.push(Action::Create);
        }
        if let Some(r) = &rel {
            if mixer_ops::has_draft(world, r) {
                ui.weak("(editing...)");
            }
            if is_playing {
                ui.weak("Playing: changes are heard now and kept in the file (Edit in Play Mode)");
            }
        }
    });
    ui.separator();

    match rel {
        None => {
            world.resource_mut::<AudioMixerWindow>().drawn = None;
            ui.centered_and_justified(|ui| {
                ui.weak("No Audio Mixer open.\nPick one above, double-click a .mixer.ron file in Assets, or make one with + New Mixer.")
            });
        }
        Some(rel) => match mixer_ops::current(world, &rel) {
            Err(e) => {
                world.resource_mut::<AudioMixerWindow>().drawn = None;
                ui.colored_label(egui::Color32::from_rgb(230, 110, 110), e);
            }
            Ok(mixer) => {
                let live = if is_playing { world.resource::<AudioMixers>().live(&rel).cloned() } else { None };
                let mut win = world.resource_mut::<AudioMixerWindow>();
                draw(ui, &rel, &mixer, live.as_ref(), &mut win, &mut actions);
            }
        },
    }

    for a in actions {
        do_action(world, a);
    }
}

fn do_action(world: &mut World, action: Action) {
    let rel = world.resource::<AudioMixerWindow>().path.clone();
    let result = match action {
        Action::Open(path) => {
            open(world, &path);
            Ok(())
        }
        Action::Create => {
            match crate::project_ops::assets_dir(world) {
                Ok(root) => mixer_ops::new_mixer_file(world, &root.join("audio"), "new_mixer"),
                Err(e) => crate::state::set_status(world, e),
            }
            Ok(())
        }
        Action::Ops { ops, finished } => match &rel {
            Some(r) => mixer_ops::apply_ops(world, r, &ops, finished).map(|_| ()),
            None => Ok(()),
        },
        Action::Flush => match &rel {
            Some(r) => mixer_ops::save(world, r),
            None => Ok(()),
        },
        Action::SelectSnapshot(name) => {
            world.resource_mut::<AudioMixerWindow>().snapshot = Some(name.clone());
            // Playing: the game moves to it (Unity: the selected snapshot is the one heard).
            match (&rel, playing(world)) {
                (Some(r), true) => mixer_ops::live_request(world, r, MixerAction::TransitionTo { snapshot: name, seconds: 0.0 }),
                _ => Ok(()),
            }
        }
        Action::Live(a) => match &rel {
            Some(r) => mixer_ops::live_request(world, r, a),
            None => Ok(()),
        },
    };
    if let Err(e) = result {
        crate::state::set_status(world, e);
    }
}

/// A name not taken: "Group", "Group 1", "Group 2" ...
fn unique_name<'a>(taken: impl Iterator<Item = &'a str> + Clone, base: &str) -> String {
    if !taken.clone().any(|t| t == base) {
        return base.to_string();
    }
    (1..).map(|n| format!("{base} {n}")).find(|n| !taken.clone().any(|t| t == n)).unwrap_or_else(|| base.to_string())
}

/// The row being renamed: a text field (Enter renames; Escape or a click
/// elsewhere cancels). False when `target` isn't being renamed.
fn rename_row(ui: &mut egui::Ui, win: &mut AudioMixerWindow, target: &Renaming, actions: &mut Vec<Action>) -> bool {
    let Some(rename) = win.renaming.as_mut().filter(|r| r.target == *target) else { return false };
    let r = ui.add(egui::TextEdit::singleline(&mut rename.text).desired_width(150.0));
    if rename.focus {
        r.request_focus();
        rename.focus = false;
    }
    if r.lost_focus() {
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let text = rename.text.trim().to_string();
        let op = rename.target.op(text.clone());
        win.renaming = None;
        if enter && !text.is_empty() {
            actions.push(Action::Ops { ops: vec![op], finished: true });
        }
    }
    true
}

fn start_rename(win: &mut AudioMixerWindow, target: Renaming, current: &str) {
    win.renaming = Some(Rename { target, text: current.to_string(), focus: true });
}

fn draw(ui: &mut egui::Ui, rel: &str, mixer: &AudioMixer, live: Option<&MixerLive>, win: &mut AudioMixerWindow, actions: &mut Vec<Action>) {
    let snapshot = win.snapshot.clone().filter(|s| mixer.snapshot(s).is_some()).unwrap_or_else(|| mixer.start_snapshot.clone());
    let mut drawn = Drawn { rel: rel.to_string(), ..default() };
    egui::Panel::left("audio_mixer_lists").resizable(true).default_size(240.0).size_range(160.0..=420.0).show_inside(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("audio_mixer_lists_scroll").auto_shrink([false, false]).show(ui, |ui| {
            snapshots_list(ui, mixer, &snapshot, live, win, actions, &mut drawn);
            ui.separator();
            groups_list(ui, mixer, win, actions, &mut drawn);
            ui.separator();
            exposed_list(ui, mixer, live, win, actions);
            let problems = mixer.problems();
            if !problems.is_empty() {
                ui.separator();
                for p in problems {
                    ui.colored_label(egui::Color32::from_rgb(230, 110, 110), p);
                }
            }
        });
    });
    egui::CentralPanel::no_frame().show_inside(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("Faders edit");
            ui.strong(&snapshot);
            match live {
                Some(l) => {
                    let at = match l.blend_progress() {
                        Some(t) => format!("the game is moving to {} ({:.0}%)", l.target_snapshot(), t * 100.0),
                        None => format!("the game is at {}", l.target_snapshot()),
                    };
                    ui.weak(at);
                }
                None => {
                    ui.weak("(pick a snapshot on the left)");
                }
            }
        });
        egui::ScrollArea::horizontal().id_salt("audio_mixer_strips").auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for row in mixer.rows() {
                    strip(ui, mixer, &row.name, row.parent.as_deref(), &snapshot, live, actions, &mut drawn);
                }
            });
        });
    });
    win.drawn = Some(drawn);
}

fn snapshots_list(
    ui: &mut egui::Ui,
    mixer: &AudioMixer,
    selected: &str,
    live: Option<&MixerLive>,
    win: &mut AudioMixerWindow,
    actions: &mut Vec<Action>,
    drawn: &mut Drawn,
) {
    ui.horizontal(|ui| {
        ui.strong("Snapshots");
        if ui.small_button("+").on_hover_text("Add a snapshot: a copy of the selected one's volumes").clicked() {
            let name = unique_name(mixer.snapshots.iter().map(|s| s.name.as_str()), "Snapshot");
            actions.push(Action::Ops { ops: vec![MixerOp::AddSnapshot { name: name.clone(), copy_from: Some(selected.to_string()) }], finished: true });
            actions.push(Action::SelectSnapshot(name));
        }
    });
    for s in &mixer.snapshots {
        let target = Renaming::Snapshot(s.name.clone());
        if rename_row(ui, win, &target, actions) {
            continue;
        }
        let mut text = s.name.clone();
        if s.name == mixer.start_snapshot {
            text.push_str(" (start)");
        }
        if live.is_some_and(|l| l.target_snapshot() == s.name) {
            text.push_str(" - playing");
        }
        let r = ui
            .selectable_label(s.name == selected, text)
            .on_hover_text("The faders edit this snapshot; while playing the game moves to it. Double-click to rename.");
        drawn.snapshots.push((s.name.clone(), r.rect));
        if r.clicked() {
            actions.push(Action::SelectSnapshot(s.name.clone()));
        }
        if r.double_clicked() {
            start_rename(win, target.clone(), &s.name);
        }
        r.context_menu(|ui| {
            if ui.add_enabled(s.name != mixer.start_snapshot, egui::Button::new("Set as Start Snapshot")).clicked() {
                actions.push(Action::Ops { ops: vec![MixerOp::SetStartSnapshot { name: s.name.clone() }], finished: true });
                ui.close();
            }
            if ui.button("Transition Here in 1 s").on_hover_text("While playing: blend the game's mixer to this snapshot").clicked() {
                actions.push(Action::Live(MixerAction::TransitionTo { snapshot: s.name.clone(), seconds: 1.0 }));
                ui.close();
            }
            if ui.button("Rename").clicked() {
                start_rename(win, target.clone(), &s.name);
                ui.close();
            }
            if ui.add_enabled(mixer.snapshots.len() > 1, egui::Button::new("Delete")).clicked() {
                actions.push(Action::Ops { ops: vec![MixerOp::RemoveSnapshot { name: s.name.clone() }], finished: true });
                ui.close();
            }
        });
    }
}

fn groups_list(ui: &mut egui::Ui, mixer: &AudioMixer, win: &mut AudioMixerWindow, actions: &mut Vec<Action>, drawn: &mut Drawn) {
    let names = mixer.group_names();
    let selected = win.group.clone().filter(|g| names.contains(g));
    ui.horizontal(|ui| {
        ui.strong("Groups");
        let parent = selected.clone().unwrap_or_else(|| mixer.master.name.clone());
        if ui.small_button("+").on_hover_text(format!("Add a group under {parent}")).clicked() {
            let name = unique_name(names.iter().map(String::as_str), "Group");
            actions.push(Action::Ops { ops: vec![MixerOp::AddGroup { name, parent: Some(parent) }], finished: true });
        }
    });
    for row in mixer.rows() {
        let target = Renaming::Group(row.name.clone());
        ui.horizontal(|ui| {
            ui.add_space(row.depth as f32 * 14.0);
            if rename_row(ui, win, &target, actions) {
                return;
            }
            let exposed = mixer.exposed.iter().find(|e| e.group == row.name).map(|e| e.name.clone());
            let r = ui.selectable_label(selected.as_deref() == Some(row.name.as_str()), &row.name).on_hover_text(match &exposed {
                Some(p) => format!("Its volume is exposed to scripts as {p}. Right-click for more."),
                None => "Right-click: add a child group, rename, move, expose its volume, delete".to_string(),
            });
            drawn.groups.push((row.name.clone(), r.rect));
            if r.clicked() {
                win.group = Some(row.name.clone());
            }
            if r.double_clicked() && row.parent.is_some() {
                start_rename(win, target.clone(), &row.name);
            }
            r.context_menu(|ui| {
                if ui.button("Add Child Group").clicked() {
                    let name = unique_name(names.iter().map(String::as_str), "Group");
                    actions.push(Action::Ops { ops: vec![MixerOp::AddGroup { name, parent: Some(row.name.clone()) }], finished: true });
                    ui.close();
                }
                if ui.button("Rename").clicked() {
                    start_rename(win, target.clone(), &row.name);
                    ui.close();
                }
                if row.parent.is_some() {
                    ui.menu_button("Move Under", |ui| {
                        // Not itself, nor a group under it.
                        for other in names.iter().filter(|o| !mixer.chain(o).iter().any(|g| g.name == row.name)) {
                            if ui.button(other).clicked() {
                                actions.push(Action::Ops { ops: vec![MixerOp::MoveGroup { name: row.name.clone(), parent: other.clone() }], finished: true });
                                ui.close();
                            }
                        }
                    });
                }
                match &exposed {
                    Some(p) => {
                        if ui.button(format!("Remove Exposed Parameter {p}")).clicked() {
                            actions.push(Action::Ops { ops: vec![MixerOp::Unexpose { name: p.clone() }], finished: true });
                            ui.close();
                        }
                    }
                    None => {
                        if ui.button("Expose Volume to Scripts").on_hover_text("Scripts then set it: mixer_set(\"<name>\", dB)").clicked() {
                            let name = unique_name(mixer.exposed.iter().map(|e| e.name.as_str()), &format!("{}Volume", row.name.replace(' ', "")));
                            actions.push(Action::Ops { ops: vec![MixerOp::Expose { name, group: row.name.clone() }], finished: true });
                            ui.close();
                        }
                    }
                }
                if row.parent.is_some() && ui.button("Delete").on_hover_text("The group and every group under it").clicked() {
                    actions.push(Action::Ops { ops: vec![MixerOp::RemoveGroup { name: row.name.clone() }], finished: true });
                    ui.close();
                }
            });
        });
    }
}

fn exposed_list(ui: &mut egui::Ui, mixer: &AudioMixer, live: Option<&MixerLive>, win: &mut AudioMixerWindow, actions: &mut Vec<Action>) {
    ui.strong("Exposed Parameters").on_hover_text("Group volumes scripts set by name: mixer_set(\"MusicVolume\", -10.0), mixer_get, mixer_clear");
    if mixer.exposed.is_empty() {
        ui.weak("None: right-click a group > Expose Volume to Scripts");
    }
    for e in &mixer.exposed {
        let target = Renaming::Param(e.name.clone());
        ui.horizontal(|ui| {
            if rename_row(ui, win, &target, actions) {
                return;
            }
            let r = ui.selectable_label(false, format!("{}  ({})", e.name, e.group));
            if let Some(l) = live {
                if let Some(db) = l.param_db(&e.name) {
                    ui.weak(format!("{db:.1} dB"));
                }
                if l.overrides.contains_key(&e.name)
                    && ui.small_button("Clear").on_hover_text("Set by a script: let the snapshots drive it again (mixer_clear)").clicked()
                {
                    actions.push(Action::Live(MixerAction::ClearParam { name: e.name.clone() }));
                }
            }
            if r.double_clicked() {
                start_rename(win, target.clone(), &e.name);
            }
            r.context_menu(|ui| {
                if ui.button("Rename").clicked() {
                    start_rename(win, target.clone(), &e.name);
                    ui.close();
                }
                if ui.button("Remove").clicked() {
                    actions.push(Action::Ops { ops: vec![MixerOp::Unexpose { name: e.name.clone() }], finished: true });
                    ui.close();
                }
            });
        });
    }
}

fn db_text(db: f32) -> String {
    if db <= MIN_DB { "off".to_string() } else { format!("{db:.1} dB") }
}

#[allow(clippy::too_many_arguments)]
fn strip(
    ui: &mut egui::Ui,
    mixer: &AudioMixer,
    name: &str,
    parent: Option<&str>,
    snapshot: &str,
    live: Option<&MixerLive>,
    actions: &mut Vec<Action>,
    drawn: &mut Drawn,
) {
    let Some(g) = mixer.group(name) else { return };
    let db = mixer.snapshot_db(snapshot, name);
    let set = |db: f32| MixerOp::SetVolume { group: name.to_string(), db: (db * 10.0).round() / 10.0, snapshot: Some(snapshot.to_string()) };
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(84.0);
        ui.vertical_centered(|ui| {
            ui.strong(name).on_hover_text(match parent {
                Some(p) => format!("{name}, under {p}"),
                None => format!("{name}: every group plays through it"),
            });
            ui.weak(parent.map_or("(root)".to_string(), |p| format!("in {p}")));
            let mut v = db;
            let old = ui.spacing().slider_width;
            ui.spacing_mut().slider_width = 150.0;
            let fader = ui.add(egui::Slider::new(&mut v, MIN_DB..=MAX_DB).vertical().show_value(false));
            ui.spacing_mut().slider_width = old;
            let fader = fader.on_hover_text(format!("{name}'s volume in {snapshot}: {}", db_text(db)));
            if fader.changed() {
                actions.push(Action::Ops { ops: vec![set(v)], finished: !fader.dragged() });
            }
            if fader.drag_stopped() {
                actions.push(Action::Flush);
            }
            let mut typed = db;
            let field = ui.add(egui::DragValue::new(&mut typed).range(MIN_DB..=MAX_DB).speed(0.2).max_decimals(1).suffix(" dB"));
            if field.changed() {
                actions.push(Action::Ops { ops: vec![set(typed)], finished: !field.dragged() });
            }
            if field.drag_stopped() {
                actions.push(Action::Flush);
            }
            if let Some(l) = live {
                let now = l.volumes.get(name).copied().unwrap_or(db);
                let by_script = mixer.exposed.iter().any(|e| e.group == name && l.overrides.contains_key(&e.name));
                ui.weak(format!("now {}{}", db_text(now), if by_script { " (script)" } else { "" }));
            }
            let mut rects = [egui::Rect::NOTHING; 3];
            ui.horizontal(|ui| {
                let flags = [
                    ("M", g.mute, "Mute: silent, and every group under it"),
                    ("S", g.solo, "Solo: while any group is soloed, only soloed groups (and the groups under them) are heard"),
                    ("B", g.bypass, "Bypass: skip this group's fader (it passes at 0 dB; this mixer has no effects)"),
                ];
                for (i, (letter, on, hover)) in flags.into_iter().enumerate() {
                    let r = ui.add(egui::Button::selectable(on, letter).small()).on_hover_text(hover);
                    rects[i] = r.rect;
                    if r.clicked() {
                        let (mute, solo, bypass) = match i {
                            0 => (Some(!on), None, None),
                            1 => (None, Some(!on), None),
                            _ => (None, None, Some(!on)),
                        };
                        actions.push(Action::Ops { ops: vec![MixerOp::SetGroup { name: name.to_string(), mute, solo, bypass }], finished: true });
                    }
                }
            });
            if let Some(e) = mixer.exposed.iter().find(|e| e.group == name) {
                ui.weak(&e.name).on_hover_text("Exposed to scripts under this name");
            }
            drawn.strips.push(Strip { group: name.to_string(), fader: fader.rect, mute: rects[0], solo: rects[1], bypass: rects[2] });
        });
    });
}

fn rect_json(r: egui::Rect, ppp: f32) -> Value {
    json!([r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp])
}

fn point_json(p: egui::Pos2, ppp: f32) -> Value {
    json!([p.x * ppp, p.y * ppp])
}

/// The window as drawn last, when it shows `rel` (window pixels, for
/// `editor.ui_click` / `ui_drag` on an `editor.screenshot region=window`).
pub fn drawn_json(world: &World, rel: &str) -> Option<Value> {
    let win = world.get_resource::<AudioMixerWindow>()?;
    let d = win.drawn.as_ref().filter(|d| d.rel == rel)?;
    let ppp = world.resource::<crate::state::EditorState>().pixels_per_point.max(0.1);
    Some(json!({
        "snapshot": win.snapshot,
        "strips": d.strips.iter().map(|s| json!({
            "group": s.group,
            "fader": rect_json(s.fader, ppp),
            "fader_top": point_json(egui::pos2(s.fader.center().x, s.fader.top() + 2.0), ppp),
            "fader_bottom": point_json(egui::pos2(s.fader.center().x, s.fader.bottom() - 2.0), ppp),
            "mute": point_json(s.mute.center(), ppp),
            "solo": point_json(s.solo.center(), ppp),
            "bypass": point_json(s.bypass.center(), ppp),
        })).collect::<Vec<_>>(),
        "snapshots": d.snapshots.iter().map(|(n, r)| json!({ "name": n, "center": point_json(r.center(), ppp) })).collect::<Vec<_>>(),
        "groups": d.groups.iter().map(|(n, r)| json!({ "name": n, "center": point_json(r.center(), ppp) })).collect::<Vec<_>>(),
    }))
}

// ---- the Inspector's Output field (AssetField::MixerGroup) ---------------------

const OUTPUTS_ID: &str = "audio_mixer_outputs";

/// Before the Inspector draws: the groups an Output field offers.
pub fn begin_inspector(ctx: &egui::Context, world: &mut World) {
    let choices = mixer_ops::output_choices(world);
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(OUTPUTS_ID), Arc::new(choices)));
}

/// An Output's text: "SFX (main)", "None".
pub fn output_text(value: &str) -> String {
    match split_output(value) {
        Some((path, group)) => {
            let stem = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".mixer.ron");
            format!("{group} ({stem})")
        }
        None => "None".to_string(),
    }
}

/// An AudioSource3d's Output: None, or a group of one of the project's mixers.
pub fn output_field(ui: &mut egui::Ui, value: &mut String, id: egui::Id) -> bool {
    let choices: Arc<Vec<(String, String)>> = ui.ctx().data(|d| d.get_temp(egui::Id::new(OUTPUTS_ID))).unwrap_or_default();
    let shown = if value.trim().is_empty() {
        egui::RichText::new("None (no mixer)")
    } else if choices.iter().any(|(v, _)| v == value) {
        egui::RichText::new(output_text(value))
    } else {
        egui::RichText::new(format!("{} (missing)", output_text(value))).color(ui.visuals().error_fg_color)
    };
    let mut changed = false;
    egui::ComboBox::from_id_salt(id.with("mixer_output")).selected_text(shown).show_ui(ui, |ui| {
        if ui.selectable_label(value.trim().is_empty(), "None").clicked() && !value.is_empty() {
            value.clear();
            changed = true;
        }
        for (v, label) in choices.iter() {
            if ui.selectable_label(v == value, label).on_hover_text(v).clicked() && v != value {
                *value = v.clone();
                changed = true;
            }
        }
        ui.separator();
        ui.weak("Window > Audio > Audio Mixer makes and edits mixers.");
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_output_text() {
        assert_eq!(unique_name(["Group", "Group 1"].into_iter(), "Group"), "Group 2");
        assert_eq!(unique_name(["Music"].into_iter(), "Group"), "Group");
        assert_eq!(output_text("audio/main.mixer.ron#SFX"), "SFX (main)");
        assert_eq!(output_text(""), "None");
        assert_eq!(db_text(-80.0), "off");
        assert_eq!(db_text(-6.04), "-6.0 dB");
    }
}
