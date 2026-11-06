//! The Scene tab: the 3D view, the transform gizmo, click-to-select and asset drops.

use bevy::math::{DMat4, DQuat, DVec3};
use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::{EditorOnly, GameCamera, SimulationState};
use transform_gizmo_egui::{GizmoConfig, GizmoInteraction, GizmoMode, GizmoOrientation, math::Transform as GTransform};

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

pub fn scene_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let full = ui.max_rect();
    let rect = full;
    let ctx = ui.ctx().clone();
    let pointer_in = ctx.rect_contains_pointer(ui.layer_id(), rect);

    {
        let mut st = world.resource_mut::<EditorState>();
        st.viewport_rect = Some(Rect::new(rect.min.x, rect.min.y, rect.max.x, rect.max.y));
        st.viewport_hovered = pointer_in;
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
    if !label.is_empty() {
        painter.text(
            rect.left_top() + egui::vec2(10.0, 8.0),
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
    if state.view == ViewMode::Game && state.mode.is_standalone() {
        let has_cam = world
            .query::<&GameCamera>()
            .iter(world)
            .any(|c| c.primary);
        if !has_cam {
            painter.text(
                rect.center(),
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
        let modes = match state.tool {
            GizmoTool::Translate => GizmoMode::all_translate(),
            GizmoTool::Rotate => GizmoMode::all_rotate(),
            GizmoTool::Scale => GizmoMode::all_scale(),
            GizmoTool::Select => GizmoMode::all_translate(),
        };
        let ctrl = ui.input(|i| i.modifiers.ctrl);
        let snapping = state.snapping != ctrl;
        let config = GizmoConfig {
            view_matrix: view.into(),
            projection_matrix: proj.into(),
            viewport: rect,
            modes,
            orientation: if state.local_space { GizmoOrientation::Local } else { GizmoOrientation::Global },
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
        "RMB look + WASD fly · Alt+LMB orbit · MMB pan · wheel zoom · F frame",
        egui::FontId::proportional(11.0),
        egui::Color32::from_white_alpha(90),
    );
}
