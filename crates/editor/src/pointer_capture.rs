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
//!
//! **The game's pixels in pointer events.** Bevy's picking measures pointers
//! in the editor window's pixels, while the game's UI is laid out for the
//! game's window scaled into the Game view: a game's `Pointer<Drag>`
//! distances (Bevy's slider widget adds them up) moved slower or faster
//! than the pointer. While the game runs in the Game view, [`map_game_pointers`]
//! puts the pointers into the game's window (logical pixels from the view's
//! corner at the game's scale, what `Window::cursor_position` tells game
//! code) after the picking backends hit-tested them in the real window and
//! before Bevy turns them into `Pointer` events; [`restore_game_pointers`]
//! puts the pointer positions back afterwards. Drag `distance` / `delta`,
//! `Move` deltas and every event's `pointer_location` come out in the game's
//! pixels, as in a built game.

use bevy::ecs::message::MessageMutator;
use bevy::picking::backend::{HitData, PointerHits};
use bevy::picking::pointer::{Location, PointerAction, PointerId, PointerInput, PointerLocation};
use bevy::prelude::*;
use bevy::camera::NormalizedRenderTarget;
use bevy::window::PrimaryWindow;
use bevy_egui::input::WindowToEguiContextMap;
use bevy_egui::{egui, EguiContext, EguiPickingOrder, PrimaryEguiContext};
use editor_runtime::SimulationState;
use editor_runtime::game_code::GameWindowOrigin;

use crate::state::{EditorState, ViewMode};

/// From the editor window's pointer positions to the game's window in the
/// Game view (see the module docs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GamePointerMap {
    /// The editor's window (pointers elsewhere stay as they are).
    pub window: Entity,
    /// The editor window's physical pixels per logical pixel.
    pub editor_scale: f32,
    /// The Game view's corner, physical pixels.
    pub origin: Vec2,
    /// Physical pixels per pixel of the game's window.
    pub game_scale: f32,
}

impl GamePointerMap {
    pub fn position(&self, p: Vec2) -> Vec2 {
        (p * self.editor_scale - self.origin) / self.game_scale
    }

    pub fn delta(&self, d: Vec2) -> Vec2 {
        d * self.editor_scale / self.game_scale
    }

    fn applies(&self, location: &Location) -> bool {
        matches!(&location.target, NormalizedRenderTarget::Window(w) if w.entity() == self.window)
    }

    /// A pointer input of the editor's window in the game's pixels.
    pub fn map_input(&self, input: &mut PointerInput) {
        if !self.applies(&input.location) {
            return;
        }
        input.location.position = self.position(input.location.position);
        if let PointerAction::Move { delta } = &mut input.action {
            *delta = self.delta(*delta);
        }
    }
}

/// The pointer positions [`map_game_pointers`] changed, put back by
/// [`restore_game_pointers`].
#[derive(Resource, Default)]
pub struct MappedPointers(Vec<(Entity, Location)>);

/// PreUpdate, after the picking backends, before Bevy's pointer events: the
/// pointers in the game's pixels while the game runs in the Game view (see
/// the module docs). The frame's pointer input is always read (the mutator
/// keeps its place) and mapped only then.
#[allow(clippy::too_many_arguments)]
pub fn map_game_pointers(
    state: Res<EditorState>,
    sim: Option<Res<State<SimulationState>>>,
    editor_window: Res<crate::EditorWindow>,
    primary: Query<Entity, With<PrimaryWindow>>,
    resolution: Option<Res<editor_runtime::project::GameResolution>>,
    windows: Query<&Window>,
    mut inputs: MessageMutator<PointerInput>,
    mut pointers: Query<(Entity, &mut PointerLocation)>,
    mut mapped: ResMut<MappedPointers>,
    mut origin: ResMut<GameWindowOrigin>,
) {
    let game_runs = state.view == ViewMode::Game && sim.is_some_and(|s| *s.get() != SimulationState::Editing);
    let map = game_runs
        .then(|| {
            crate::game_screen::game_view(&state, &editor_window, &primary, resolution.as_deref(), |e| {
                windows.get(e).ok().and_then(|w| crate::camera::game_viewport(&state, w))
            })
        })
        .flatten()
        .and_then(|(window, view, game_scale)| {
            let editor_scale = windows.get(window).ok()?.scale_factor();
            Some(GamePointerMap { window, editor_scale, origin: view.physical_position.as_vec2(), game_scale })
        });
    for input in inputs.read() {
        if let Some(map) = &map {
            map.map_input(input);
        }
    }
    let Some(map) = map else { return };
    origin.set_if_neq(GameWindowOrigin(map.origin));
    for (entity, mut pointer) in &mut pointers {
        let pointer = pointer.bypass_change_detection();
        if let Some(location) = pointer.location.as_mut()
            && map.applies(location)
        {
            mapped.0.push((entity, location.clone()));
            location.position = map.position(location.position);
        }
    }
}

/// After Bevy's pointer events: the pointers back in the editor window's
/// pixels for the next frame's hit tests.
pub fn restore_game_pointers(mut mapped: ResMut<MappedPointers>, mut pointers: Query<&mut PointerLocation>) {
    for (entity, location) in mapped.0.drain(..) {
        if let Ok(mut pointer) = pointers.get_mut(entity) {
            pointer.bypass_change_detection().location = Some(location);
        }
    }
}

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

    /// A 1280x720 game in a 527 px high view at (300, 97) of a 1.5x window:
    /// a drag across the view's full height is 720 of the game's pixels.
    #[test]
    fn pointers_come_out_in_the_games_pixels() {
        let window = Entity::from_raw_u32(7).unwrap();
        let map = GamePointerMap { window, editor_scale: 1.5, origin: Vec2::new(300.0, 97.0), game_scale: 527.0 / 720.0 };
        let corner = Vec2::new(300.0, 97.0) / 1.5;
        assert!(map.position(corner).length() < 1e-3, "the view's corner is the game's (0, 0)");
        let bottom = corner + Vec2::new(0.0, 527.0 / 1.5);
        assert!((map.position(bottom) - Vec2::new(0.0, 720.0)).length() < 1e-2);
        assert!((map.delta(Vec2::new(0.0, 527.0 / 1.5)) - Vec2::new(0.0, 720.0)).length() < 1e-2);

        let target = NormalizedRenderTarget::Window(bevy::window::WindowRef::Entity(window).normalize(None).unwrap());
        let mut moved = PointerInput::new(
            PointerId::Mouse,
            Location { target, position: bottom },
            PointerAction::Move { delta: Vec2::new(0.0, 527.0 / 1.5) },
        );
        map.map_input(&mut moved);
        assert!((moved.location.position - Vec2::new(0.0, 720.0)).length() < 1e-2);
        let PointerAction::Move { delta } = moved.action else { panic!() };
        assert!((delta - Vec2::new(0.0, 720.0)).length() < 1e-2);

        // Another window's pointer (an attached game's) stays as it is.
        let other = Entity::from_raw_u32(8).unwrap();
        let elsewhere = NormalizedRenderTarget::Window(bevy::window::WindowRef::Entity(other).normalize(None).unwrap());
        let mut press = PointerInput::new(
            PointerId::Mouse,
            Location { target: elsewhere, position: Vec2::new(5.0, 5.0) },
            PointerAction::Press(bevy::picking::pointer::PointerButton::Primary),
        );
        map.map_input(&mut press);
        assert_eq!(press.location.position, Vec2::new(5.0, 5.0));
    }
}
