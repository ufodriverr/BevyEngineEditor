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
            let mut visualize = super::ui_edit::UiEditSettings::visualize(world);
            if ui
                .toggle_value(&mut visualize, "Visualize")
                .on_hover_text(
                    "Show where keys and a gamepad move the focus between UI controls: an arrow for each of Up, Down, \
                     Left and Right (Unity's Navigation: Visualize)",
                )
                .changed()
            {
                super::ui_edit::UiEditSettings::set_visualize(world, visualize);
            }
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
            ui.toggle_value(&mut st.scene_ui, "🔲 UI").on_hover_text(
                "Show the game's UI over the Scene view while editing, in the Game view's frame: click a UI object to select it, \
                 drag to move it, its handles resize it. Turn it off to work on the 3D scene under it.",
            );
            // Unity's Scene view effects: the sky behind the scene (its light stays).
            let mut sky = crate::lighting_ops::scene_view_skybox(world);
            if ui
                .toggle_value(&mut sky, "Skybox")
                .on_hover_text("Draw the scene's sky behind the Scene view (Window > Rendering > Lighting sets it up)")
                .changed()
            {
                crate::lighting_ops::set_scene_view_skybox(world, sky);
            }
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

/// Where [`orientation_gizmo`] goes in the 3D view `rect` (top right).
fn orientation_rect(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(rect.right() - 94.0, rect.top() + 6.0), egui::vec2(88.0, 104.0))
}

/// The orientation gizmo's centre square: its click radius, in points.
const CENTER_R: f32 = 10.0;

/// What the orientation gizmo asks the camera for.
enum ViewPick {
    Side(Vec3),
    Free,
    ToggleOrtho,
}

/// Unity's Scene gizmo (top right of the Scene view): the world axes as the
/// camera sees them. Click an arm: look at the pivot from that side (Right,
/// Top, Front…); click the centre or the label: Persp / Iso; Shift+click
/// the centre: back to a free perspective view; right-click: the views.
fn orientation_gizmo(ui: &mut egui::Ui, world: &mut World, at: egui::Rect) {
    use crate::camera::{EditorCamera, side_angles};
    let Some((rotation, ortho, turning)) =
        world.query::<&EditorCamera>().iter(world).next().map(|c| (c.rotation(), c.ortho, c.turn_to.is_some()))
    else {
        return;
    };
    // Unity's axis colours; the negative arms are grey.
    let (red, green, blue) =
        (egui::Color32::from_rgb(219, 62, 29), egui::Color32::from_rgb(154, 214, 60), egui::Color32::from_rgb(58, 122, 237));
    let grey = egui::Color32::from_gray(165);
    let arms: [(Vec3, egui::Color32, &str, &str); 6] = [
        (Vec3::X, red, "x", "Right"),
        (Vec3::NEG_X, grey, "", "Left"),
        (Vec3::Y, green, "y", "Top"),
        (Vec3::NEG_Y, grey, "", "Bottom"),
        (Vec3::Z, blue, "z", "Front"),
        (Vec3::NEG_Z, grey, "", "Back"),
    ];
    let center = egui::pos2(at.center().x, at.top() + 42.0);
    let radius = 30.0;
    let to_view = rotation.inverse();
    // Each arm's tip on screen and how near the viewer it points (+ = toward).
    let mut tips: Vec<(usize, egui::Pos2, f32)> = arms
        .iter()
        .enumerate()
        .map(|(i, (dir, ..))| {
            let v = to_view * *dir;
            let tip = center + egui::vec2(v.x, -v.y) * radius;
            // An arm pointing (almost) at the viewer sits on the centre: it
            // goes under the centre square, which takes the clicks there.
            let depth = if tip.distance(center) <= CENTER_R { -1.0 } else { v.z };
            (i, tip, depth)
        })
        .collect();
    tips.sort_by(|a, b| a.2.total_cmp(&b.2));
    let resp = ui.interact(at, ui.id().with("orientation_gizmo"), egui::Sense::click());
    let pointer = resp.hover_pos();
    // The front-most arm under the pointer.
    let hovered = pointer.and_then(|p| {
        tips.iter()
            .rev()
            .filter(|(_, tip, _)| tip.distance(center) > CENTER_R)
            .find(|(i, tip, _)| tip.distance(p) <= if arms[*i].2.is_empty() { 7.0 } else { 9.0 })
            .map(|(i, ..)| *i)
    });
    let label_rect = egui::Rect::from_center_size(egui::pos2(center.x, at.bottom() - 11.0), egui::vec2(at.width(), 18.0));
    let over_center = hovered.is_none() && pointer.is_some_and(|p| p.distance(center) <= CENTER_R || label_rect.contains(p));

    let painter = ui.painter_at(at.expand(2.0));
    painter.circle_filled(center, radius + 13.0, ui.visuals().panel_fill.gamma_multiply(0.6));
    let draw_center = |painter: &egui::Painter| {
        let fill = egui::Color32::from_gray(if over_center { 245 } else { 205 });
        painter.rect_filled(egui::Rect::from_center_size(center, egui::vec2(11.0, 11.0)), 2.0, fill);
    };
    let mut center_drawn = false;
    for (i, tip, depth) in &tips {
        // The centre sits between the arms pointing away and those toward the viewer.
        if !center_drawn && *depth >= 0.0 {
            draw_center(&painter);
            center_drawn = true;
        }
        let (_, color, letter, _) = arms[*i];
        let color = if hovered == Some(*i) { color.lerp_to_gamma(egui::Color32::WHITE, 0.45) } else { color };
        if letter.is_empty() {
            painter.circle(*tip, 5.5, color.gamma_multiply(0.85), egui::Stroke::new(1.0f32, egui::Color32::from_gray(90)));
        } else {
            painter.line_segment([center, *tip], egui::Stroke::new(3.0f32, color));
            painter.circle_filled(*tip, 7.5, color);
            let out = center + (*tip - center) * 1.45;
            painter.text(out, egui::Align2::CENTER_CENTER, letter, egui::FontId::proportional(12.0), color);
        }
    }
    if !center_drawn {
        draw_center(&painter);
    }
    // The label: the side it looks from (when straight along an axis) and the projection.
    let forward = rotation * Vec3::NEG_Z;
    let side = arms.iter().find(|(dir, ..)| forward.dot(-*dir) > 0.9999).map(|(.., name)| *name);
    let projection = if ortho { "Iso" } else { "Persp" };
    let text = match side {
        Some(name) => format!("◀ {name} · {projection}"),
        None => format!("◀ {projection}"),
    };
    let text_color = if over_center { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
    painter.rect_filled(label_rect.shrink2(egui::vec2(2.0, 1.0)), 4.0, ui.visuals().panel_fill.gamma_multiply(0.6));
    painter.text(label_rect.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(12.0), text_color);

    let mut pick = None;
    if resp.clicked() {
        if let Some(i) = hovered {
            pick = Some(ViewPick::Side(arms[i].0));
        } else if over_center {
            pick = Some(if ui.input(|i| i.modifiers.shift) { ViewPick::Free } else { ViewPick::ToggleOrtho });
        }
    }
    let tip = match hovered {
        Some(i) => format!("{} view: look from {}", arms[i].3, ["+X", "-X", "+Y", "-Y", "+Z", "-Z"][i]),
        None if over_center => "Click: perspective / iso · Shift+click: free perspective view".to_string(),
        None => "Right-click: the views".to_string(),
    };
    resp.clone().on_hover_text(tip);
    resp.context_menu(|ui| {
        if ui.button("Free").on_hover_text("Perspective, from above and to the side").clicked() {
            pick = Some(ViewPick::Free);
            ui.close();
        }
        for i in [2, 3, 1, 0, 4, 5] {
            if ui.button(arms[i].3).clicked() {
                pick = Some(ViewPick::Side(arms[i].0));
                ui.close();
            }
        }
        ui.separator();
        if ui.button(if ortho { "Perspective" } else { "Isometric" }).clicked() {
            pick = Some(ViewPick::ToggleOrtho);
            ui.close();
        }
    });
    let picked = pick.is_some();
    if let Some(pick) = pick {
        let mut q = world.query::<&mut EditorCamera>();
        if let Some(mut cam) = q.iter_mut(world).next() {
            match pick {
                ViewPick::Side(dir) => cam.turn_to = Some(side_angles(dir)),
                ViewPick::Free => {
                    cam.turn_to = Some(side_angles(Vec3::new(8.0, 6.0, 10.0)));
                    cam.ortho = false;
                }
                ViewPick::ToggleOrtho => cam.ortho = !cam.ortho,
            }
        }
    }
    if turning || picked {
        ui.ctx().request_repaint();
    }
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
    // Prefab Mode: its bar (which prefab, Save, Auto Save) under the Scene bar.
    let (prefab_bar, rect) = super::prefab_stage::split_header(world, rect, scene_view);
    let ctx = ui.ctx().clone();
    let two_d = world.resource::<EditorState>().scene_2d;
    let over_tools = scene_view
        && ctx
            .pointer_hover_pos()
            .is_some_and(|p| {
                tools_overlay_rect(rect).contains(p)
                    || (!two_d && orientation_rect(rect).contains(p))
                    || crate::particle_preview::overlay_rect(world, rect).is_some_and(|r| r.contains(p))
            });
    let pointer_in = ctx.rect_contains_pointer(ui.layer_id(), rect) && !over_tools;

    {
        let mut st = world.resource_mut::<EditorState>();
        st.viewport_rect = Some(Rect::new(rect.min.x, rect.min.y, rect.max.x, rect.max.y));
        st.viewport_hovered = pointer_in;
        st.game_rect = None;
        st.game_hovered = false;
    }
    // The game's UI over the Scene view, in the Game view's frame, while
    // editing with the Scene bar's UI toggle on.
    {
        let editing = *world.resource::<State<SimulationState>>().get() == SimulationState::Editing;
        let st = world.resource::<EditorState>();
        let frame = (scene_view && st.scene_ui && st.mode.is_standalone() && editing)
            .then(|| st.game_aspect.fit(Rect::new(rect.min.x, rect.min.y, rect.max.x, rect.max.y), st.pixels_per_point).0);
        world.resource_mut::<EditorState>().scene_ui_frame = frame;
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
    if let Some(bar) = prefab_bar {
        super::prefab_stage::scene_header(ui, world, s, bar);
    }
    if let Some(bar) = scene_bar {
        scene_view_bar(ui, world, bar, label);
        tools_overlay(ui, world, tools_overlay_rect(rect));
        if !two_d {
            orientation_gizmo(ui, world, orientation_rect(rect));
        }
        // The selected particle effect's Play / Restart / Stop (Unity's Particle Effect overlay).
        crate::particle_preview::scene_overlay(ui, world, rect);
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
                "No primary GameCamera in the scene.\nGameObject › Camera adds one.",
                egui::FontId::proportional(16.0),
                egui::Color32::from_white_alpha(180),
            );
        }
        // While editing: select, move and resize UI objects on the picture.
        if sim == SimulationState::Editing {
            super::ui_edit::game_view_ui_edit(ui, world, game, &mut s.ui_drag, false);
        } else {
            s.ui_drag = None;
        }
        // Visualize: the navigation arrows, editing or playing.
        super::ui_edit::draw_navigation(ui, world, game);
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
        // UI objects (Bevy UI nodes) live on the screen, not in 3D; a
        // world-space canvas is in 3D.
        .filter(|e| {
            world.get::<Transform>(*e).is_some()
                && world.get::<EditorOnly>(*e).is_none()
                && (world.get::<bevy::ui::Node>(*e).is_none()
                    || world.get::<editor_runtime::ui_rect::WorldSpaceCanvas>(*e).is_some())
        })
        .collect();
    let cam = world
        .query_filtered::<(&Camera, &GlobalTransform), With<EditorCamera>>()
        .iter(world)
        .next()
        .map(|(c, t)| (c.clone(), *t));
    // Edit Collider's dots (they replace the transform gizmo on their object).
    let editing_shape = s.shape_edit.is_some_and(|se| selection.contains(&se.entity));
    if editing_shape
        && let Some((camera, cam_t)) = cam.as_ref()
        && camera.is_active
    {
        gizmo_focused = super::shape_handles::scene_handles(ui, world, s, rect, camera, cam_t, pointer_in);
    }
    // A Scene-view tool (terrain / scatter brush, spline or mesh editing) owns the mouse.
    let tool_on = s.scene_tool != super::scene_tools::SceneTool::None;
    if tool_on
        && let Some((camera, cam_t)) = cam.as_ref()
        && camera.is_active
    {
        gizmo_focused |= super::scene_tools::scene_input(ui, world, s, rect, camera, cam_t, pointer_in);
    }
    if state.tool != GizmoTool::Select
        && !editing_shape
        && !tool_on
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

    // ---- the game's UI over the Scene view ---------------------------------
    // Its objects are picked, moved and resized as in the Game view; a press
    // elsewhere goes to the 3D scene (pass-through).
    if let Some(frame) = world.resource::<EditorState>().scene_ui_frame {
        let frame = egui::Rect::from_min_max(egui::pos2(frame.min.x, frame.min.y), egui::pos2(frame.max.x, frame.max.y));
        ui.painter_at(rect).rect_stroke(frame, 0.0f32, egui::Stroke::new(1.0f32, egui::Color32::from_white_alpha(90)), egui::StrokeKind::Outside);
        super::ui_edit::game_view_ui_edit(ui, world, frame, &mut s.ui_drag, true);
        super::ui_edit::draw_navigation(ui, world, frame);
    }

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
    // Shift: add to / take from the selection. Ctrl: pick what has no mesh
    // to click (triggers and other colliders, particle emitters).
    if response.clicked_by(egui::PointerButton::Primary) && !gizmo_focused && !alt {
        let (additive, volumes) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
        let mut pick = world.resource_mut::<PickRequest>();
        pick.position = None;
        pick.requested = true;
        pick.additive = additive;
        pick.volumes = volumes;
    }

    // ---- drop assets from the Assets panel --------------------------------
    // A Rust script: the components its file defines go onto the object under the cursor.
    if egui::DragAndDrop::has_payload_of_type::<super::assets::ScriptPayload>(&ctx) {
        if let Some(payload) = response.dnd_release_payload::<super::assets::ScriptPayload>() {
            let file = payload.file.clone();
            s.queue(move |w| match crate::picking::pick_under_cursor(w) {
                Some(target) => crate::script_files::add_script_components(w, target, &file),
                None => crate::state::set_status(w, "Drop the script onto an object"),
            });
        } else if response.dnd_hover_payload::<super::assets::ScriptPayload>().is_some() {
            painter.rect_stroke(rect.shrink(2.0), 0.0f32, egui::Stroke::new(2.0f32, egui::Color32::LIGHT_BLUE), egui::StrokeKind::Inside);
        }
    } else if let Some(payload) = response.dnd_release_payload::<AssetPayload>() {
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

    // Camera-control hint (a Scene tool shows its own keys instead).
    if s.scene_tool == super::scene_tools::SceneTool::None {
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
}
