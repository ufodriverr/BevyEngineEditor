//! The Scene tab: the 3D view, the transform gizmo, click-to-select and asset drops.

use bevy::math::{DMat4, DQuat, DVec3};
use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::{EditorOnly, GameCamera, SimulationState};
use transform_gizmo_egui::{
    GizmoConfig, GizmoInteraction, GizmoMode, GizmoOrientation, config::TransformPivotPoint, math::Transform as GTransform,
};

use super::{EditorUiState, assets::AssetPayload};
use crate::camera::EditorCamera;
use crate::history::History;
use crate::picking::PickRequest;
use crate::state::{EditorState, GizmoTool, Selection, ViewMode};

fn bevy_to_gizmo(t: &Transform) -> GTransform {
    GTransform::from_scale_rotation_translation(t.scale.as_dvec3(), t.rotation.as_dquat(), t.translation.as_dvec3())
}

fn gizmo_to_bevy(g: &GTransform) -> Transform {
    Transform {
        translation: DVec3::from(g.translation).as_vec3(),
        rotation: DQuat::from(g.rotation).as_quat().normalize(),
        scale: DVec3::from(g.scale).as_vec3(),
    }
}

/// Height of the Game view toolbar.
const GAME_BAR_H: f32 = 24.0;

fn to_bevy_rect(r: egui::Rect) -> Rect {
    Rect::new(r.min.x, r.min.y, r.max.x, r.max.y)
}

fn to_egui_rect(r: Rect) -> egui::Rect {
    egui::Rect::from_min_max(egui::pos2(r.min.x, r.min.y), egui::pos2(r.max.x, r.max.y))
}

/// Game view (standalone): the toolbar (aspect, Maximize, Maximize On Play,
/// Stats), the letterbox bars and the Stats box. Sets and returns the rect the
/// game camera renders into.
fn game_view_chrome(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rect: egui::Rect) -> egui::Rect {
    let bar = egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.min.y + GAME_BAR_H));
    let area = egui::Rect::from_min_max(egui::pos2(rect.min.x, bar.max.y), rect.max);
    let ppp = ui.ctx().pixels_per_point();
    let (aspect, mut stats, mut maximize_on_play) = {
        let st = world.resource::<EditorState>();
        (st.game_aspect, st.game_stats, st.maximize_on_play)
    };
    let (fitted, scale) = aspect.fit(to_bevy_rect(area), ppp);
    let game = to_egui_rect(fitted);

    let painter = ui.painter_at(rect);
    painter.rect_filled(bar, 0.0, ui.visuals().panel_fill);
    let bars = egui::Color32::from_gray(14);
    for r in [
        egui::Rect::from_min_max(area.min, egui::pos2(area.max.x, game.min.y)),
        egui::Rect::from_min_max(egui::pos2(area.min.x, game.max.y), area.max),
        egui::Rect::from_min_max(egui::pos2(area.min.x, game.min.y), egui::pos2(game.min.x, game.max.y)),
        egui::Rect::from_min_max(egui::pos2(game.max.x, game.min.y), egui::pos2(area.max.x, game.max.y)),
    ] {
        if r.width() > 0.5 && r.height() > 0.5 {
            painter.rect_filled(r, 0.0, bars);
        }
    }

    let mut new_aspect = aspect;
    let mut maximized = s.maximized.is_some();
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(bar.shrink2(egui::vec2(6.0, 1.0))).layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            egui::ComboBox::from_id_salt("game_aspect").selected_text(aspect.label()).width(110.0).show_ui(ui, |ui| {
                for a in crate::state::GAME_ASPECTS {
                    ui.selectable_value(&mut new_aspect, *a, a.label());
                }
            });
            if let Some(scale) = scale {
                let text = format!("Scale {:.0}%", scale * 100.0);
                if scale < 0.999 {
                    ui.weak(text).on_hover_text("The resolution is larger than the view: shown scaled down");
                } else {
                    ui.weak(text);
                }
            }
            ui.separator();
            if ui
                .toggle_value(&mut maximized, "Maximize")
                .on_hover_text("Fill the editor with this view; click again to bring the panels back")
                .clicked()
            {
                s.pending_maximize = true;
            }
            ui.toggle_value(&mut maximize_on_play, "Maximize On Play")
                .on_hover_text("Maximize this view when ▶ Play starts, restore the panels on Stop");
            ui.toggle_value(&mut stats, "Stats").on_hover_text("FPS, visible meshes, triangles and lights");
        },
    );
    let hovered = ui.rect_contains_pointer(game);
    {
        let mut st = world.resource_mut::<EditorState>();
        st.game_hovered = hovered;
        st.game_rect = Some(fitted);
        st.game_aspect = new_aspect;
        st.game_stats = stats;
        st.maximize_on_play = maximize_on_play;
    }
    if stats {
        let now = world.resource::<Time<Real>>().elapsed_secs_f64();
        if s.game_stats_text.as_ref().is_none_or(|(t, _)| now - t > 0.25) {
            let px = ((game.width() * ppp) as u32, (game.height() * ppp) as u32);
            s.game_stats_text = Some((now, game_stats_text(world, px)));
        }
        if let Some((_, text)) = &s.game_stats_text {
            let galley = painter.layout_no_wrap(text.clone(), egui::FontId::monospace(11.0), egui::Color32::WHITE);
            let size = galley.size() + egui::vec2(12.0, 10.0);
            let pos = egui::pos2(game.max.x - size.x - 8.0, game.min.y + 8.0);
            let frame = egui::Rect::from_min_size(pos, size);
            painter.rect_filled(frame, 4.0, egui::Color32::from_black_alpha(170));
            painter.galley(frame.min + egui::vec2(6.0, 5.0), galley, egui::Color32::WHITE);
        }
    }
    game
}

/// Triangles of a triangle-list mesh; None when its data lives only in the render world.
fn mesh_triangles(mesh: &Mesh) -> Option<u64> {
    if mesh.primitive_topology() != bevy::mesh::PrimitiveTopology::TriangleList {
        return Some(0);
    }
    match mesh.try_indices_option() {
        Ok(Some(indices)) => Some(indices.len() as u64 / 3),
        Ok(None) => mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok().map(|v| v.len() as u64 / 3),
        Err(_) => None,
    }
}

/// The Stats box (Unity's Game view Stats): frame rate, what the game camera draws.
fn game_stats_text(world: &mut World, (w, h): (u32, u32)) -> String {
    use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
    let diag = world.get_resource::<DiagnosticsStore>();
    let value = |path| diag.and_then(|d| d.get(path)).and_then(|d| d.smoothed()).unwrap_or(0.0);
    let (fps, ms) = (value(&FrameTimeDiagnosticsPlugin::FPS), value(&FrameTimeDiagnosticsPlugin::FRAME_TIME));
    let mut visible = Vec::new();
    let mut total = 0usize;
    let mut q = world.query_filtered::<(&Mesh3d, &ViewVisibility), Without<EditorOnly>>();
    for (mesh, vis) in q.iter(world) {
        total += 1;
        if vis.get() {
            visible.push(mesh.id());
        }
    }
    let meshes = world.resource::<Assets<Mesh>>();
    let (mut tris, mut unreadable) = (0u64, 0usize);
    for id in &visible {
        match meshes.get(*id).and_then(mesh_triangles) {
            Some(t) => tris += t,
            None => unreadable += 1,
        }
    }
    let lights = world.query_filtered::<(), (Or<(With<PointLight>, With<SpotLight>, With<DirectionalLight>)>, Without<EditorOnly>)>().iter(world).count();
    let tris = if tris >= 10_000 { format!("{:.1}k", tris as f64 / 1000.0) } else { tris.to_string() };
    let unreadable = if unreadable > 0 { format!(" (+{unreadable} GPU-only)") } else { String::new() };
    format!(
        "FPS        {fps:.0} ({ms:.1} ms)\nResolution {w}x{h}\nMeshes     {} visible / {total}\nTriangles  {tris}{unreadable}\nLights     {lights}\nEntities   {}",
        visible.len(),
        world.entities().count_spawned(),
    )
}

/// The Scene view's bar (Unity's Scene view toolbar): where the handle sits
/// (Pivot / Center), its axes (Global / Local), snapping with its increments,
/// 2D, and on the right what the view shows (playing, paused).
fn scene_view_bar(ui: &mut egui::Ui, world: &mut World, bar: egui::Rect, label: &str) {
    ui.painter_at(bar).rect_filled(bar, 0.0, ui.visuals().panel_fill);
    let ctx = ui.ctx().clone();
    let key = |cmd| super::commands::key_text(&ctx, cmd).map(|k| format!(" ({k})")).unwrap_or_default();
    let (pivot_key, space_key) = (key(super::commands::Cmd::TogglePivot), key(super::commands::Cmd::ToggleSpace));
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(bar.shrink2(egui::vec2(6.0, 1.0))).layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            let mut st = world.resource_mut::<EditorState>();
            let st = &mut *st;
            egui::ComboBox::from_id_salt("scene_pivot")
                .selected_text(if st.pivot_center { "Center" } else { "Pivot" })
                .width(70.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut st.pivot_center, false, "Pivot").on_hover_text(
                        "The handle sits on the object's own origin; several objects rotate / scale each around their own",
                    );
                    ui.selectable_value(&mut st.pivot_center, true, "Center")
                        .on_hover_text("The handle sits at the selection's middle; several objects rotate / scale around it together");
                })
                .response
                .on_hover_text(format!("Handle position: Pivot or Center{pivot_key}"));
            egui::ComboBox::from_id_salt("scene_space")
                .selected_text(if st.local_space { "Local" } else { "🌐 Global" })
                .width(80.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut st.local_space, false, "🌐 Global").on_hover_text("The handles follow the world's axes");
                    ui.selectable_value(&mut st.local_space, true, "Local").on_hover_text("The handles follow the object's own rotation");
                })
                .response
                .on_hover_text(format!("Handle rotation: Global or Local{space_key}"));
            ui.separator();
            ui.toggle_value(&mut st.snapping, "⊞ Snap")
                .on_hover_text("Snap moves, rotations and scales to the increments next to it (hold Ctrl to flip it while dragging)");
            ui.add(egui::DragValue::new(&mut st.snap_translate).speed(0.05).range(0.001..=100.0).max_decimals(3))
                .on_hover_text("Move increment (units)");
            ui.add(egui::DragValue::new(&mut st.snap_rotate_degrees).speed(1.0).range(1.0..=180.0).suffix("°"))
                .on_hover_text("Rotate increment (degrees)");
            ui.add(egui::DragValue::new(&mut st.snap_scale).speed(0.01).range(0.01..=10.0).max_decimals(2))
                .on_hover_text("Scale increment");
            ui.separator();
            ui.toggle_value(&mut st.scene_2d, "2D").on_hover_text(
                "2D Scene view: orthographic, looking down -Z at the XY plane (sprites); right / middle drag pans, scroll zooms",
            );
            if !label.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(label);
                });
            }
        },
    );
}

/// The tools as a small vertical bar in the Scene view's corner (Unity 6's
/// Tools overlay): Select, Move, Rotate, Scale.
fn tools_overlay(ui: &mut egui::Ui, world: &mut World, at: egui::Rect) {
    use super::commands::Cmd;
    let ctx = ui.ctx().clone();
    ui.scope_builder(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::top_down(egui::Align::Center)), |ui| {
        egui::Frame::new()
            .fill(ui.visuals().panel_fill.gamma_multiply(0.92))
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(3))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let mut st = world.resource_mut::<EditorState>();
                for (tool, icon, cmd) in [
                    (GizmoTool::Select, "🖱", Cmd::ToolSelect),
                    (GizmoTool::Translate, "↔", Cmd::ToolMove),
                    (GizmoTool::Rotate, "⟲", Cmd::ToolRotate),
                    (GizmoTool::Scale, "⛶", Cmd::ToolScale),
                ] {
                    let button = egui::Button::new(egui::RichText::new(icon).size(15.0))
                        .selected(st.tool == tool)
                        .min_size(egui::vec2(24.0, 24.0));
                    if ui.add(button).on_hover_text(super::commands::tip(&ctx, cmd)).clicked() {
                        st.tool = tool;
                    }
                }
            });
    });
}

/// Where [`tools_overlay`] goes in the 3D view `rect`.
fn tools_overlay_rect(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_size(rect.min + egui::vec2(8.0, 8.0), egui::vec2(32.0, 4.0 * 26.0 + 8.0))
}

pub fn scene_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let full = ui.max_rect();
    // The Scene view has its bar on top (as in Unity); the 3D view is under it.
    let scene_view = world.resource::<EditorState>().view == ViewMode::Scene;
    let scene_bar = scene_view.then(|| egui::Rect::from_min_max(full.min, egui::pos2(full.max.x, full.min.y + GAME_BAR_H)));
    let rect = match scene_bar {
        Some(bar) => egui::Rect::from_min_max(egui::pos2(full.min.x, bar.max.y), full.max),
        None => full,
    };
    let ctx = ui.ctx().clone();
    let over_tools = scene_view && ctx.pointer_hover_pos().is_some_and(|p| tools_overlay_rect(rect).contains(p));
    let pointer_in = ctx.rect_contains_pointer(ui.layer_id(), rect) && !over_tools;

    {
        let mut st = world.resource_mut::<EditorState>();
        st.viewport_rect = Some(Rect::new(rect.min.x, rect.min.y, rect.max.x, rect.max.y));
        st.viewport_hovered = pointer_in;
        st.game_rect = None;
        st.game_hovered = false;
    }
    // Reserve the area so egui knows it's used.
    let response = ui.interact(rect, ui.id().with("scene_view"), egui::Sense::click_and_drag());

    let state = world.resource::<EditorState>().clone();
    let sim = *world.resource::<State<SimulationState>>().get();
    let overlay = world.get_resource::<crate::EditorOverlay>().is_some_and(|o| o.0);

    // Overlay: view label + hints.
    let painter = ui.painter_at(rect);
    let label = match (state.view, state.mode.is_standalone(), sim) {
        (ViewMode::Game, true, SimulationState::Editing) => "Game view (camera preview)",
        (ViewMode::Game, true, SimulationState::Playing) => "▶ Playing",
        (ViewMode::Game, true, SimulationState::Paused) => "⏸ Paused",
        (ViewMode::Game, false, _) if overlay => "Game view: the game runs behind the panels (Ctrl+Shift+E hides them).",
        (ViewMode::Game, false, _) => "The game renders in its own window. Switch to Scene view to fly around it.",
        (ViewMode::Scene, _, SimulationState::Playing) => "Scene view ▶ (playing)",
        (ViewMode::Scene, _, SimulationState::Paused) => "Scene view ⏸ (paused)",
        (ViewMode::Scene, _, _) => "",
    };
    let game_view = state.view == ViewMode::Game && state.mode.is_standalone();
    let label_top = if game_view { GAME_BAR_H + 8.0 } else { 8.0 };
    // The Game view draws its label after its letterbox bars (game_view_chrome),
    // the Scene view in its bar.
    if let Some(bar) = scene_bar {
        scene_view_bar(ui, world, bar, label);
        tools_overlay(ui, world, tools_overlay_rect(rect));
    }
    if !label.is_empty() && !game_view && !scene_view {
        painter.text(
            rect.left_top() + egui::vec2(10.0, label_top),
            egui::Align2::LEFT_TOP,
            label,
            egui::FontId::proportional(14.0),
            egui::Color32::from_white_alpha(200),
        );
    }
    if sim != SimulationState::Editing && state.mode.is_standalone() {
        painter.rect_stroke(rect.shrink(1.0), 0.0f32, egui::Stroke::new(2.0f32, egui::Color32::from_rgb(70, 130, 200)), egui::StrokeKind::Inside);
    }
    if state.view == ViewMode::Game && !state.mode.is_standalone() {
        return;
    }
    if game_view {
        let game = game_view_chrome(ui, world, s, rect);
        // The state and the focus hint go in the Game view's bar, right-aligned,
        // so the game's own UI (a score in the corner) stays uncovered.
        let focus = world.resource::<EditorState>().game_focus;
        let hint = match sim {
            SimulationState::Playing if focus => " · Esc gives the mouse back to the editor",
            SimulationState::Playing => " · Click the game to control it",
            _ => "",
        };
        let status = if sim == SimulationState::Editing { "Camera preview" } else { label };
        painter.text(
            egui::pos2(rect.right() - 10.0, rect.top() + GAME_BAR_H * 0.5),
            egui::Align2::RIGHT_CENTER,
            format!("{status}{hint}"),
            egui::FontId::proportional(12.0),
            egui::Color32::from_white_alpha(if sim == SimulationState::Playing && !focus { 220 } else { 150 }),
        );
        let has_cam = world
            .query::<&GameCamera>()
            .iter(world)
            .any(|c| c.primary);
        if !has_cam {
            painter.text(
                game.center(),
                egui::Align2::CENTER_CENTER,
                "No primary GameCamera in the scene.\nGameObject ▸ Camera adds one.",
                egui::FontId::proportional(16.0),
                egui::Color32::from_white_alpha(180),
            );
        }
        // Make the game camera (even while editing) preview into the viewport.
        return;
    }
    if state.view != ViewMode::Scene {
        return;
    }

    // ---- transform gizmo -------------------------------------------------
    let mut gizmo_focused = false;
    let selection: Vec<Entity> = world
        .resource::<Selection>()
        .entities
        .iter()
        .copied()
        .filter(|e| world.get::<Transform>(*e).is_some() && world.get::<EditorOnly>(*e).is_none())
        .collect();
    let cam = world
        .query_filtered::<(&Camera, &GlobalTransform), With<EditorCamera>>()
        .iter(world)
        .next()
        .map(|(c, t)| (c.clone(), *t));
    if state.tool != GizmoTool::Select
        && !selection.is_empty()
        && let Some((camera, cam_t)) = cam
        && camera.is_active
    {
        let view: DMat4 = cam_t.to_matrix().inverse().as_dmat4();
        let proj: DMat4 = camera.clip_from_view().as_dmat4();
        let modes = match (state.tool, state.scene_2d) {
            // 2D: the handles that stay in the XY plane.
            (GizmoTool::Translate | GizmoTool::Select, true) => {
                GizmoMode::TranslateX | GizmoMode::TranslateY | GizmoMode::TranslateXY
            }
            (GizmoTool::Rotate, true) => GizmoMode::RotateZ.into(),
            (GizmoTool::Scale, true) => GizmoMode::ScaleX | GizmoMode::ScaleY | GizmoMode::ScaleXY,
            (GizmoTool::Translate | GizmoTool::Select, false) => GizmoMode::all_translate(),
            (GizmoTool::Rotate, false) => GizmoMode::all_rotate(),
            (GizmoTool::Scale, false) => GizmoMode::all_scale(),
        };
        let ctrl = ui.input(|i| i.modifiers.ctrl);
        let snapping = state.snapping != ctrl;
        let config = GizmoConfig {
            view_matrix: view.into(),
            projection_matrix: proj.into(),
            viewport: rect,
            modes,
            orientation: if state.local_space { GizmoOrientation::Local } else { GizmoOrientation::Global },
            pivot_point: if state.pivot_center { TransformPivotPoint::MedianPoint } else { TransformPivotPoint::IndividualOrigins },
            snapping,
            snap_distance: state.snap_translate,
            snap_angle: state.snap_rotate_degrees.to_radians(),
            snap_scale: state.snap_scale,
            pixels_per_point: ctx.pixels_per_point(),
            ..*s.gizmo.config()
        };
        s.gizmo.update_config(config);

        let targets: Vec<GTransform> = selection
            .iter()
            .map(|&e| bevy_to_gizmo(&world.get::<GlobalTransform>(e).copied().unwrap_or_default().compute_transform()))
            .collect();
        let cursor = ui.input(|i| i.pointer.hover_pos()).unwrap_or_default();
        let alt = ui.input(|i| i.modifiers.alt);
        let result = s.gizmo.update(
            GizmoInteraction {
                cursor_pos: (cursor.x, cursor.y),
                hovered: pointer_in && !alt,
                drag_started: pointer_in && !alt && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary)),
                dragging: ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary)),
            },
            &targets,
        );
        gizmo_focused = s.gizmo.is_focused();
        if let Some((_, new_world)) = result {
            for (&e, g) in selection.iter().zip(&new_world) {
                let world_t = gizmo_to_bevy(g);
                let local = match world.get::<ChildOf>(e).map(|c| c.parent()) {
                    Some(p) => {
                        let pgt = world.get::<GlobalTransform>(p).copied().unwrap_or_default();
                        GlobalTransform::from(world_t).reparented_to(&pgt)
                    }
                    None => world_t,
                };
                if let Some(mut t) = world.get_mut::<Transform>(e) {
                    *t = local;
                }
                // Keep GlobalTransform in sync this frame so the gizmo doesn't lag.
                if let Some(mut gt) = world.get_mut::<GlobalTransform>(e) {
                    *gt = GlobalTransform::from(world_t);
                }
            }
            let label = match state.tool {
                GizmoTool::Rotate => "Rotate",
                GizmoTool::Scale => "Scale",
                _ => "Move",
            };
            world.resource_mut::<History>().request_commit(label);
        }
        let draw = s.gizmo.draw();
        if !draw.vertices.is_empty() {
            painter.add(egui::Mesh {
                indices: draw.indices,
                vertices: draw
                    .vertices
                    .into_iter()
                    .zip(draw.colors)
                    .map(|(pos, [r, g, b, a])| egui::epaint::Vertex {
                        pos: pos.into(),
                        uv: egui::Pos2::ZERO,
                        color: egui::Rgba::from_rgba_premultiplied(r, g, b, a).into(),
                    })
                    .collect(),
                ..Default::default()
            });
        }
    }
    world.resource_mut::<EditorState>().gizmo_active = gizmo_focused;

    // ---- drag to select (marquee) -----------------------------------------
    let alt = ui.input(|i| i.modifiers.alt);
    if state.view == ViewMode::Scene && response.drag_started_by(egui::PointerButton::Primary) && !gizmo_focused && !alt {
        s.marquee_start = ui.input(|i| i.pointer.press_origin());
    }
    if let Some(start) = s.marquee_start {
        let now = ui.input(|i| i.pointer.hover_pos()).unwrap_or(start);
        let sel_rect = egui::Rect::from_two_pos(start, now).intersect(rect);
        let accent = egui::Color32::from_rgb(90, 160, 255);
        painter.rect_filled(sel_rect, 0.0f32, accent.gamma_multiply(0.15));
        painter.rect_stroke(sel_rect, 0.0f32, egui::Stroke::new(1.0f32, accent), egui::StrokeKind::Inside);
        if !ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary)) {
            s.marquee_start = None;
            let additive = ui.input(|i| i.modifiers.ctrl || i.modifiers.shift);
            if sel_rect.width() > 4.0 && sel_rect.height() > 4.0 {
                let sel = Rect::new(sel_rect.min.x, sel_rect.min.y, sel_rect.max.x, sel_rect.max.y);
                let view = Rect::new(rect.min.x, rect.min.y, rect.max.x, rect.max.y);
                s.queue(move |w| crate::picking::select_in_rect(w, sel, view, additive));
            }
        }
    }

    // ---- click to select --------------------------------------------------
    if response.clicked_by(egui::PointerButton::Primary) && !gizmo_focused && !alt {
        let additive = ui.input(|i| i.modifiers.ctrl || i.modifiers.shift);
        let mut pick = world.resource_mut::<PickRequest>();
        pick.position = None;
        pick.requested = true;
        pick.additive = additive;
    }

    // ---- drop assets from the Assets panel --------------------------------
    if let Some(payload) = response.dnd_release_payload::<AssetPayload>() {
        let rel = payload.relative.clone();
        s.queue(move |w| crate::project_ops::spawn_asset_at_cursor(w, &rel));
    } else if response.dnd_hover_payload::<AssetPayload>().is_some() {
        painter.rect_stroke(rect.shrink(2.0), 0.0f32, egui::Stroke::new(2.0f32, egui::Color32::LIGHT_BLUE), egui::StrokeKind::Inside);
    }

    // Camera preview frame (the preview camera renders inside it).
    let preview = world
        .query::<(&Camera, &crate::camera_preview::CameraPreview)>()
        .iter(world)
        .find(|(c, _)| c.is_active)
        .and_then(|(_, p)| p.source);
    if let (Some(source), Some(r)) = (preview, crate::camera_preview::preview_rect(&state)) {
        let rect = egui::Rect::from_min_max(egui::pos2(r.min.x, r.min.y), egui::pos2(r.max.x, r.max.y));
        painter.rect_stroke(rect, 2.0f32, egui::Stroke::new(1.5f32, egui::Color32::from_gray(200)), egui::StrokeKind::Outside);
        let name = crate::ops::entity_label(world, source);
        painter.text(
            rect.left_top() + egui::vec2(6.0, 4.0),
            egui::Align2::LEFT_TOP,
            format!("🎥 {name}"),
            egui::FontId::proportional(12.0),
            egui::Color32::from_white_alpha(220),
        );
    }

    // Camera-control hint.
    painter.text(
        rect.right_bottom() - egui::vec2(8.0, 6.0),
        egui::Align2::RIGHT_BOTTOM,
        if state.scene_2d {
            "2D · RMB / MMB / Alt+LMB pan · wheel zoom · F frame"
        } else {
            "RMB look + WASD fly · Alt+LMB orbit · MMB pan · wheel zoom · F frame"
        },
        egui::FontId::proportional(11.0),
        egui::Color32::from_white_alpha(90),
    );
}
