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

use crate::project::GameSettings;
use crate::scene::{clear_scene, load_scene_from_str, set_root_order, spawn_dynamic_world};
use crate::snapshot::Snapshot;

/// Game code switches scenes through this resource (Unity's `SceneManager`):
///
/// ```ignore
/// fn on_game_over(keys: Res<ButtonInput<KeyCode>>, mut scenes: ResMut<SceneSwitch>) -> Result {
///     if keys.just_pressed(KeyCode::KeyR) { scenes.reload(); }
///     if keys.just_pressed(KeyCode::Enter) { scenes.load_index(1)?; }
///     Ok(())
/// }
/// ```
#[derive(Resource, Default)]
pub struct SceneSwitch {
    /// The running scene, relative to the assets folder ("" for an editor
    /// scene that was never saved).
    pub current: String,
    /// Scene text used instead of the file for a path: the editor puts its
    /// open scene here on Play, so `reload_scene()` restarts what is on screen,
    /// unsaved edits included.
    pub inline: HashMap<String, Snapshot>,
    /// File > Build Settings, by index (index 0 is the startup scene): a copy
    /// of [`GameSettings::scenes_in_build`] made whenever the settings change
    /// ([`follow_build_settings`]).
    scenes_in_build: Vec<String>,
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

    /// Start the running scene over (Unity's reload of the active scene;
    /// Rhai's `reload_scene()`): as it was when it was loaded, in the editor
    /// the scene as it was on screen when Play started.
    pub fn reload(&mut self) {
        let current = self.current.clone();
        self.request(&current);
    }

    /// Switch to the scene at `index` in File > Build Settings (0 is the
    /// startup scene), as Rhai's `load_scene(index)`. An index past the list
    /// is an error naming the scenes there are.
    pub fn load_index(&mut self, index: usize) -> Result<(), String> {
        let Some(path) = self.scenes_in_build.get(index).cloned() else {
            return Err(format!(
                "load_index({index}): File > Build Settings has {} scene(s): {}",
                self.scenes_in_build.len(),
                self.scenes_in_build.iter().enumerate().map(|(i, s)| format!("{i} {s}")).collect::<Vec<_>>().join(", ")
            ));
        };
        self.request(&path);
        Ok(())
    }

    /// The scenes of File > Build Settings by index (0 is the startup scene).
    pub fn scenes_in_build(&self) -> &[String] {
        &self.scenes_in_build
    }

    /// The running scene's index in File > Build Settings (Rhai's
    /// `scene_index()`), `None` when it isn't listed.
    pub fn current_index(&self) -> Option<usize> {
        self.scenes_in_build.iter().position(|s| *s == self.current)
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

/// The build list of [`SceneSwitch::load_index`] follows the project's
/// settings (when they are inserted or change).
pub fn follow_build_settings(settings: Res<GameSettings>, mut switch: ResMut<SceneSwitch>) {
    switch.scenes_in_build = settings.scenes_in_build.clone();
}

/// [`follow_build_settings`] (part of `RuntimePlugin`): in `First`, so
/// game code sees the list of the frame the settings changed in.
pub fn build(app: &mut App) {
    app.add_systems(First, follow_build_settings.run_if(resource_exists_and_changed::<GameSettings>));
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

    #[test]
    fn reload_asks_for_the_running_scene() {
        let mut s = SceneSwitch::with_current("scenes/a.scn.ron");
        s.reload();
        assert_eq!(s.pending(), Some("scenes/a.scn.ron"));
        // An editor scene that was never saved: its Play-time text ("" path).
        let mut unsaved = SceneSwitch::default();
        unsaved.reload();
        assert_eq!(unsaved.pending(), Some(""));
    }

    /// `load_index` takes File > Build Settings' order, which follows the
    /// project's settings whenever they change.
    #[test]
    fn load_index_follows_build_settings() {
        let mut world = World::new();
        world.insert_resource(SceneSwitch::with_current("scenes/level.scn.ron"));
        fn settings(scenes: &[&str]) -> GameSettings {
            GameSettings { scenes_in_build: scenes.iter().map(|s| s.to_string()).collect(), ..default() }
        }
        world.insert_resource(settings(&["scenes/menu.scn.ron", "scenes/level.scn.ron"]));
        let mut frame = Schedule::default();
        frame.add_systems(follow_build_settings.run_if(resource_exists_and_changed::<GameSettings>));
        frame.run(&mut world);

        let mut s = world.resource_mut::<SceneSwitch>();
        assert_eq!(s.scenes_in_build(), ["scenes/menu.scn.ron", "scenes/level.scn.ron"]);
        assert_eq!(s.current_index(), Some(1));
        s.load_index(0).unwrap();
        assert_eq!(s.pending(), Some("scenes/menu.scn.ron"));
        let err = s.load_index(2).unwrap_err();
        assert!(err.contains("2 scene(s)") && err.contains("0 scenes/menu.scn.ron"), "{err}");
        assert_eq!(s.pending(), Some("scenes/menu.scn.ron"), "a wrong index changes nothing");

        // The settings change (a scene added in Build Settings).
        world.insert_resource(settings(&["scenes/menu.scn.ron", "scenes/level.scn.ron", "scenes/boss.scn.ron"]));
        frame.run(&mut world);
        let mut s = world.resource_mut::<SceneSwitch>();
        s.load_index(2).unwrap();
        assert_eq!(s.pending(), Some("scenes/boss.scn.ron"));
    }
}
