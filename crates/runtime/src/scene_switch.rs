//! Switching scenes while the game runs, like Unity's `SceneManager.LoadScene`
//! (scripts call `load_scene` / `reload_scene`). A request loads the file
//! through the asset server and, once it is ready, replaces every scene entity
//! at the start of a frame. The editor and the standalone player use the same
//! path; in the editor, Stop still returns to the scene that was being edited.

use std::collections::HashMap;

use bevy::asset::LoadState;
use bevy::ecs::entity::EntityHashMap;
use bevy::prelude::*;
use bevy::world_serialization::DynamicWorld;

use crate::scene::{clear_scene, load_scene_from_str, set_root_order, spawn_dynamic_world};
use crate::snapshot::Snapshot;

#[derive(Resource, Default)]
pub struct SceneSwitch {
    /// The running scene, relative to the assets folder ("" for an editor
    /// scene that was never saved).
    pub current: String,
    /// Scene text used instead of the file for a path: the editor puts its
    /// open scene here on Play, so `reload_scene()` restarts what is on screen,
    /// unsaved edits included.
    pub inline: HashMap<String, Snapshot>,
    pending: Option<Pending>,
}

struct Pending {
    path: String,
    handle: Option<Handle<DynamicWorld>>,
}

impl SceneSwitch {
    pub fn with_current(path: &str) -> Self {
        Self { current: normalize(path), ..default() }
    }

    /// Switch to `path` (relative to the assets folder) as soon as it is
    /// loaded. A later request replaces an earlier one that hasn't happened
    /// yet; asking again for the same scene (a script calling `load_scene`
    /// every frame) keeps the load in flight.
    pub fn request(&mut self, path: &str) {
        let path = normalize(path);
        if self.pending.as_ref().is_some_and(|p| p.path == path) {
            return;
        }
        self.pending = Some(Pending { path, handle: None });
    }

    /// The scene a request is waiting for.
    pub fn pending(&self) -> Option<&str> {
        self.pending.as_ref().map(|p| p.path.as_str())
    }

    /// Forget requests and editor scene text (on leaving Play).
    pub fn reset(&mut self) {
        self.pending = None;
        self.inline.clear();
    }
}

fn normalize(path: &str) -> String {
    let p = path.trim().replace('\\', "/");
    p.strip_prefix("assets/").map(str::to_string).unwrap_or(p)
}

/// Carry out a pending switch whose scene is ready (exclusive; runs in
/// `PreUpdate`, so the new scene's first frame is a whole frame).
pub fn apply_scene_switch(world: &mut World) {
    let Some(pending) = world.resource_mut::<SceneSwitch>().pending.take() else { return };
    let path = pending.path.clone();
    let inline = world.resource::<SceneSwitch>().inline.get(&path).cloned();
    let result = if let Some(snapshot) = inline {
        load_scene_from_str(world, &snapshot.text()).map(|e| e.len())
    } else {
        let handle = match pending.handle {
            Some(h) => h,
            None => world.resource::<AssetServer>().load::<DynamicWorld>(path.clone()),
        };
        match world.resource::<AssetServer>().load_state(&handle) {
            LoadState::Loaded => {}
            LoadState::Failed(e) => {
                error!("load_scene(\"{path}\"): {e}");
                return;
            }
            // Not there yet: try again next frame.
            _ => {
                world.resource_mut::<SceneSwitch>().pending = Some(Pending { path, handle: Some(handle) });
                return;
            }
        }
        world.resource_scope::<Assets<DynamicWorld>, _>(|world, assets| {
            let Some(scene) = assets.get(&handle) else { return Err(format!("{path} is not loaded")) };
            clear_scene(world);
            let pairs = spawn_dynamic_world(world, scene, &EntityHashMap::default())?;
            let entities: Vec<Entity> = pairs.into_iter().map(|(_, w)| w).collect();
            set_root_order(world, &entities);
            Ok(entities.len())
        })
    };
    match result {
        Ok(n) => {
            info!("loaded scene {path} ({n} entities)");
            world.resource_mut::<SceneSwitch>().current = path;
        }
        Err(e) => error!("load_scene(\"{path}\"): {e}"),
    }
}

pub fn reset_scene_switch(mut switch: ResMut<SceneSwitch>) {
    switch.reset();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_relative_to_assets_with_forward_slashes() {
        assert_eq!(normalize(" scenes\\level2.scn.ron "), "scenes/level2.scn.ron");
        assert_eq!(normalize("assets/scenes/a.scn.ron"), "scenes/a.scn.ron");
        let mut s = SceneSwitch::with_current("scenes/a.scn.ron");
        s.request("scenes/b.scn.ron");
        s.request("scenes/c.scn.ron");
        assert_eq!(s.pending(), Some("scenes/c.scn.ron"), "the last request wins");
        s.request("scenes\\c.scn.ron");
        assert_eq!(s.pending(), Some("scenes/c.scn.ron"), "asking again keeps the request");
        s.reset();
        assert_eq!(s.pending(), None);
        assert_eq!(s.current, "scenes/a.scn.ron");
    }
}
