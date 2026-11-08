//! Where the editor's egui blocks the game's pointer picking.
//!
//! bevy_egui's own capture (`EguiContextSettings::capture_pointer_input`,
//! turned off for the editor's context) blocks `bevy_picking` wherever egui
//! "wants the pointer", and that includes a press held on the Scene / Game
//! view's own widget. A real click in the Game view hovers, presses, holds a
//! few frames and releases: the press made egui "use" the pointer, its
//! blocking hit landed on top of the game, and the release never reached the
//! game's button. Buttons, toggles and dropdowns in a playing game didn't
//! react to the mouse (owner's test 4; the API's two-frame synthetic clicks
//! slipped through, which is why tests missed it).
//!
//! This is the same capture with one rule more: while the game runs
//! (Playing or Paused) the Game view's picture belongs to the game, unless an
//! egui popup, menu or window lies on top of it there.

use bevy::picking::backend::{HitData, PointerHits};
use bevy::picking::pointer::{PointerId, PointerLocation};
use bevy::prelude::*;
use bevy::camera::NormalizedRenderTarget;
use bevy_egui::input::WindowToEguiContextMap;
use bevy_egui::{egui, EguiContext, EguiPickingOrder, PrimaryEguiContext};
use editor_runtime::SimulationState;

use crate::state::{EditorState, ViewMode};

/// Whether the game, not the editor, gets the pointer at `pos` (egui points,
/// as `game_rect`, the Game view's picture). `on_top` is the order of the
/// topmost egui layer there (None: no layer).
pub fn game_owns_pointer(game_runs: bool, game_rect: Option<Rect>, pos: Option<Vec2>, on_top: Option<egui::Order>) -> bool {
    let Some(pos) = pos else { return false };
    game_runs && game_rect.is_some_and(|r| r.contains(pos)) && on_top.is_none_or(|order| order == egui::Order::Background)
}

/// PostUpdate (instead of bevy_egui's `capture_pointer_input_system` for the
/// editor's context): report a blocking hit for egui where it wants the
/// pointer, except where the playing game owns it.
pub fn capture_editor_pointer(
    pointers: Query<(&PointerId, &PointerLocation)>,
    mut contexts: Query<(Entity, &mut EguiContext, &Camera), With<PrimaryEguiContext>>,
    state: Res<EditorState>,
    sim: Option<Res<State<SimulationState>>>,
    windows: Res<WindowToEguiContextMap>,
    order: Res<EguiPickingOrder>,
    mut output: MessageWriter<PointerHits>,
) {
    let Ok((entity, mut context, camera)) = contexts.single_mut() else { return };
    let ctx = context.get_mut();
    if !ctx.egui_wants_pointer_input() {
        return;
    }
    let game_runs = state.mode.is_standalone()
        && state.view == ViewMode::Game
        && sim.is_some_and(|s| *s.get() != SimulationState::Editing);
    // egui's own pointer: the same mouse events, already in points.
    let pos = ctx.input(|i| i.pointer.latest_pos());
    let on_top = pos.and_then(|p| ctx.layer_id_at(p)).map(|layer| layer.order);
    let game_owns = game_owns_pointer(game_runs, state.game_rect, pos.map(|p| Vec2::new(p.x, p.y)), on_top);
    // The editor's window (an attached game's own window is not).
    let window = windows.context_to_window.get(&entity).copied();
    for (pointer, location) in &pointers {
        let Some(location) = location.location.as_ref() else { continue };
        let NormalizedRenderTarget::Window(target) = location.target else { continue };
        if window != Some(target.entity()) {
            continue;
        }
        if *pointer == PointerId::Mouse && game_owns {
            continue;
        }
        output.write(PointerHits::new(*pointer, vec![(entity, HitData::new(entity, 0.0, None, None))], camera.order as f32 + **order));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_playing_game_owns_its_view_unless_a_popup_is_on_top() {
        let view = Some(Rect::new(100.0, 100.0, 500.0, 400.0));
        let inside = Some(Vec2::new(200.0, 200.0));
        assert!(game_owns_pointer(true, view, inside, Some(egui::Order::Background)));
        assert!(game_owns_pointer(true, view, inside, None));
        // A menu or a floating window over the game: the editor's.
        assert!(!game_owns_pointer(true, view, inside, Some(egui::Order::Foreground)));
        assert!(!game_owns_pointer(true, view, inside, Some(egui::Order::Middle)));
        // Outside the picture (toolbar, other panels), or not playing: the editor's.
        assert!(!game_owns_pointer(true, view, Some(Vec2::new(50.0, 50.0)), Some(egui::Order::Background)));
        assert!(!game_owns_pointer(false, view, inside, Some(egui::Order::Background)));
        assert!(!game_owns_pointer(true, None, inside, None));
        assert!(!game_owns_pointer(true, view, None, None));
    }
}
