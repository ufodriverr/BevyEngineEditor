//! The animation clip field, like Unity's AnimationClip object field: one
//! widget wherever a clip is chosen (an Animator state's Motion, in the
//! Inspector's list and for a state selected in the Animator window, and
//! `ModelAnimation.clip`, marked `#[reflect(@AssetField::AnimationClip)]`).
//!
//! - it shows the clip's name and its model, "idle  (creature_wolf.fbx)";
//! - drop a clip from the Assets panel on it (a model's clip row), or a
//!   model file: its first clip;
//! - click: show the clip's model in the Assets panel;
//! - ☉: the picker window with every clip in the project, the clips of the
//!   models it plays on first, then every other model's under its name; a
//!   search, arrow keys, Enter or a double-click picks;
//! - a plain clip name (older files) the model doesn't have shows a warning,
//!   with Fix when exactly one model has a clip of that name.
//!
//! A picked clip is always stored as `"<model path>#<clip name>"`
//! (`animator_ops::clip_ref`), also one of the object's own model, so a
//! controller plays on any model (other models' clips are retargeted).

use bevy::prelude::*;
use bevy_egui::egui;

use super::assets::{AssetPayload, SubAssetPayload};
use crate::animator_ops::{self, ClipContext, ClipGroup, ModelClips, check_clip, clip_ref, clip_text, short_clip_name};

const WARNING: egui::Color32 = egui::Color32::from_rgb(230, 180, 90);
/// The Inspector's clip context for the inspected object (set by [`begin`]).
const INSPECTED_ID: &str = "clip_field_inspected_context";
/// A field asked for the picker this frame.
const OPEN_ID: &str = "clip_field_open_picker";

/// A clip picked for the field with this id (taken on its next draw).
#[derive(Clone, Debug)]
struct PickedClip(String);

/// Take a value out of egui's temporary memory (`remove_temp` needs `Default`,
/// which these hand-offs have no meaningful value for).
fn take_temp<T: 'static + Clone + Send + Sync>(d: &mut egui::util::IdTypeMap, id: egui::Id) -> Option<T> {
    let value = d.get_temp::<T>(id);
    if value.is_some() {
        d.remove::<T>(id);
    }
    value
}

fn picked_id(field: egui::Id) -> egui::Id {
    field.with("clip_picked")
}

/// What the picker's pick goes to.
#[derive(Clone, Debug)]
pub enum PickTarget {
    /// A clip field (it takes the clip on its next draw).
    Field(egui::Id),
    /// The Animator window's Create State > From Clip…: a new state at
    /// this graph point of the controller.
    NewState { controller: String, at: Vec2 },
}

/// A field's request to open the picker.
#[derive(Clone, Debug)]
struct OpenRequest {
    field: egui::Id,
    current: String,
    own: Vec<ModelClips>,
    own_note: &'static str,
}

/// The open clip picker (one at a time).
pub struct ClipPicker {
    target: PickTarget,
    /// The value the field has (marked in the list).
    current: String,
    /// The models the clip plays on (listed first).
    own: Vec<ModelClips>,
    own_note: &'static str,
    search: String,
    focus: bool,
    /// The row the arrow keys moved to (a reference; "" is None).
    highlight: Option<String>,
    /// Scroll the highlighted row into view on the next draw.
    scroll: bool,
    /// The object being inspected when it opened (it closes when that changes).
    inspected: Option<Entity>,
}

#[derive(Resource, Default)]
pub struct ClipPickerWindow(pub Option<ClipPicker>);

// ---- the field ----------------------------------------------------------------

/// The clip a file dropped on the field gives: a model's first clip, or a
/// property clip (`*.anim.ron`, the Animation window's) itself.
fn dropped_model_clip(path: &str, cx: &ClipContext) -> Option<String> {
    if editor_runtime::property_clip::is_property_clip(path) {
        return Some(path.replace('\\', "/"));
    }
    crate::model_import::is_model_file(path).then(|| animator_ops::first_clip_ref(path, &cx.all)).flatten()
}

/// The picker's rows for the project's property clips (`*.anim.ron`) that match the search.
fn property_rows(files: &[String], needle: &str) -> Vec<Row> {
    let hits: Vec<&String> = files.iter().filter(|f| needle.is_empty() || f.to_lowercase().contains(needle)).collect();
    if hits.is_empty() {
        return Vec::new();
    }
    let mut out = vec![Row::Header { file: "Property clips (Animation window)".into(), dir: String::new(), own: false }];
    for f in hits {
        out.push(Row::Clip { reference: f.clone(), label: animator_ops::property_clip_name(f).to_string(), full: f.clone() });
    }
    out
}

/// The clip field. `id` must stay the same from frame to frame for this
/// field (the picker hands its pick back by it). Returns whether the value
/// changed (a pick, a drop, Clear or Fix: each a finished edit).
pub(crate) fn clip_field(ui: &mut egui::Ui, value: &mut String, id: egui::Id, cx: &ClipContext) -> bool {
    let mut changed = false;
    if let Some(PickedClip(picked)) = ui.ctx().data_mut(|d| take_temp::<PickedClip>(d, picked_id(id))) {
        changed |= *value != picked;
        *value = picked;
    }
    let check = check_clip(value, &cx.own, &cx.all);
    let text = clip_text(value, &cx.own);
    let shown = if value.trim().is_empty() {
        egui::RichText::new(text).weak()
    } else if check.is_some() {
        egui::RichText::new(format!("▶ {text}")).color(WARNING)
    } else {
        egui::RichText::new(format!("▶ {text}"))
    };
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            let ctx = ui.ctx().clone();
            // What hovers: a clip row or a model file from the Assets panel.
            let sub = egui::DragAndDrop::payload::<SubAssetPayload>(&ctx);
            let file = egui::DragAndDrop::payload::<AssetPayload>(&ctx);
            let pointer_over = ui.rect_contains_pointer(ui.available_rect_before_wrap());
            let accept = if !pointer_over {
                None
            } else if let Some(s) = &sub {
                Some(s.0.clip_ref().is_some())
            } else {
                file.as_ref().map(|f| dropped_model_clip(&f.relative, cx).is_some())
            };
            let resp = super::object_field::field_frame(ui, shown, accept);
            // (Only the type that is carried is taken: taking another type drops it.)
            if sub.is_some() {
                if let Some(s) = resp.dnd_release_payload::<SubAssetPayload>()
                    && let Some(r) = s.0.clip_ref()
                {
                    changed |= *value != r;
                    *value = r;
                }
            } else if let Some(f) = &file
                && let Some(r) = dropped_model_clip(&f.relative, cx)
                && resp.dnd_release_payload::<AssetPayload>().is_some()
            {
                changed |= *value != r;
                *value = r;
            }
            let model = animator_ops::clip_model(value, &cx.own).map(str::to_string);
            let hint = if value.trim().is_empty() {
                "Drop a clip (or a model: its first clip) from the Assets panel here, or pick one with ☉".to_string()
            } else {
                format!("{value}\nClick: show its model in the Assets panel · Drop a clip or a model here · ☉ lists every clip")
            };
            let resp = resp.on_hover_text(hint);
            if resp.clicked()
                && let Some(m) = &model
            {
                super::object_field::ping_later(ui, m);
            }
            resp.context_menu(|ui| {
                if let Some(m) = &model
                    && ui.button("Show in Assets").clicked()
                {
                    super::object_field::ping_later(ui, m);
                    ui.close();
                }
                if !value.is_empty() {
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(value.clone());
                        ui.close();
                    }
                    if ui.button("Clear").clicked() {
                        value.clear();
                        changed = true;
                        ui.close();
                    }
                }
            });
            if ui.small_button("☉").on_hover_text("Select Animation Clip…: every clip in the project").clicked() {
                let request = OpenRequest { field: id, current: value.clone(), own: cx.own.clone(), own_note: cx.own_note };
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(OPEN_ID), request));
            }
        });
        if let Some(check) = &check {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(WARNING, format!("⚠ {}", check.warning));
                if let Some(fix) = &check.fix
                    && ui.small_button("Fix").on_hover_text(format!("Use that clip by reference:\n{fix}")).clicked()
                {
                    *value = fix.clone();
                    changed = true;
                }
            });
        }
    });
    changed
}

/// Before the Inspector draws: the clip context of the inspected object (its
/// model's clips first), for `ModelAnimation.clip`-like fields.
pub(super) fn begin(ctx: &egui::Context, world: &mut World) {
    let inspected = world.resource::<crate::state::Selection>().primary().filter(|e| world.get_entity(*e).is_ok());
    let cx = match inspected {
        Some(e) => animator_ops::entity_clip_context(world, e),
        None => ClipContext::default(),
    };
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(INSPECTED_ID), cx));
}

fn inspected_context(ctx: &egui::Context) -> ClipContext {
    ctx.data(|d| d.get_temp::<ClipContext>(egui::Id::new(INSPECTED_ID))).unwrap_or_default()
}

/// A reflected `String` field marked `AssetField::AnimationClip`.
pub(super) fn reflected_field(ui: &mut egui::Ui, value: &mut String, id: egui::Id) -> bool {
    let cx = inspected_context(ui.ctx());
    clip_field(ui, value, id, &cx)
}

/// The same field, read-only.
pub(super) fn readonly_text(ctx: &egui::Context, value: &str) -> String {
    clip_text(value, &inspected_context(ctx).own)
}

// ---- the picker -----------------------------------------------------------------

/// Open the picker for the Animator window's Create State > From Clip….
pub(crate) fn open_for_new_state(world: &mut World, controller: &str, at: Vec2) {
    let cx = animator_ops::controller_clip_context(world, controller);
    let inspected = world.resource::<crate::state::Selection>().primary();
    world.get_resource_or_insert_with(ClipPickerWindow::default).0 = Some(ClipPicker {
        target: PickTarget::NewState { controller: controller.to_string(), at },
        current: String::new(),
        own: cx.own,
        own_note: cx.own_note,
        search: String::new(),
        focus: true,
        highlight: None,
        scroll: false,
        inspected,
    });
}

/// One line of the picker's list.
enum Row {
    /// A model: its file name, folder, and whether the clip plays on it.
    Header { file: String, dir: String, own: bool },
    /// A pickable clip (reference "" is None).
    Clip { reference: String, label: String, full: String },
    Note(&'static str),
}

/// The list for a search: headers, clips, notes; models with no clip that
/// matches are left out (an own model shows why it has none).
fn rows(groups: &[ClipGroup], needle: &str, with_none: bool) -> Vec<Row> {
    let mut out = Vec::new();
    if with_none && needle.is_empty() {
        out.push(Row::Clip { reference: String::new(), label: "None".into(), full: String::new() });
    }
    for g in groups {
        let path = &g.model.path;
        let model_hit = !needle.is_empty() && path.to_lowercase().contains(needle);
        let header = Row::Header {
            file: g.model.file_name().to_string(),
            dir: path.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default(),
            own: g.own,
        };
        match &g.model.clips {
            None if needle.is_empty() || model_hit => {
                out.push(header);
                out.push(Row::Note("Not imported yet: add it to a scene or press Reimport in its Inspector."));
            }
            Some(list) if list.is_empty() && g.own && needle.is_empty() => {
                out.push(header);
                out.push(Row::Note("It has no animation clips."));
            }
            Some(list) => {
                let hits: Vec<&String> =
                    list.iter().filter(|c| needle.is_empty() || model_hit || c.to_lowercase().contains(needle)).collect();
                if hits.is_empty() {
                    continue;
                }
                out.push(header);
                for c in hits {
                    out.push(Row::Clip { reference: clip_ref(path, c), label: short_clip_name(c).to_string(), full: c.clone() });
                }
            }
            None => {}
        }
    }
    out
}

/// The picker window (drawn after the panels, every frame).
pub fn picker_window(ctx: &egui::Context, world: &mut World) {
    if let Some(request) = ctx.data_mut(|d| take_temp::<OpenRequest>(d, egui::Id::new(OPEN_ID))) {
        let inspected = world.resource::<crate::state::Selection>().primary();
        let highlight = Some(request.current.clone()).filter(|c| !c.trim().is_empty());
        world.get_resource_or_insert_with(ClipPickerWindow::default).0 = Some(ClipPicker {
            target: PickTarget::Field(request.field),
            current: request.current,
            own: request.own,
            own_note: request.own_note,
            search: String::new(),
            focus: true,
            scroll: highlight.is_some(),
            highlight,
            inspected,
        });
    }
    let Some(mut picker) = world.get_resource_mut::<ClipPickerWindow>().and_then(|mut w| w.0.take()) else { return };
    // It belongs to what was inspected when it opened.
    if world.resource::<crate::state::Selection>().primary() != picker.inspected {
        return;
    }
    let all = animator_ops::all_models(world);
    let groups = animator_ops::order_clip_groups(&picker.own, &all);
    let property_files = crate::anim_clip_ops::all_clip_files(world);
    let with_none = matches!(picker.target, PickTarget::Field(_));
    let mut open = true;
    let mut close = false;
    let mut picked: Option<String> = None;
    egui::Window::new("Select Animation Clip")
        .id(egui::Id::new("clip_picker"))
        .open(&mut open)
        .collapsible(false)
        .default_size([380.0, 480.0])
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            // Arrow keys move through the clips (taken before the search box sees them).
            let (down, up) = ui.input_mut(|i| {
                (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp))
            });
            let search = ui.add(egui::TextEdit::singleline(&mut picker.search).hint_text("🔍 Search clips and models").desired_width(f32::INFINITY));
            if std::mem::take(&mut picker.focus) {
                search.request_focus();
            }
            let needle = picker.search.trim().to_lowercase();
            let mut list = rows(&groups, &needle, with_none);
            list.extend(property_rows(&property_files, &needle));
            let pickable: Vec<&str> = list
                .iter()
                .filter_map(|r| match r {
                    Row::Clip { reference, .. } => Some(reference.as_str()),
                    _ => None,
                })
                .collect();
            let at = picker.highlight.as_deref().and_then(|h| pickable.iter().position(|p| *p == h));
            if (down || up) && !pickable.is_empty() {
                let next = match (at, down) {
                    (None, true) => 0,
                    (None, false) => pickable.len() - 1,
                    (Some(i), true) => (i + 1).min(pickable.len() - 1),
                    (Some(i), false) => i.saturating_sub(1),
                };
                picker.highlight = Some(pickable[next].to_string());
                picker.scroll = true;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                // The highlighted clip, else the first that matches the search.
                let at = picker.highlight.as_deref().and_then(|h| pickable.iter().position(|p| *p == h));
                if let Some(r) = at.or((!pickable.is_empty()).then_some(0)).map(|i| pickable[i]) {
                    picked = Some(r.to_string());
                }
            }
            ui.weak(match picker.target {
                PickTarget::Field(_) => "Double-click or Enter picks; a clip of another model plays on this one by its bone names.",
                PickTarget::NewState { .. } => "Double-click or Enter makes a state that plays it.",
            });
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for row in &list {
                    match row {
                        Row::Header { file, dir, own } => {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(format!("📦 {file}")).strong());
                                if *own && !picker.own_note.is_empty() {
                                    ui.weak(format!("({})", picker.own_note));
                                }
                                if !dir.is_empty() {
                                    ui.weak(dir.as_str());
                                }
                            });
                        }
                        Row::Note(text) => {
                            ui.horizontal(|ui| {
                                ui.add_space(16.0);
                                ui.weak(*text);
                            });
                        }
                        Row::Clip { reference, label, full } => {
                            let marked = picker.highlight.as_deref() == Some(reference.as_str())
                                || (picker.highlight.is_none() && picker.current == *reference);
                            let text = if reference.is_empty() { label.clone() } else { format!("    ▶ {label}") };
                            let resp = ui.add(egui::Button::selectable(marked, text));
                            let resp = if reference.is_empty() { resp } else { resp.on_hover_text(format!("{full}\n{reference}")) };
                            if marked && std::mem::take(&mut picker.scroll) {
                                resp.scroll_to_me(Some(egui::Align::Center));
                            }
                            if resp.clicked() {
                                picker.highlight = Some(reference.clone());
                            }
                            if resp.double_clicked() {
                                picked = Some(reference.clone());
                            }
                        }
                    }
                }
                if pickable.iter().all(|p| p.is_empty()) {
                    ui.weak(if needle.is_empty() { "No model in the project has animation clips." } else { "Nothing matches the search." });
                }
            });
        });
    if let Some(reference) = picked {
        match &picker.target {
            PickTarget::Field(field) => {
                ctx.data_mut(|d| d.insert_temp(picked_id(*field), PickedClip(reference)));
                ctx.request_repaint();
            }
            PickTarget::NewState { controller, at } => {
                if !reference.is_empty() {
                    super::animator_window::create_state_from_clip(world, controller, &reference, *at);
                }
            }
        }
        close = true;
    }
    if !open || close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return;
    }
    world.resource_mut::<ClipPickerWindow>().0 = Some(picker);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(path: &str, clips: Option<&[&str]>, own: bool) -> ClipGroup {
        ClipGroup {
            model: ModelClips { path: path.into(), glb: None, clips: clips.map(|c| c.iter().map(|s| s.to_string()).collect()) },
            own,
        }
    }

    fn clips(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .filter_map(|r| match r {
                Row::Clip { reference, .. } => Some(reference.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_picker_lists_own_clips_first_and_searches() {
        let groups = [
            group("models/Wolf/creature_wolf.fbx", Some(&["Wolf_Rig|idle", "Wolf_Rig|run"]), true),
            group("models/Fox.glb", Some(&["Survey", "Run"]), false),
            group("models/new.fbx", None, false),
            group("models/rock.glb", Some(&[]), false),
        ];
        let all = rows(&groups, "", true);
        assert_eq!(
            clips(&all),
            ["", "models/Wolf/creature_wolf.fbx#Wolf_Rig|idle", "models/Wolf/creature_wolf.fbx#Wolf_Rig|run", "models/Fox.glb#Survey", "models/Fox.glb#Run"]
        );
        // A model without clips isn't listed; one not imported says so.
        let headers: Vec<&str> = all
            .iter()
            .filter_map(|r| match r {
                Row::Header { file, .. } => Some(file.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(headers, ["creature_wolf.fbx", "Fox.glb", "new.fbx"]);
        // Search by clip name, or by model (all its clips).
        assert_eq!(clips(&rows(&groups, "run", true)), ["models/Wolf/creature_wolf.fbx#Wolf_Rig|run", "models/Fox.glb#Run"]);
        assert_eq!(clips(&rows(&groups, "fox", true)), ["models/Fox.glb#Survey", "models/Fox.glb#Run"]);
        // A new state has no None.
        assert_eq!(clips(&rows(&groups, "", false)).first(), Some(&"models/Wolf/creature_wolf.fbx#Wolf_Rig|idle"));
    }
}
