//! The Inspector for a model file (.fbx, .glb, .gltf), like Unity's model
//! Import Settings: tabs Model | Rig | Animation | Materials, Revert / Apply
//! for the pending settings, and the live preview at the bottom (with a
//! splitter): the model, or with a clip picked in the Animation tab Unity's
//! clip preview (play / pause, timeline, speed, a model dropped on it to
//! play the clip on).

use super::*;
use crate::model_import::info::{self, ClipInfo, ModelFacts, ModelInfo};
use crate::model_extract::{self, SubAsset, SubAssetKind};
use crate::model_import::{self, FbxImports, ImportSettings, ImportStatus};
use crate::model_preview::{self, ClipRequest, PreviewRequest};
use crate::ui::assets::AssetPayload;
use editor_runtime::AssetField;

const ERROR: egui::Color32 = egui::Color32::from_rgb(230, 110, 110);
const WARNING: egui::Color32 = egui::Color32::from_rgb(230, 180, 90);
/// The preview pane's height before the splitter is dragged.
const DEFAULT_PREVIEW_HEIGHT: f32 = 280.0;
const MIN_PREVIEW_HEIGHT: f32 = 90.0;
/// Room the settings keep above the preview.
const MIN_SETTINGS_HEIGHT: f32 = 140.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum ModelTab {
    #[default]
    Model,
    Rig,
    Animation,
    Materials,
}

impl ModelTab {
    const ALL: [ModelTab; 4] = [ModelTab::Model, ModelTab::Rig, ModelTab::Animation, ModelTab::Materials];

    fn label(self) -> &'static str {
        match self {
            ModelTab::Model => "Model",
            ModelTab::Rig => "Rig",
            ModelTab::Animation => "Animation",
            ModelTab::Materials => "Materials",
        }
    }
}

/// What the Inspector remembers about the model it shows.
#[derive(Default)]
struct ModelPage {
    /// The model file (relative to assets/).
    rel: String,
    /// The clip picked in the Animation tab.
    clip: Option<String>,
    /// A model dropped on the clip preview to play the clip on.
    preview_model: Option<String>,
    /// Settings edited but not applied yet (None: nothing pending).
    pending: Option<ImportSettings>,
    /// The Materials tab's Extract... folder prompt.
    extract: ExtractPrompt,
}

/// Unity's Extract Textures... / Extract Materials... ask for a folder; the
/// Materials tab asks inline, with the default folder filled in.
#[derive(Clone, Debug, Default, PartialEq)]
enum ExtractPrompt {
    #[default]
    Closed,
    Textures { folder: String },
    Materials { folder: String },
}

#[derive(Resource)]
pub(super) struct ModelInspector {
    page: ModelPage,
    /// The open tab (kept from model to model, as in Unity).
    tab: ModelTab,
    /// The preview pane's height in points.
    preview_height: f32,
}

impl Default for ModelInspector {
    fn default() -> Self {
        Self { page: ModelPage::default(), tab: ModelTab::Model, preview_height: DEFAULT_PREVIEW_HEIGHT }
    }
}

/// The page for `rel`: a different model starts a fresh page (its pending
/// edits are dropped, with a note in the status bar).
fn page_for(world: &mut World, rel: &str) {
    let dropped = {
        let mut m = world.get_resource_or_insert_with(ModelInspector::default);
        if m.page.rel == rel {
            return;
        }
        let old = std::mem::replace(&mut m.page, ModelPage { rel: rel.to_string(), ..default() });
        old.pending.is_some().then_some(old.rel)
    };
    if let Some(old) = dropped {
        crate::state::set_status(world, format!("The unapplied import settings of {old} were dropped"));
    }
}

/// The settings the Inspector shows for `rel`: the pending edit, else the
/// saved ones. (The Rig tab can use this and [`edit_settings`] so that
/// Revert / Apply cover its fields too.)
pub(super) fn shown_settings(world: &mut World, rel: &str) -> ImportSettings {
    let pending = world.get_resource::<ModelInspector>().filter(|m| m.page.rel == rel).and_then(|m| m.page.pending.clone());
    pending.unwrap_or_else(|| info::facts(world, rel).saved)
}

/// Change the pending settings of `rel` (applied by Apply, dropped by Revert).
pub(super) fn edit_settings(world: &mut World, rel: &str, edit: impl FnOnce(&mut ImportSettings)) {
    let mut settings = shown_settings(world, rel);
    edit(&mut settings);
    page_for(world, rel);
    let saved = info::facts(world, rel).saved;
    world.resource_mut::<ModelInspector>().page.pending = (settings != saved).then_some(settings);
}

/// The Inspector for the model file `rel`.
pub(super) fn model_inspector(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    page_for(world, rel);
    let facts = info::facts(world, rel);
    let name = std::path::Path::new(rel).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let (tab, height) = {
        let m = world.resource::<ModelInspector>();
        (m.tab, m.preview_height)
    };
    let max_height = (ui.available_height() - MIN_SETTINGS_HEIGHT).max(MIN_PREVIEW_HEIGHT);
    let height = height.clamp(MIN_PREVIEW_HEIGHT, max_height);
    egui::Panel::bottom("model_preview_pane")
        .resizable(false)
        .exact_size(height)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show_inside(ui, |ui| preview_pane(ui, world, rel, &name, &facts, tab, max_height));
    egui::CentralPanel::no_frame().show_inside(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("{} {name} Import Settings", crate::ui::assets::file_icon(rel, false))).strong().size(15.0));
        });
        let size = world.resource::<EditorState>().mode.assets_dir().and_then(|d| std::fs::metadata(d.join(rel)).ok()).map_or(0, |m| m.len());
        ui.weak(format!("{rel} · {} KB", size / 1024 + 1));
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            for t in ModelTab::ALL {
                if ui.add(egui::Button::selectable(tab == t, t.label())).clicked() && tab != t {
                    world.resource_mut::<ModelInspector>().tab = t;
                }
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(("model_inspector_scroll", tab as u8)).show(ui, |ui| {
            if let Some(err) = &facts.settings_error {
                ui.colored_label(ERROR, format!("The import settings can't be read: {err}"));
            }
            match tab {
                ModelTab::Model => model_tab(ui, world, rel, &facts),
                ModelTab::Rig => super::model_rig::rig_tab(ui, world, s, rel),
                ModelTab::Animation => animation_tab(ui, world, s, rel, &facts),
                ModelTab::Materials => materials_tab(ui, world, s, rel, &facts),
            }
            let pending = world.resource::<ModelInspector>().page.pending.is_some();
            // The Rig tab may keep its own Apply; ours shows there only for pending edits.
            if tab != ModelTab::Materials && (tab != ModelTab::Rig || pending) {
                revert_apply(ui, world, s, rel, pending);
            }
            ui.add_space(6.0);
            ui.separator();
            file_buttons(ui, world, s, rel);
        });
    });
}

/// Unity's Revert / Apply, right-aligned.
fn revert_apply(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str, pending: bool) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let apply = ui
                .add_enabled(pending, egui::Button::new("Apply"))
                .on_hover_text("Save the settings (an FBX imports again when more than clip settings changed)");
            let revert = ui.add_enabled(pending, egui::Button::new("Revert")).on_hover_text("Drop the changes not applied yet");
            if pending {
                ui.colored_label(WARNING, "Unapplied changes");
            }
            if revert.clicked() {
                world.resource_mut::<ModelInspector>().page.pending = None;
            }
            if apply.clicked()
                && let Some(settings) = world.resource_mut::<ModelInspector>().page.pending.take()
            {
                let r = rel.to_string();
                s.queue(move |w| model_import::apply_settings(w, &r, settings));
            }
        });
    });
}

/// Add to scene, Reimport (FBX), and the file's own buttons.
fn file_buttons(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    ui.horizontal_wrapped(|ui| {
        if ui.button("Add to scene").clicked() {
            let r = rel.to_string();
            s.queue(move |w| {
                crate::project_ops::spawn_asset(w, &r, None);
            });
        }
        if model_import::is_fbx(rel) && ui.button("Reimport").on_hover_text("Convert the FBX again").clicked() {
            let r = rel.to_string();
            s.queue(move |w| model_import::reimport(w, &r));
        }
        if ui.button("Copy path").clicked() {
            ui.ctx().copy_text(rel.to_string());
        }
        if ui.button("Show in file manager").clicked()
            && let Some(dir) = world.resource::<EditorState>().mode.assets_dir()
        {
            let path = dir.join(rel);
            crate::project_ops::open_in_file_manager(path.parent().unwrap_or(&path));
        }
    });
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(egui::RichText::new(text).strong());
}

/// The FBX's last import (None: a GLB / glTF, or not imported this session).
fn fbx_status(world: &World, rel: &str) -> Option<ImportStatus> {
    world.get_resource::<FbxImports>().and_then(|i| i.status.get(rel)).cloned()
}

fn model_tab(ui: &mut egui::Ui, world: &mut World, rel: &str, facts: &ModelFacts) {
    let fbx = model_import::is_fbx(rel);
    let settings = shown_settings(world, rel);
    let mut edited = settings.clone();
    heading(ui, "Scene");
    egui::Grid::new(("model_scene_grid", rel)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
        ui.label("Scale Factor").on_hover_text("Scales the imported model (Unity's Scale Factor)");
        if fbx {
            ui.add(egui::DragValue::new(&mut edited.scale_factor).speed(0.01).range(0.0001..=10000.0).max_decimals(4))
                .on_hover_text("Applied in the conversion: the generated model's root node gets this scale, so meshes, bones and clips scale together");
        } else {
            ui.weak("not offered for glTF");
        }
        ui.end_row();
    });
    if fbx {
        ui.checkbox(&mut edited.import_blend_shapes, "Import BlendShapes").on_hover_text("Blend shapes become morph targets");
        ui.checkbox(&mut edited.import_animation, "Import Animation").on_hover_text("Each take becomes a clip (also on the Animation tab)");
    } else {
        ui.weak(
            "A GLB / glTF is loaded as it is: glTF is in metres by definition and nothing is converted on import, \
             so a Scale Factor here could only pretend. Scale the object's Transform instead.",
        );
    }
    if edited != settings {
        edit_settings(world, rel, |s| *s = edited);
    }
    if fbx {
        match fbx_status(world, rel) {
            Some(ImportStatus::Ready { report, glb, .. }) => {
                ui.weak(format!("Source: {}", report.source));
                if !report.warnings.is_empty() {
                    egui::CollapsingHeader::new(format!("⚠ {} import warnings", report.warnings.len()))
                        .id_salt(("fbx_warnings", rel))
                        .show(ui, |ui| {
                            for w in &report.warnings {
                                ui.label(w.as_str());
                            }
                        });
                }
                ui.weak(format!("Generated: {glb}")).on_hover_text("What objects made from this model load (scenes store this path)");
            }
            Some(ImportStatus::Failed { error, last_good }) => {
                ui.colored_label(ERROR, format!("Import failed: {error}"));
                if last_good.is_some() {
                    ui.weak("The last good import is still used.");
                }
            }
            None => {}
        }
    }
    heading(ui, "Meshes");
    match &facts.info {
        Ok(info) => stats_grid(ui, rel, info),
        Err(e) => {
            ui.weak(e.as_str());
        }
    }
}

/// Read-only counts, like the bottom of Unity's model preview.
fn stats_grid(ui: &mut egui::Ui, rel: &str, info: &ModelInfo) {
    egui::Grid::new(("model_stats_grid", rel)).num_columns(2).spacing([24.0, 2.0]).show(ui, |ui| {
        let row = |ui: &mut egui::Ui, label: &str, value: usize| {
            ui.label(label);
            ui.label(value.to_string());
            ui.end_row();
        };
        row(ui, "Meshes", info.meshes);
        row(ui, "Vertices", info.vertices);
        row(ui, "Triangles", info.triangles);
        row(ui, "Bones", info.bones);
        row(ui, "Blend Shapes", info.blend_shapes);
        row(ui, "Materials", info.materials.len());
        row(ui, "Clips", info.clips.len());
    });
}

fn animation_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str, facts: &ModelFacts) {
    let fbx = model_import::is_fbx(rel);
    let settings = shown_settings(world, rel);
    if fbx {
        let mut import = settings.import_animation;
        if ui.checkbox(&mut import, "Import Animation").on_hover_text("Each take becomes a clip").changed() {
            edit_settings(world, rel, |s| s.import_animation = import);
        }
        if import != facts.saved.import_animation {
            ui.weak("Apply to import with this.");
        }
    }
    let info = match &facts.info {
        Ok(info) => info,
        Err(e) => {
            ui.weak(e.as_str());
            return;
        }
    };
    if info.clips.is_empty() {
        ui.weak(if fbx && !facts.saved.import_animation { "Import Animation is off: no clips." } else { "This model has no animation clips." });
        return;
    }
    let selected = world.resource::<ModelInspector>().page.clip.clone();
    heading(ui, "Clips");
    egui::Frame::group(ui.style()).show(ui, |ui| {
        egui::Grid::new(("model_clips_grid", rel)).num_columns(3).striped(true).spacing([16.0, 2.0]).show(ui, |ui| {
            ui.weak("Clip");
            ui.weak("Frames");
            ui.weak("Length");
            ui.end_row();
            for clip in &info.clips {
                let picked = selected.as_deref() == Some(clip.name.as_str());
                let r = ui.add(egui::Button::selectable(picked, clip.name.as_str())).on_hover_text("Preview it below");
                if r.clicked() && !picked {
                    world.resource_mut::<ModelInspector>().page.clip = Some(clip.name.clone());
                }
                ui.label(format!("{}", clip.frames()));
                ui.label(format!("{:.2} s", clip.seconds));
                ui.end_row();
            }
        });
    });
    let Some(clip) = selected.and_then(|n| info.clips.iter().find(|c| c.name == n)) else {
        ui.weak("Pick a clip to see it and play it in the preview.");
        return;
    };
    clip_details(ui, world, s, rel, clip, &settings, facts);
}

/// The picked clip, like Unity's clip panel under the list.
fn clip_details(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str, clip: &ClipInfo, settings: &ImportSettings, facts: &ModelFacts) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(clip.name.as_str()).strong().size(14.0));
    let fps = match clip.fps {
        Some(f) => format!("{f} FPS"),
        None => format!("{} FPS (the file doesn't say; assumed)", info::ASSUMED_FPS),
    };
    egui::Grid::new(("model_clip_grid", rel)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
        ui.label("Length");
        ui.label(format!("{:.3} s · {fps}", clip.seconds));
        ui.end_row();
        ui.label("Frames");
        ui.label(format!("0 to {}", clip.frames()));
        ui.end_row();
    });
    root_motion_info(ui, world, rel, &clip.name);
    let mut looped = settings.clip_loops(&clip.name);
    if ui
        .checkbox(&mut looped, "Loop Time")
        .on_hover_text("Repeat the clip. Saved in the model's import settings (Apply); the preview loops with it")
        .changed()
    {
        let name = clip.name.clone();
        edit_settings(world, rel, move |s| s.set_clip_loops(&name, looped));
    }
    if !model_import::is_fbx(rel) && !facts.has_sidecar {
        ui.weak(format!("Apply saves it in {}.import.ron beside the model.", std::path::Path::new(rel).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
    }
    ui.weak("Drop a model from the Assets panel on the preview to play this clip on it.");
    ui.add_space(4.0);
    if ui
        .button("Duplicate (make editable)")
        .on_hover_text(
            "Write this clip into its own file next to the model (<clip>.anim.glb, the skeleton and this clip only, \
             keys copied exactly): reference it from any clip field, it retargets like the model's own clips",
        )
        .clicked()
    {
        let sub = SubAsset { model: rel.to_string(), kind: SubAssetKind::Clip, name: clip.name.clone() };
        s.queue(move |w| {
            if let Err(e) = model_extract::duplicate(w, &sub) {
                crate::state::set_status(w, format!("Could not duplicate {}: {e}", sub.name));
            }
        });
    }
}

/// A clip's root motion like Unity's clip Inspector shows it: the bone it is
/// measured on, its average velocity and turn rate over one loop, and the
/// loop match lights (green: the end's turn / height / place matches the start).
fn root_motion_info(ui: &mut egui::Ui, world: &mut World, rel: &str, clip: &str) {
    use editor_runtime::retarget::RetargetWait;
    let motion = crate::animator_ops::root_motion::model_motion(world, rel);
    ui.add_space(4.0);
    egui::CollapsingHeader::new("Root Motion").id_salt(("model_clip_root_motion", rel)).default_open(true).show(ui, |ui| {
        let m = match motion {
            Ok(m) => m,
            Err(RetargetWait::Loading(_)) => {
                ui.weak("Reading the clip...");
                return;
            }
            Err(RetargetWait::Failed(e)) => {
                ui.weak(format!("No root motion: {e}"));
                return;
            }
        };
        let Some((_, info)) = m.clips.iter().find(|(n, _)| n == clip) else {
            ui.weak("This clip has not loaded.");
            return;
        };
        let (rotation, y, xz) = info.loop_matches();
        let light = |ui: &mut egui::Ui, ok: bool, what: &str, value: String| {
            let color = if ok { egui::Color32::from_rgb(90, 200, 110) } else { egui::Color32::from_rgb(220, 120, 80) };
            let (dot, r) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, color);
            r.on_hover_text(if ok { "loop match: the end matches the start" } else { "the end differs from the start" });
            ui.label(format!("{what} {value}"));
        };
        egui::Grid::new(("model_clip_root_motion_grid", rel)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
            ui.label("Root bone").on_hover_text("The highest bone the model's clips move (an Animator can name another: Animator > Root Bone)");
            ui.label(editor_runtime::ik::bones::bone_name(&m.bone)).on_hover_text(m.bone.as_str());
            ui.end_row();
            let v = info.average_velocity;
            ui.label("Average Velocity").on_hover_text("One loop's move divided by its length, in the clip's starting facing (z: forward or back)");
            ui.label(format!("({:.3}, {:.3}, {:.3}) · {:.3} per s", v.x, v.y, v.z, v.length()));
            ui.end_row();
            ui.label("Average Angular Y Speed");
            ui.label(format!("{:.1}° per s", info.angular_speed_degrees));
            ui.end_row();
            ui.label("Loop Match");
            ui.horizontal(|ui| {
                light(ui, rotation, "Rotation", format!("{:.1}°", info.loop_rotation_degrees));
                light(ui, y, "Y", format!("{:.3}", info.loop_position_y));
                light(ui, xz, "XZ", format!("{:.3}", info.loop_position_xz));
            });
            ui.end_row();
        });
        ui.weak("Bake Into Pose is set per Animator state (its Root Motion options), so it ships with the controller.");
    });
}

/// `models/Materials/fur.material.ron` -> `fur`.
fn material_title(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.strip_suffix(".material.ron").unwrap_or(name)
}

/// Unity's Extract Textures... / Extract Materials... buttons and the folder
/// they ask for.
fn extract_buttons(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str, has_materials: bool) {
    let prompt = world.resource::<ModelInspector>().page.extract.clone();
    ui.horizontal_wrapped(|ui| {
        let open = |world: &mut World, p: ExtractPrompt| world.resource_mut::<ModelInspector>().page.extract = p;
        if ui
            .button("Extract Textures...")
            .on_hover_text("Write the textures embedded in the model out as image files")
            .clicked()
        {
            open(world, ExtractPrompt::Textures { folder: model_extract::default_folder(rel, SubAssetKind::Texture) });
        }
        if ui
            .add_enabled(has_materials, egui::Button::new("Extract Materials..."))
            .on_hover_text("Write each material as an editable .material.ron and make the model use them (the slots below)")
            .clicked()
        {
            open(world, ExtractPrompt::Materials { folder: model_extract::default_folder(rel, SubAssetKind::Material) });
        }
    });
    let (what, mut folder) = match &prompt {
        ExtractPrompt::Closed => return,
        ExtractPrompt::Textures { folder } => ("Extract Textures into", folder.clone()),
        ExtractPrompt::Materials { folder } => ("Extract Materials into", folder.clone()),
    };
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(what);
            let edit = ui.add(egui::TextEdit::singleline(&mut folder).desired_width(200.0)).on_hover_text("A folder under assets/ (made if missing)");
            if edit.changed() {
                let p = match &prompt {
                    ExtractPrompt::Textures { .. } => ExtractPrompt::Textures { folder: folder.clone() },
                    _ => ExtractPrompt::Materials { folder: folder.clone() },
                };
                world.resource_mut::<ModelInspector>().page.extract = p;
            }
            if ui.button("Extract").clicked() {
                let (r, f) = (rel.to_string(), folder.clone());
                let textures = matches!(prompt, ExtractPrompt::Textures { .. });
                s.queue(move |w| {
                    let result = if textures {
                        model_extract::extract_textures(w, &r, Some(&f)).map(|_| ())
                    } else {
                        model_extract::extract_materials(w, &r, Some(&f)).map(|_| ())
                    };
                    if let Err(e) = result {
                        crate::state::set_status(w, e);
                    }
                });
                world.resource_mut::<ModelInspector>().page.extract = ExtractPrompt::Closed;
            }
            if ui.button("Cancel").clicked() {
                world.resource_mut::<ModelInspector>().page.extract = ExtractPrompt::Closed;
            }
        });
    });
}

/// A material slot's remap, as an object field: the material file the slot
/// uses, or "None" (the model's own material). Drop a `.material.ron` on it
/// to remap the slot; click it to show the file.
fn remap_field(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str, slot: &str, file: Option<&str>) {
    let kind = AssetField::Material;
    let missing = file.is_some_and(|f| world.resource::<EditorState>().mode.assets_dir().is_some_and(|d| !d.join(f).is_file()));
    let text = match file {
        None => egui::RichText::new(format!("None ({}, the model's own)", kind.label())).weak(),
        Some(f) if missing => egui::RichText::new(format!("Missing ({}) {}", kind.label(), material_title(f))).color(ERROR),
        Some(f) => egui::RichText::new(format!("{} {}  ({})", kind.icon(), material_title(f), kind.label())),
    };
    let hovering = egui::DragAndDrop::payload::<AssetPayload>(ui.ctx());
    let resp = ui.add(egui::Button::new(text).min_size(egui::vec2(180.0, 0.0)));
    if let Some(p) = hovering.filter(|_| resp.contains_pointer()) {
        let fits = kind.accepts(&p.relative);
        let color = if fits { egui::Color32::from_rgb(110, 200, 120) } else { egui::Color32::from_rgb(220, 90, 80) };
        ui.painter().rect_stroke(resp.rect.expand(1.0), 3.0, egui::Stroke::new(1.5f32, color), egui::StrokeKind::Outside);
    }
    if let Some(p) = resp.dnd_release_payload::<AssetPayload>()
        && kind.accepts(&p.relative)
    {
        let (r, sl, f) = (rel.to_string(), slot.to_string(), p.relative.clone());
        s.queue(move |w| {
            if let Err(e) = model_extract::set_remap(w, &r, &sl, Some(f)) {
                crate::state::set_status(w, e);
            }
        });
    }
    let resp = resp.on_hover_text(match file {
        Some(f) => format!("{slot} uses {f}: click to show it. Drop another material file here to use that one."),
        None => format!("{slot} uses the model's own material. Drop a material file (.material.ron) here to use it instead."),
    });
    if resp.clicked()
        && let Some(f) = file
    {
        let now = ui.input(|i| i.time);
        crate::ui::object_field::ping_file(world, s, f, now);
    }
    if file.is_some() && ui.small_button("Remove remap").on_hover_text("Use the model's own material for this slot again").clicked() {
        let (r, sl) = (rel.to_string(), slot.to_string());
        s.queue(move |w| {
            if let Err(e) = model_extract::set_remap(w, &r, &sl, None) {
                crate::state::set_status(w, e);
            }
        });
    }
}

fn materials_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str, facts: &ModelFacts) {
    let info = match &facts.info {
        Ok(info) => info,
        Err(e) => {
            ui.weak(e.as_str());
            return;
        }
    };
    extract_buttons(ui, world, s, rel, !info.materials.is_empty());
    ui.weak(
        "Extract Materials writes each material as a .material.ron and remaps the slots to them: every object \
         showing the model, and the built game, then use the files, so editing one changes the model.",
    );
    if info.materials.is_empty() {
        ui.weak("No materials.");
        return;
    }
    let remap = model_extract::remap(world, rel);
    // Unity's "Remapped Materials" list: each slot, then the material it uses
    // under it (the Inspector is too narrow for one wide table).
    ui.add_space(4.0);
    for (i, m) in info.materials.iter().enumerate() {
        if i > 0 {
            ui.separator();
        }
        let c = Color::linear_rgba(m.base_color[0], m.base_color[1], m.base_color[2], m.base_color[3]).to_srgba();
        let color = egui::Color32::from_rgba_unmultiplied(
            (c.red * 255.0).round() as u8,
            (c.green * 255.0).round() as u8,
            (c.blue * 255.0).round() as u8,
            (c.alpha * 255.0).round() as u8,
        );
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 2.0, color);
            let detail = format!(
                "{}\nBase color #{:02x}{:02x}{:02x}, texture: {}",
                m.name,
                color.r(),
                color.g(),
                color.b(),
                m.texture.as_deref().unwrap_or("none")
            );
            ui.add(egui::Label::new(m.name.as_str()).truncate()).on_hover_text(detail);
        });
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            remap_field(ui, world, s, rel, &m.name, remap.file_for(&m.name));
        });
    }
}

/// The pane under the settings: splitter, title bar (with the clip
/// controls in clip mode) and the rendered model.
fn preview_pane(ui: &mut egui::Ui, world: &mut World, rel: &str, name: &str, facts: &ModelFacts, tab: ModelTab, max_height: f32) {
    // The splitter: drag it to give the preview more or less room.
    let (strip, drag) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::drag());
    let drag = drag.on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical);
    drag.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Preview splitter"));
    let line = if drag.hovered() || drag.dragged() { ui.visuals().selection.stroke.color } else { ui.visuals().widgets.noninteractive.bg_stroke.color };
    ui.painter().hline(strip.x_range(), strip.center().y, egui::Stroke::new(2.0f32, line));
    if drag.dragged() {
        let mut m = world.resource_mut::<ModelInspector>();
        m.preview_height = (m.preview_height - drag.drag_delta().y).clamp(MIN_PREVIEW_HEIGHT, max_height);
    }

    let (picked, dropped_model) = {
        let m = world.resource::<ModelInspector>();
        (m.page.clip.clone(), m.page.preview_model.clone())
    };
    // Clip mode: the Animation tab with a clip of this model picked.
    let clip = match (tab, picked) {
        (ModelTab::Animation, Some(n)) => facts.info.as_ref().ok().and_then(|i| i.clips.iter().find(|c| c.name == n)).cloned(),
        _ => None,
    };
    let shown_model = match &clip {
        Some(_) => dropped_model.clone().unwrap_or_else(|| rel.to_string()),
        None => rel.to_string(),
    };
    let looped = clip.as_ref().is_some_and(|c| shown_settings(world, rel).clip_loops(&c.name));
    let view = model_preview::view(world, &shown_model);

    // Title bar.
    ui.horizontal(|ui| {
        let title = clip.as_ref().map_or(name.to_string(), |c| c.name.clone());
        ui.label(egui::RichText::new(title).strong());
        if clip.is_some() && shown_model != rel {
            let other = std::path::Path::new(&shown_model).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            ui.weak(format!("on {other}"));
            if ui.small_button(format!("↩ Back to {name}")).on_hover_text("Play the clip on its own model again").clicked() {
                world.resource_mut::<ModelInspector>().page.preview_model = None;
            }
        }
    });
    if let Some(c) = &clip {
        clip_controls(ui, world, c, view.clip.as_ref());
    }

    // The image.
    let size = ui.available_size().max(egui::vec2(32.0, 32.0));
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Model preview"));
    let ppp = ui.ctx().pixels_per_point();
    let pixels = UVec2::new(
        ((rect.width() * ppp / 8.0).round() as u32 * 8).max(8),
        ((rect.height() * ppp / 8.0).round() as u32 * 8).max(8),
    );
    let clip_request = clip.as_ref().map(|c| ClipRequest { source_model: rel.to_string(), name: c.name.clone(), looped, fps: c.frame_rate() });
    model_preview::request(world, PreviewRequest { inspected: rel.to_string(), model: shown_model.clone(), clip: clip_request, size: pixels });

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, egui::Color32::from_gray(48));
    match (view.texture, view.ready) {
        (Some(tex), true) => {
            painter.image(tex, rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        _ if view.error.is_none() => {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Preparing preview…", egui::FontId::proportional(12.0), egui::Color32::GRAY);
        }
        _ => {}
    }
    if let Some(err) = &view.error {
        let galley = painter.layout(err.clone(), egui::FontId::proportional(12.0), ERROR, (rect.width() - 16.0).max(40.0));
        painter.galley(rect.left_top() + egui::vec2(8.0, 8.0), galley, ERROR);
    }
    if let (Some(c), Some(v)) = (&clip, &view.clip) {
        let text = model_preview::time_readout(v.time, v.duration, c.frame_rate());
        painter.text(rect.center_bottom() - egui::vec2(0.0, 10.0), egui::Align2::CENTER_BOTTOM, text, egui::FontId::proportional(13.0), egui::Color32::from_gray(225));
    }

    // Orbit and zoom.
    if resp.dragged_by(egui::PointerButton::Primary) {
        let d = resp.drag_delta();
        model_preview::orbit_by(world, Vec2::new(d.x, d.y));
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            model_preview::zoom_by(world, scroll / 50.0);
        }
    }

    // A model dropped on the clip preview plays the clip.
    if clip.is_some() && egui::DragAndDrop::has_payload_of_type::<AssetPayload>(ui.ctx()) {
        let hovered_model = resp.dnd_hover_payload::<AssetPayload>().filter(|p| model_import::is_model_file(&p.relative));
        if hovered_model.is_some() {
            painter.rect_stroke(rect.shrink(1.0), 2.0, egui::Stroke::new(2.0f32, ui.visuals().selection.stroke.color), egui::StrokeKind::Inside);
        }
        if let Some(p) = resp.dnd_release_payload::<AssetPayload>()
            && model_import::is_model_file(&p.relative)
        {
            let model = (p.relative != rel).then(|| p.relative.clone());
            world.resource_mut::<ModelInspector>().page.preview_model = model;
        }
    }
    resp.on_hover_text(if clip.is_some() {
        "Drag to turn, wheel to zoom. Drop a model here to play the clip on it."
    } else {
        "Drag to turn, wheel to zoom."
    });
}

/// Play / pause, the timeline and the speed (Unity's clip preview bar).
fn clip_controls(ui: &mut egui::Ui, world: &mut World, clip: &ClipInfo, view: Option<&model_preview::ClipView>) {
    ui.horizontal(|ui| {
        let playing = view.is_some_and(|v| v.playing);
        let enabled = view.is_some();
        if ui
            .add_enabled(enabled, egui::Button::new(if playing { "⏸" } else { "▶" }))
            .on_hover_text(if playing { "Pause" } else { "Play" })
            .clicked()
        {
            model_preview::toggle_play(world);
        }
        let speed_width = 120.0;
        let timeline_width = (ui.available_width() - speed_width - 8.0).max(40.0);
        let (rect, r) = ui.allocate_exact_size(egui::vec2(timeline_width, 18.0), egui::Sense::click_and_drag());
        let (time, duration) = view.map_or((0.0, clip.seconds), |v| (v.time, v.duration));
        let duration = duration.max(1e-6);
        r.widget_info(|| egui::WidgetInfo::slider(enabled, time as f64, "Clip timeline"));
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2.0, egui::Color32::from_gray(38));
        // A tick per frame when they fit, else per second.
        let fps = clip.frame_rate();
        let frames = (duration * fps).round().max(1.0);
        let step = if rect.width() / frames >= 4.0 { 1.0 / fps } else { 1.0 };
        let mut t = 0.0;
        while t <= duration + 1e-4 {
            let x = rect.left() + rect.width() * (t / duration);
            let whole = (t - t.round()).abs() < 1e-4;
            let h = if whole { 8.0 } else { 4.0 };
            painter.vline(x, egui::Rangef::new(rect.bottom() - h, rect.bottom()), egui::Stroke::new(1.0f32, egui::Color32::from_gray(110)));
            t += step;
        }
        let x = rect.left() + rect.width() * (time / duration).clamp(0.0, 1.0);
        painter.vline(x, rect.y_range(), egui::Stroke::new(2.0f32, egui::Color32::WHITE));
        if enabled
            && (r.clicked() || r.dragged())
            && let Some(pos) = r.interact_pointer_pos()
        {
            model_preview::seek(world, ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0) * duration);
        }
        let mut speed = view.map_or(1.0, |v| v.speed);
        let slider = egui::Slider::new(&mut speed, model_preview::MIN_SPEED..=model_preview::MAX_SPEED).suffix("x").fixed_decimals(2);
        if ui.add_enabled(enabled, slider).on_hover_text("Playback speed").changed() {
            model_preview::set_speed(world, speed);
        }
    });
}
