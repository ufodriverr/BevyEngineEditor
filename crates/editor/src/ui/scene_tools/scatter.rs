//! The Scatter brush in the Scene view: paint prefabs, models and primitives
//! onto surfaces with random scale / rotation, erase with Shift, re-randomize
//! with Ctrl (Unity's Prefab Brush / Polybrush scatter / terrain trees).
//!
//! The circle follows the surface under the cursor (its rim is ray cast onto
//! the ground like the dab's points). A left drag places a dab whenever the
//! brush has moved a third of its radius; the whole drag is one undo step.
//! Window > Scatter Brush holds the palette and the settings
//! ([`window`]); `editor.scatter*` drive the same code ([`api`]).

use std::collections::HashSet;

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::SimulationState;

use super::SceneView;
use crate::history::History;
use crate::ui::EditorUiState;

pub mod api;
pub mod brush;
pub mod math;
pub mod window;

use brush::{BrushOutline, ScatterBrush, Stroke, StrokeMode, Surfaces};

const PAINT: egui::Color32 = egui::Color32::from_rgb(110, 210, 130);
const ERASE: egui::Color32 = egui::Color32::from_rgb(235, 95, 85);
const RANDOMIZE: egui::Color32 = egui::Color32::from_rgb(240, 200, 80);

/// The Scene view's input while this tool is on; true when it used the pointer.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView) -> bool {
    let _ = s;
    // (Inserts the brush's state on first use.)
    let _ = brush::brush(world);
    world.resource_scope::<ScatterBrush, _>(|world, mut b| input(ui, world, view, &mut b))
}

fn input(ui: &mut egui::Ui, world: &mut World, view: &SceneView, b: &mut ScatterBrush) -> bool {
    let (down, pressed, mods) = ui.input(|i| {
        (i.pointer.button_down(egui::PointerButton::Primary), i.pointer.button_pressed(egui::PointerButton::Primary), i.modifiers)
    });
    // The stroke ends when the button is up (let go here, or while the tool was off).
    if !down && let Some(stroke) = b.stroke.take() {
        b.last_result = Some(summary(&stroke));
    }
    let painter = ui.painter_at(view.rect);
    let editing = crate::playmode::sim_state(world) == SimulationState::Editing
        && world.resource::<crate::state::EditorState>().mode.is_standalone();
    if !editing {
        if view.pointer_in {
            hint(&painter, view, "Scatter brush: stop Play to paint", ERASE);
        }
        return false;
    }
    // Alt + drag orbits the camera.
    if mods.alt && b.stroke.is_none() {
        return false;
    }
    let Some(ray) = view.pointer_ray.filter(|_| view.pointer_in) else { return b.stroke.is_some() };
    let mode = b.stroke.as_ref().map_or_else(
        || {
            if mods.shift {
                StrokeMode::Erase
            } else if mods.command {
                StrokeMode::Randomize
            } else {
                StrokeMode::Paint
            }
        },
        |st| st.mode,
    );
    let camera = view.camera_transform.translation();
    let skip: HashSet<Entity> = b.stroke.as_ref().map(|st| st.ctx.created.clone()).unwrap_or_default();

    // The surface under the cursor and the brush's rim on it (cast again
    // only when the pointer ray changed or something cleared the outline).
    if b.outline.as_ref().is_none_or(|o| o.ray != ray) {
        b.outline = None;
        let surfaces = match &b.stroke {
            Some(st) => Ok(st.ctx.surfaces.clone()),
            None => Surfaces::resolve(world, &b.settings.surface),
        };
        match surfaces {
            Ok(surfaces) => {
                let hit = brush::cast(world, vec![ray], &skip, !b.settings.on_scattered, &surfaces).into_iter().next().flatten();
                if let Some(hit) = hit {
                    let rim = brush::outline(world, &b.settings, &hit, camera, &skip, &surfaces);
                    b.outline = Some(BrushOutline { ray, hit, rim });
                }
            }
            Err(e) => hint(&painter, view, &e, ERASE),
        }
    }
    let Some(hit) = b.outline.as_ref().map(|o| o.hit) else {
        if b.settings.palette.is_empty() {
            hint(&painter, view, "Scatter brush: add prefabs, models or primitives in Window > Scatter Brush", PAINT);
        }
        return true;
    };

    // Press: start a stroke (the brush's objects are read into a grid once).
    if pressed && b.stroke.is_none() {
        b.strokes += 1;
        let seed = b.settings.seed.wrapping_add(b.strokes);
        match brush::new_context(world, &b.settings, seed, mode == StrokeMode::Paint) {
            Ok(ctx) => b.stroke = Some(Stroke { mode, ctx, last_dab: None, touched: HashSet::new(), changed: 0 }),
            Err(e) => {
                crate::state::set_status(world, e.clone());
                b.last_result = Some(e);
            }
        }
    }
    // Drag: a dab whenever the brush moved on a third of its radius.
    let step = (b.settings.radius / 3.0).max(0.05);
    let settings = b.settings.clone();
    if down
        && let Some(stroke) = b.stroke.as_mut()
        && stroke.last_dab.is_none_or(|at| at.distance(hit.point) >= step)
    {
        stroke.last_dab = Some(hit.point);
        let (plane_normal, rule) = brush::dab_geometry(settings.projection, &hit, settings.radius, camera);
        let changed = match stroke.mode {
            StrokeMode::Paint => {
                let amount = brush::Amount::Density(settings.density);
                brush::paint_dab(world, &settings, &mut stroke.ctx, hit.point, plane_normal, rule, amount, false).len()
            }
            StrokeMode::Erase => {
                brush::erase_at(world, &mut stroke.ctx, hit.point, settings.radius, settings.erase, None).len()
            }
            StrokeMode::Randomize => {
                brush::rerandomize_at(world, &settings, &mut stroke.ctx, hit.point, plane_normal, &mut stroke.touched)
            }
        };
        if changed > 0 {
            stroke.changed += changed;
            // One undo step for the stroke: History commits once the button is up.
            world.resource_mut::<History>().request_commit(stroke.mode.undo_label());
            b.outline = None;
        }
    }

    draw(&painter, view, b, mode);
    true
}

/// "Placed 14 objects (3 too close)".
fn summary(stroke: &Stroke) -> String {
    let r = stroke.ctx.rejected;
    match stroke.mode {
        StrokeMode::Paint => {
            let mut why = Vec::new();
            if r.too_close > 0 {
                why.push(format!("{} too close", r.too_close));
            }
            if r.too_steep > 0 {
                why.push(format!("{} too steep", r.too_steep));
            }
            if r.no_surface > 0 {
                why.push(format!("{} off the surface", r.no_surface));
            }
            let why = if why.is_empty() { String::new() } else { format!(" (skipped: {})", why.join(", ")) };
            format!("Placed {} objects{why}", stroke.changed)
        }
        StrokeMode::Erase => format!("Erased {} objects", stroke.changed),
        StrokeMode::Randomize => format!("Re-randomized {} objects", stroke.changed),
    }
}

/// Where a world point shows in the Scene view (None behind the camera).
fn to_screen(view: &SceneView, p: Vec3) -> Option<egui::Pos2> {
    let clip_from_world = view.camera.clip_from_view() * view.camera_transform.to_matrix().inverse();
    let c = clip_from_world * p.extend(1.0);
    if c.w <= 1e-6 {
        return None;
    }
    let n = c.truncate() / c.w;
    Some(egui::pos2(view.rect.min.x + (n.x + 1.0) * 0.5 * view.rect.width(), view.rect.min.y + (1.0 - n.y) * 0.5 * view.rect.height()))
}

fn draw(painter: &egui::Painter, view: &SceneView, b: &ScatterBrush, mode: StrokeMode) {
    let Some(outline) = &b.outline else { return };
    let color = match mode {
        StrokeMode::Paint => PAINT,
        StrokeMode::Erase => ERASE,
        StrokeMode::Randomize => RANDOMIZE,
    };
    let rim: Vec<egui::Pos2> = outline.rim.iter().filter_map(|p| to_screen(view, *p)).collect();
    if rim.len() == outline.rim.len() && rim.len() > 2 {
        painter.add(egui::Shape::closed_line(rim.clone(), egui::Stroke::new(3.0f32, egui::Color32::from_black_alpha(120))));
        painter.add(egui::Shape::closed_line(rim, egui::Stroke::new(1.5f32, color)));
    }
    let hit = outline.hit;
    if let (Some(c), Some(tip)) = (to_screen(view, hit.point), to_screen(view, hit.point + hit.normal * (b.settings.radius * 0.3))) {
        painter.line_segment([c, tip], egui::Stroke::new(1.5f32, color));
        painter.circle_filled(c, 2.5, color);
        let label = match mode {
            StrokeMode::Paint if b.settings.palette.iter().all(|p| !p.enabled) => "Palette is empty (Window > Scatter Brush)",
            StrokeMode::Paint => "Paint  (Shift: erase, Ctrl: re-randomize, Esc: done)",
            StrokeMode::Erase => "Erase",
            StrokeMode::Randomize => "Re-randomize",
        };
        painter.text(c + egui::vec2(12.0, 12.0), egui::Align2::LEFT_TOP, label, egui::FontId::proportional(12.0), color);
    }
}

fn hint(painter: &egui::Painter, view: &SceneView, text: &str, color: egui::Color32) {
    painter.text(
        view.rect.center_bottom() - egui::vec2(0.0, 24.0),
        egui::Align2::CENTER_BOTTOM,
        text,
        egui::FontId::proportional(13.0),
        color,
    );
}
