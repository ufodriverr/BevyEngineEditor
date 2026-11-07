//! Entries that runtime crates add to the editor's Create menu (GameObject
//! menu, Hierarchy's ➕ and right-click) and to `editor.spawn`: the editor
//! offers what the game's plugins provide (GameObject ▸ UI comes from the UI
//! crate), without depending on them.

use bevy::prelude::*;

/// Spawn a ready-made object. `context` is the object the user had selected
/// or right-clicked (the entry decides whether to put the new one under
/// it). Returns the new root; the editor names it uniquely, selects it and
/// records the undo step.
pub type SpawnFn = fn(&mut World, Option<Entity>) -> Entity;

#[derive(Clone, Copy, Debug)]
pub struct CreateMenuItem {
    /// The submenu, e.g. "UI".
    pub menu: &'static str,
    /// The entry, e.g. "Button".
    pub label: &'static str,
    /// The `kind` for `editor.spawn`, e.g. "ui_button".
    pub kind: &'static str,
    pub spawn: SpawnFn,
}

/// All entries, in the order they were added.
#[derive(Resource, Default, Clone, Debug)]
pub struct CreateMenuItems(pub Vec<CreateMenuItem>);

impl CreateMenuItems {
    pub fn by_kind(&self, kind: &str) -> Option<CreateMenuItem> {
        let kind = kind.trim().to_ascii_lowercase().replace([' ', '-', '/'], "_");
        self.0.iter().find(|i| i.kind == kind).copied()
    }
}

pub trait CreateMenuAppExt {
    fn add_create_menu_item(&mut self, item: CreateMenuItem) -> &mut Self;
}

impl CreateMenuAppExt for App {
    fn add_create_menu_item(&mut self, item: CreateMenuItem) -> &mut Self {
        self.world_mut().get_resource_or_insert_with(CreateMenuItems::default).0.push(item);
        self
    }
}
