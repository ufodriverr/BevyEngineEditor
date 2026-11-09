//! ProBuilder's UV Editor, small: the UV window (Window > UV Editor, or the
//! Edit Mesh toolbar's UV Editor button) shows the faces selected with
//! Edit Mesh as UV outlines over their material's texture; drag inside them
//! to move the UVs, the corner square to scale them, the round handle above
//! them to rotate them (each drag is one undo step; the faces become manual
//! UVs). Reset UVs goes back to automatic UVs.
//!
//! The ProMesh Inspector card shows the selected faces' automatic UV
//! settings ([`card_section`]: world space, fill, scale, offset, rotation,
//! flips). Everything goes through [`promesh_ops::apply_uv`], which
//! `editor.promesh_uv` calls too.

use std::collections::HashMap;

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::MaterialSpec;
use editor_runtime::material_asset::SharedMaterial;
use editor_runtime::pro_mesh::{ProMesh, UvFill, uv};

use super::EditorUiState;
use super::scene_tools::SceneTool;
use super::scene_tools::mesh_edit::MeshEditState;
use crate::history::History;
use crate::promesh_ops::{self, UvOp};
use crate::state::set_status;

/// What a drag in the UV canvas does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UvDragKind {
    Move,
    Scale,
    Rotate,
}

/// A drag in progress: the mesh when it started (manual UVs), so each frame
/// applies the whole motion to it (no drift).
struct UvDrag {
    kind: UvDragKind,
    entity: Entity,
    faces: Vec<usize>,
    start_mesh: ProMesh,
    /// Where the pointer started, in UV units.
    start_uv: Vec2,
    /// The UVs' center when it started.
    center: Vec2,
}

/// The UV window's state (a resource from the first time it opens).
#[derive(Resource)]
pub struct UvEditorWindow {
    pub open: bool,
    /// Pixels per UV unit, relative to the canvas size.
    zoom: f32,
    /// The UV point at the canvas center.
    pan: Vec2,
    /// Asked by opening the window and by its Frame button: fit the view to
    /// the faces' UVs and the texture the next time it draws.
    frame_request: bool,
    drag: Option<UvDrag>,
    /// The texture shown: (asset path, its handle (kept loaded), egui's id).
    texture: Option<(String, Handle<Image>, egui::TextureId)>,
    /// Material file -> its texture (read once while the window is open).
    file_textures: HashMap<String, String>,
}

impl Default for UvEditorWindow {
    fn default() -> Self {
        UvEditorWindow {
            open: false,
            zoom: 1.0,
            pan: Vec2::splat(0.5),
            frame_request: true,
            drag: None,
            texture: None,
            file_textures: HashMap::new(),
        }
    }
}

/// Open the window (Window > UV Editor, the Edit Mesh toolbar).
pub fn open(world: &mut World) {
    let mut w = world.get_resource_or_insert_with(UvEditorWindow::default);
    w.open = true;
    w.frame_request = true;
    // Material files may have changed since it was last open.
    w.file_textures.clear();
}

/// The object and faces the UV tools work on: Edit Mesh's selected faces.
fn target(world: &World, s: &EditorUiState) -> Option<(Entity, Vec<usize>)> {
    let SceneTool::MeshEdit(e) = s.scene_tool else { return None };
    let st = world.get_resource::<MeshEditState>()?;
    let pm = world.get::<ProMesh>(e)?;
    (st.entity() == Some(e)).then(|| (e, editor_runtime::pro_mesh::ops::valid_faces(pm, &st.selection.faces)))
}

/// The base-colour texture of the faces' material (their slot's file, or the object's own material).
fn texture_path(world: &World, win: &mut UvEditorWindow, e: Entity, pm: &ProMesh, faces: &[usize]) -> Option<String> {
    let slot = faces.first().and_then(|&f| pm.faces.get(f)).map_or(0, |f| f.material);
    let file = pm.slot_material(slot).map(str::to_string).or_else(|| world.get::<SharedMaterial>(e).map(|s| s.path.trim().to_string()).filter(|p| !p.is_empty()));
    let path = match file {
        Some(file) => {
            if !win.file_textures.contains_key(&file) {
                let tex = crate::project_ops::assets_dir(world)
                    .ok()
                    .and_then(|a| std::fs::read_to_string(a.join(&file)).ok())
                    .and_then(|t| editor_runtime::material_asset::material_from_ron(&t).ok())
                    .map(|spec| spec.texture)
                    .unwrap_or_default();
                win.file_textures.insert(file.clone(), tex);
            }
            win.file_textures.get(&file).cloned().unwrap_or_default()
        }
        None => world.get::<MaterialSpec>(e).map(|m| m.texture.clone()).unwrap_or_default(),
    };
    let path = path.trim().to_string();
    (!path.is_empty()).then_some(path)
}

/// The egui texture for an asset path (loaded once, kept while it is shown).
fn texture_id(world: &mut World, win: &mut UvEditorWindow, path: &str) -> egui::TextureId {
    if let Some((p, _, id)) = &win.texture
        && p == path
    {
        return *id;
    }
    let handle: Handle<Image> = world.resource::<AssetServer>().load(path.to_string());
    let id = world.resource_mut::<bevy_egui::EguiUserTextures>().add_image(bevy_egui::EguiTextureHandle::Weak(handle.id()));
    win.texture = Some((path.to_string(), handle, id));
    id
}

/// Apply a UV change as one undo step (a failure goes to the status bar).
fn run(world: &mut World, e: Entity, op: UvOp, faces: &[usize]) {
    match promesh_ops::apply_uv(world, e, op, faces) {
        Ok(_) => crate::history::commit(world, op.label()),
        Err(err) => set_status(world, err),
    }
}

/// The UV window (drawn while it is open).
pub fn window(ctx: &egui::Context, world: &mut World, s: &mut EditorUiState) {
    if !world.get_resource::<UvEditorWindow>().is_some_and(|w| w.open) {
        return;
    }
    let target = target(world, s);
    // First opened inside the Scene view's top-right corner (the Edit Mesh
    // toolbar is on its left), else the middle of the window.
    let at = match world.resource::<crate::state::EditorState>().viewport_rect {
        Some(r) => (egui::Align2::RIGHT_TOP, egui::pos2(r.max.x - 12.0, r.min.y + 40.0)),
        None => (egui::Align2::CENTER_CENTER, ctx.content_rect().center()),
    };
    world.resource_scope::<UvEditorWindow, _>(|world, mut win| {
        let win: &mut UvEditorWindow = &mut win;
        let mut open = true;
        egui::Window::new("UV Editor")
            .id(egui::Id::new("uv_editor_window"))
            .pivot(at.0)
            .default_pos(at.1)
            .open(&mut open)
            .default_size([420.0, 460.0])
            .resizable(true)
            .show(ctx, |ui| contents(ui, world, win, target.clone()));
        if !open {
            win.open = false;
            win.drag = None;
        }
    });
}

fn contents(ui: &mut egui::Ui, world: &mut World, win: &mut UvEditorWindow, target: Option<(Entity, Vec<usize>)>) {
    let Some((e, faces)) = target.filter(|(_, f)| !f.is_empty()) else {
        ui.label("Select faces with Edit Mesh (Face mode) to see and edit their UVs.");
        win.drag = None;
        return;
    };
    let Some(pm) = world.get::<ProMesh>(e).cloned() else { return };
    let to_world = promesh_ops::object_matrix(world, e);
    let manual = faces.iter().filter(|&&f| uv::is_manual(&pm, f)).count();
    ui.horizontal_wrapped(|ui| {
        let mode = match manual {
            0 => "automatic".to_string(),
            m if m == faces.len() => "manual".to_string(),
            m => format!("{m} manual"),
        };
        ui.label(format!("{} faces, {mode} UVs", faces.len()));
        if ui.button("Reset UVs").on_hover_text("Back to automatic UVs with the default settings").clicked() {
            run(world, e, UvOp::Reset, &faces);
        }
        if ui.button("Make Manual").on_hover_text("Keep the UVs as they are now (then drag them here)").clicked() {
            run(world, e, UvOp::Manual, &faces);
        }
        for (label, tip, op) in [
            ("Rotate -90", "Turn the UVs a quarter clockwise", UvOp::Rotate(-90.0)),
            ("Rotate +90", "Turn the UVs a quarter counter-clockwise", UvOp::Rotate(90.0)),
            ("Flip U", "Mirror the UVs left to right", UvOp::Scale(Vec2::new(-1.0, 1.0))),
            ("Flip V", "Mirror the UVs top to bottom", UvOp::Scale(Vec2::new(1.0, -1.0))),
        ] {
            if ui.small_button(label).on_hover_text(tip).clicked() {
                run(world, e, op, &faces);
            }
        }
        ui.add(egui::Slider::new(&mut win.zoom, 0.1..=8.0).logarithmic(true).text("zoom"));
        if ui.small_button("Frame").on_hover_text("Fit the view to the faces' UVs and the texture").clicked() {
            win.frame_request = true;
        }
    });
    let tex = texture_path(world, win, e, &pm, &faces);
    let size = ui.available_size().max(egui::vec2(200.0, 200.0));
    let (resp, painter) = ui.allocate_painter(size, egui::Sense::click_and_drag());
    let rect = resp.rect;
    painter.rect_filled(rect, 0.0, egui::Color32::from_gray(30));
    if win.frame_request {
        win.frame_request = false;
        // The UVs and the 0..1 tile, with a margin (ppu below: zoom 1 shows 1.25 units).
        let (lo, hi) = uv::uv_bounds(&pm, &faces, &to_world).map_or((Vec2::ZERO, Vec2::ONE), |(lo, hi)| (lo.min(Vec2::ZERO), hi.max(Vec2::ONE)));
        win.pan = (lo + hi) * 0.5;
        win.zoom = (0.9 / 0.8 / (hi - lo).max_element().max(1e-3)).clamp(0.1, 8.0);
    }
    let ppu = win.zoom * rect.width().min(rect.height()) * 0.8;
    let pan = win.pan;
    let to_screen = |u: Vec2| egui::pos2(rect.center().x + (u.x - pan.x) * ppu, rect.center().y + (u.y - pan.y) * ppu);
    let to_uv = |p: egui::Pos2| Vec2::new(pan.x + (p.x - rect.center().x) / ppu, pan.y + (p.y - rect.center().y) / ppu);
    // The texture: the 0..1 tile, and its neighbours dimmed (tiling).
    let tile = |i: i32, j: i32| egui::Rect::from_min_max(to_screen(Vec2::new(i as f32, j as f32)), to_screen(Vec2::new(i as f32 + 1.0, j as f32 + 1.0)));
    let full_uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    match &tex {
        Some(path) => {
            let id = texture_id(world, win, path);
            for i in -1..=1 {
                for j in -1..=1 {
                    let tint = if i == 0 && j == 0 { egui::Color32::WHITE } else { egui::Color32::from_gray(90) };
                    painter.image(id, tile(i, j), full_uv, tint);
                }
            }
        }
        None => {
            painter.rect_stroke(tile(0, 0), 0.0, egui::Stroke::new(1.0f32, egui::Color32::from_gray(110)), egui::StrokeKind::Inside);
            painter.text(tile(0, 0).center(), egui::Align2::CENTER_CENTER, "no texture", egui::FontId::proportional(12.0), egui::Color32::from_gray(120));
        }
    }
    // Grid lines every UV unit.
    for k in -3..=4 {
        let x = to_screen(Vec2::new(k as f32, 0.0)).x;
        let y = to_screen(Vec2::new(0.0, k as f32)).y;
        let stroke = egui::Stroke::new(1.0f32, egui::Color32::from_white_alpha(if k == 0 || k == 1 { 60 } else { 25 }));
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], stroke);
        painter.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], stroke);
    }
    // The faces' UV outlines.
    let outline = egui::Color32::from_rgb(255, 160, 40);
    for &f in &faces {
        let uvs = uv::face_uvs(&pm, f, &to_world);
        let pts: Vec<egui::Pos2> = uvs.iter().map(|u| to_screen(*u)).collect();
        painter.add(egui::Shape::convex_polygon(pts.clone(), outline.gamma_multiply(0.12), egui::Stroke::NONE));
        painter.add(egui::Shape::closed_line(pts.clone(), egui::Stroke::new(1.5f32, outline)));
        for p in pts {
            painter.circle_filled(p, 2.5, outline);
        }
    }
    let Some((lo, hi)) = uv::uv_bounds(&pm, &faces, &to_world) else { return };
    let center = (lo + hi) * 0.5;
    let bounds = egui::Rect::from_two_pos(to_screen(lo), to_screen(hi));
    let scale_handle = egui::Rect::from_center_size(bounds.right_bottom(), egui::vec2(10.0, 10.0));
    let rotate_handle = egui::pos2(bounds.center().x, bounds.top() - 22.0);
    painter.rect_stroke(bounds, 0.0, egui::Stroke::new(1.0f32, egui::Color32::from_white_alpha(120)), egui::StrokeKind::Outside);
    painter.rect_filled(scale_handle, 1.0, egui::Color32::WHITE);
    painter.line_segment([egui::pos2(bounds.center().x, bounds.top()), rotate_handle], egui::Stroke::new(1.0f32, egui::Color32::WHITE));
    painter.circle(rotate_handle, 6.0, egui::Color32::from_rgb(110, 210, 255), egui::Stroke::new(1.0f32, egui::Color32::BLACK));

    // Pan (right / middle drag) and zoom (wheel).
    if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
        let d = resp.drag_delta();
        win.pan -= Vec2::new(d.x, d.y) / ppu;
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            win.zoom = (win.zoom * (1.0 + scroll * 0.002)).clamp(0.1, 8.0);
        }
    }
    // Primary drags: move inside the UVs, scale at the corner, rotate at the round handle.
    if resp.drag_started_by(egui::PointerButton::Primary)
        && let Some(p) = resp.interact_pointer_pos()
    {
        let kind = if p.distance(rotate_handle) <= 9.0 {
            Some(UvDragKind::Rotate)
        } else if scale_handle.expand(4.0).contains(p) {
            Some(UvDragKind::Scale)
        } else if bounds.expand(4.0).contains(p) {
            Some(UvDragKind::Move)
        } else {
            None
        };
        if let Some(kind) = kind {
            let mut start_mesh = pm.clone();
            uv::make_manual(&mut start_mesh, &faces, &to_world);
            win.drag = Some(UvDrag { kind, entity: e, faces: faces.clone(), start_mesh, start_uv: to_uv(p), center });
        }
    }
    if let Some(drag) = &win.drag
        && drag.entity == e
        && resp.dragged_by(egui::PointerButton::Primary)
        && let Some(p) = resp.interact_pointer_pos()
    {
        let now = to_uv(p);
        let (c, a) = (drag.center, drag.start_uv);
        let mut out = drag.start_mesh.clone();
        let label = match drag.kind {
            UvDragKind::Move => {
                uv::transform(&mut out, &drag.faces, &to_world, |u| u + (now - a));
                "Move UVs"
            }
            UvDragKind::Scale => {
                let k = (now - c).length() / (a - c).length().max(1e-6);
                uv::transform(&mut out, &drag.faces, &to_world, |u| c + (u - c) * k);
                "Scale UVs"
            }
            UvDragKind::Rotate => {
                let turn = (now - c).to_angle() - (a - c).to_angle();
                let r = Vec2::from_angle(turn);
                uv::transform(&mut out, &drag.faces, &to_world, |u| c + r.rotate(u - c));
                "Rotate UVs"
            }
        };
        promesh_ops::write_mesh(world, e, out);
        // One undo step for the drag (History commits once the mouse is up).
        world.resource_mut::<History>().request_commit(label);
    }
    if !ui.input(|i| i.pointer.primary_down()) {
        win.drag = None;
    }
}

/// The ProMesh card's UV part: the selected faces' automatic UV settings
/// (while Edit Mesh has faces selected on this object).
pub fn card_section(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity) {
    let Some((te, faces)) = target(world, s) else { return };
    if te != e || faces.is_empty() {
        return;
    }
    let Some(pm) = world.get::<ProMesh>(e).cloned() else { return };
    let first = pm.faces[faces[0]].uv;
    let manual = faces.iter().filter(|&&f| uv::is_manual(&pm, f)).count();
    ui.separator();
    ui.label(egui::RichText::new(format!("UVs of {} selected faces", faces.len())).strong());
    if manual > 0 {
        ui.weak(format!("{manual} of them have manual UVs (the UV Editor's); changing a setting here makes them automatic again."));
    }
    let mut s2 = first;
    let mut changed = false;
    egui::Grid::new("promesh_auto_uv").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label("World space");
        changed |= ui.checkbox(&mut s2.world_space, "").on_hover_text("Project world positions: textures line up across objects").changed();
        ui.end_row();
        ui.label("Fill");
        ui.horizontal(|ui| {
            for f in UvFill::ALL {
                let label = match f {
                    UvFill::Tile => "Tile",
                    UvFill::Fit => "Fit",
                    UvFill::Stretch => "Stretch",
                };
                changed |= ui.selectable_value(&mut s2.fill, f, label).changed();
            }
        });
        ui.end_row();
        ui.label("Scale");
        ui.horizontal(|ui| {
            changed |= ui.add(egui::DragValue::new(&mut s2.scale.x).speed(0.01).prefix("u ")).changed();
            changed |= ui.add(egui::DragValue::new(&mut s2.scale.y).speed(0.01).prefix("v ")).changed();
        });
        ui.end_row();
        ui.label("Offset");
        ui.horizontal(|ui| {
            changed |= ui.add(egui::DragValue::new(&mut s2.offset.x).speed(0.01).prefix("u ")).changed();
            changed |= ui.add(egui::DragValue::new(&mut s2.offset.y).speed(0.01).prefix("v ")).changed();
        });
        ui.end_row();
        ui.label("Rotation");
        changed |= ui.add(egui::DragValue::new(&mut s2.rotation).speed(1.0).suffix(" deg")).changed();
        ui.end_row();
        ui.label("Flip");
        ui.horizontal(|ui| {
            changed |= ui.checkbox(&mut s2.flip_u, "U").changed();
            changed |= ui.checkbox(&mut s2.flip_v, "V").changed();
        });
        ui.end_row();
    });
    if changed {
        match promesh_ops::apply_uv(world, e, UvOp::Auto(s2), &faces) {
            // A field drag is one undo step (History commits once the mouse is up).
            Ok(_) => world.resource_mut::<History>().request_commit("Auto UVs"),
            Err(err) => set_status(world, err),
        }
    }
    ui.horizontal(|ui| {
        if ui.button("Reset UVs").on_hover_text("Automatic UVs with the default settings").clicked() {
            run(world, e, UvOp::Reset, &faces);
        }
        if ui.button("UV Editor").on_hover_text("Drag, scale and rotate the UVs over the texture").clicked() {
            open(world);
        }
    });
}
