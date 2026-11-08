//! How a rename in progress ends, in every panel (Unity): a mouse press
//! anywhere outside its field keeps the typed name, Escape cancels it. The
//! renames are the Assets panel's Rename row, the Hierarchy's inline field and
//! the Animator window's state field.
//!
//! The ending is an event: this frame's press (or Escape key). Each rename
//! field records where it was drawn in this UI pass; after the dock pass,
//! [`end_renames`] looks at the press once. A field that was not drawn this
//! pass (its panel behind another tab, its row scrolled away) has no place, so
//! any press ends it.

use bevy::prelude::*;
use bevy_egui::egui;

use super::EditorUiState;

/// How a rename ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameEnd {
    /// Keep the typed name (a press elsewhere, Enter, the Rename button).
    Keep,
    /// Leave the old name (Escape, Cancel).
    Cancel,
}

/// This frame's event that ends a rename whose field (or row) was drawn at
/// `drawn` (`None`: not drawn this pass): Escape cancels, a press outside it
/// keeps the name.
fn ending(input: &egui::InputState, drawn: Option<egui::Rect>) -> Option<RenameEnd> {
    if input.key_pressed(egui::Key::Escape) {
        return Some(RenameEnd::Cancel);
    }
    if !input.pointer.any_pressed() {
        return None;
    }
    // (A press released in the same frame has no origin left: where it happened.)
    let at = input.pointer.press_origin().or(input.pointer.interact_pos());
    let outside = match (drawn, at) {
        (Some(rect), Some(at)) => !rect.contains(at),
        // Not drawn this pass: the press can't be on it.
        _ => true,
    };
    outside.then_some(RenameEnd::Keep)
}

/// After the dock pass: end the renames this frame's press or Escape ends
/// (the fields handle Enter and their own focus loss while drawn).
pub(super) fn end_renames(ctx: &egui::Context, world: &mut World, s: &mut EditorUiState) {
    let assets_rect = s.assets.rename_rect.take();
    let hierarchy_rect = s.hierarchy.rename_rect.take();
    let animator_rect = world.get_resource::<super::animator_window::AnimatorWindow>().and_then(|w| w.rename_rect);
    if animator_rect.is_some()
        && let Some(mut w) = world.get_resource_mut::<super::animator_window::AnimatorWindow>()
    {
        w.rename_rect = None;
    }
    let assets_open = s.assets.rename_open();
    let hierarchy_open = s.hierarchy.renaming.is_some();
    let animator_open = super::animator_window::rename_open(world);
    if !(assets_open || hierarchy_open || animator_open) {
        return;
    }
    let mut escape = false;
    if assets_open && let Some(end) = ctx.input(|i| ending(i, assets_rect)) {
        escape |= end == RenameEnd::Cancel;
        super::assets::end_rename(ctx, s, end);
    }
    if hierarchy_open && let Some(end) = ctx.input(|i| ending(i, hierarchy_rect)) {
        escape |= end == RenameEnd::Cancel;
        super::hierarchy::end_rename(world, s, end);
    }
    if animator_open && let Some(end) = ctx.input(|i| ending(i, animator_rect)) {
        escape |= end == RenameEnd::Cancel;
        super::animator_window::end_rename(world, end);
    }
    // Escape ended a rename: it doesn't also clear the selection.
    if escape {
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(events: Vec<egui::Event>) -> egui::InputState {
        let raw = egui::RawInput { events, ..Default::default() };
        egui::InputState::default().begin_pass(raw, false, 1.0, egui::InputOptions::default())
    }

    fn press(at: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
        ]
    }

    #[test]
    fn a_press_outside_keeps_the_name_and_one_inside_does_nothing() {
        let field = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(100.0, 20.0));
        assert_eq!(ending(&input(press(egui::pos2(300.0, 300.0))), Some(field)), Some(RenameEnd::Keep));
        assert_eq!(ending(&input(press(egui::pos2(20.0, 15.0))), Some(field)), None);
        // A field that was not drawn: any press ends it.
        assert_eq!(ending(&input(press(egui::pos2(20.0, 15.0))), None), Some(RenameEnd::Keep));
        // Nothing happened: nothing ends.
        assert_eq!(ending(&input(Vec::new()), Some(field)), None);
    }

    #[test]
    fn escape_cancels() {
        let key = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(ending(&input(vec![key]), None), Some(RenameEnd::Cancel));
    }
}
