//! Prefab Mode (Unity's): a prefab file opened by itself, in isolation.
//!
//! Where edits go is one explicit state, [`EditContext`]: the scene, or a
//! stack of prefabs opened in Prefab Mode (a nested prefab opened from inside
//! one pushes another level; the Hierarchy's breadcrumb shows the stack).
//! Entering and leaving are requests ([`open`], [`close`]), never guessed
//! from what is loaded.
//!
//! Entering puts what was open away ([`put_away`]): its text (the undo
//! snapshot, unsaved edits included) is kept and its objects become empty,
//! hidden entities that keep their ids; the prefab file is then loaded like
//! any scene (`runtime::scene::load_scene_file`), with its own undo history.
//! Saving writes it with the scene save (`project_ops::save_scene`, the open
//! file being the prefab). Leaving clears the prefab's objects and writes
//! the kept text back onto the same entities ([`bring_back`]): unsaved
//! changes, selection, entity ids, the camera and the undo history are as
//! they were, and every instance spawns again from the (saved) prefab file
//! with its own overrides. What a ported game's code built
//! (`game_code::GameSpawned`) is left as it is.
//!
//! Auto Save (on by default, as in Unity) writes the prefab after every
//! committed edit ([`after_commit`], called by `history`). With it off,
//! leaving with unsaved changes asks Save / Don't Save / Cancel (the UI) or
//! needs `save: true|false` (`editor.prefab_close`). Play leaves Prefab Mode
//! first (saving when Auto Save is on; with unsaved changes and Auto Save
//! off, Play is refused with a message), as do opening and making scenes.

use std::path::PathBuf;

use bevy::ecs::entity::{EntityHashMap, EntityHashSet};
use bevy::prelude::*;
use editor_runtime::{EditorOnly, SimulationState};
use serde_json::{Value, json};

use crate::camera::EditorCamera;
use crate::history::{self, History};
use crate::remote::{p_bool, p_str};
use crate::scene_watch::SceneWatch;
use crate::state::{EditorState, Selection, set_status};

/// Where edits go.
#[derive(Default)]
pub enum EditContext {
    /// The open scene.
    #[default]
    Scene,
    /// Prefabs opened in Prefab Mode; the last one is shown and edited, each
    /// keeps what was open before it (the scene, or the prefab it was opened from).
    Prefab { stack: Vec<OpenPrefab> },
}

impl EditContext {
    /// Open another prefab on top (Scene -> Prefab, or one level deeper).
    fn push(&mut self, open: OpenPrefab) {
        match self {
            EditContext::Scene => *self = EditContext::Prefab { stack: vec![open] },
            EditContext::Prefab { stack } => stack.push(open),
        }
    }

    /// Leave the shown prefab (the last level goes back to Scene).
    fn pop(&mut self) -> Option<OpenPrefab> {
        let EditContext::Prefab { stack } = self else { return None };
        let top = stack.pop();
        if stack.is_empty() {
            *self = EditContext::Scene;
        }
        top
    }

    pub fn stack(&self) -> &[OpenPrefab] {
        match self {
            EditContext::Scene => &[],
            EditContext::Prefab { stack } => stack.as_slice(),
        }
    }
}

/// One prefab open in Prefab Mode.
pub struct OpenPrefab {
    /// The file, relative to assets/ ("prefabs/Lamp.scn.ron").
    pub rel: String,
    pub path: PathBuf,
    /// What was open before it, as it was.
    outer: Stash,
}

impl OpenPrefab {
    /// The file's name without `.scn.ron` ("Lamp").
    pub fn name(&self) -> String {
        crate::prefab_variants::stem(&self.rel)
    }
}

/// Prefab Mode's state.
#[derive(Resource)]
pub struct PrefabStage {
    pub context: EditContext,
    /// Unity's Auto Save: every committed edit writes the prefab file.
    pub auto_save: bool,
    /// The light Prefab Mode adds (the scene's lights are put away with it).
    light: Option<Entity>,
}

impl Default for PrefabStage {
    fn default() -> Self {
        Self { context: EditContext::Scene, auto_save: true, light: None }
    }
}

/// A scene object put away while a prefab is open: an empty entity that
/// keeps its id until the scene comes back.
#[derive(Component)]
pub struct PutAwayForPrefabMode;

/// The scene (or outer prefab) put away: its text and its objects.
#[derive(Default)]
pub struct PutAway {
    /// Scene text with the objects' ids (the undo snapshot's).
    pub text: String,
    /// The emptied objects.
    pub entities: Vec<Entity>,
}

/// Everything that belongs to what was open before a prefab.
#[derive(Default)]
struct Stash {
    away: PutAway,
    history: History,
    selection: Selection,
    camera: Option<EditorCamera>,
    scene_path: Option<PathBuf>,
    scene_2d: bool,
    watch: Option<SceneWatch>,
}

pub fn build(app: &mut App) {
    app.init_resource::<PrefabStage>()
        .init_resource::<crate::ui::prefab_stage::PrefabDialogs>()
        .add_observer(drop_spawns_into_put_away);
}

// ---- queries -------------------------------------------------------------------

/// A prefab is open in Prefab Mode.
pub fn is_open(world: &World) -> bool {
    world.get_resource::<PrefabStage>().is_some_and(|s| !s.context.stack().is_empty())
}

/// The prefab shown in Prefab Mode (relative to assets/).
pub fn current(world: &World) -> Option<String> {
    world.get_resource::<PrefabStage>()?.context.stack().last().map(|p| p.rel.clone())
}

/// The scene's file, also while a prefab is open (for the session).
pub fn scene_path(world: &World) -> Option<PathBuf> {
    match world.get_resource::<PrefabStage>().and_then(|s| s.context.stack().first()) {
        Some(first) => first.outer.scene_path.clone(),
        None => world.resource::<EditorState>().scene_path.clone(),
    }
}

/// The breadcrumb: the scene's name, then each open prefab's.
pub fn breadcrumb(world: &World) -> Vec<String> {
    let Some(stage) = world.get_resource::<PrefabStage>() else { return Vec::new() };
    let stack = stage.context.stack();
    let Some(first) = stack.first() else { return Vec::new() };
    let scene = first
        .outer
        .scene_path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().trim_end_matches(".scn.ron").to_string())
        .unwrap_or_else(|| "Untitled".into());
    std::iter::once(scene).chain(stack.iter().map(OpenPrefab::name)).collect()
}

/// The shown prefab has changes not written to its file.
pub fn is_dirty(world: &World) -> bool {
    is_open(world) && world.resource::<History>().is_dirty()
}

/// Some open prefab level has unsaved changes (the shown one or one it was
/// opened from; the scene's own changes don't count).
fn any_level_dirty(world: &World) -> bool {
    let Some(stage) = world.get_resource::<PrefabStage>() else { return false };
    // stack[i].outer is level i - 1 (stack[0].outer is the scene).
    is_dirty(world) || stage.context.stack().iter().skip(1).any(|p| p.outer.history.is_dirty())
}

// ---- putting the scene away and back ----------------------------------------

/// Put the scene's objects away, keeping `text` (the scene as text, with the
/// objects' ids): what they hold that isn't scene data (prefab and model
/// contents, generated children) is despawned, and each object becomes an
/// empty, hidden entity (it keeps its id). What a ported game's code built
/// stays as it is.
pub fn put_away(world: &mut World, text: String) -> PutAway {
    let scene = editor_runtime::scene::collect_scene_entities(world);
    let in_scene: EntityHashSet = scene.iter().copied().collect();
    let entities: Vec<Entity> =
        scene.into_iter().filter(|e| world.get::<editor_runtime::game_code::GameSpawned>(*e).is_none()).collect();
    let mut generated: Vec<Entity> = Vec::new();
    for &e in &entities {
        if let Some(children) = world.get::<Children>(e) {
            generated.extend(children.iter().filter(|c| !in_scene.contains(c)));
        }
    }
    // Detach the objects from each other first: despawning what they hold
    // must not take an object added under an instance's part with it.
    for &e in &entities {
        if world.get::<ChildOf>(e).is_some() {
            world.entity_mut(e).remove::<ChildOf>();
        }
    }
    for g in generated {
        if let Ok(ec) = world.get_entity_mut(g) {
            ec.despawn();
        }
    }
    for &e in &entities {
        if let Ok(mut ec) = world.get_entity_mut(e) {
            ec.clear();
            ec.insert((EditorOnly, PutAwayForPrefabMode));
        }
    }
    PutAway { text, entities }
}

/// The shown objects go (as when another scene opens) and the put-away
/// scene comes back onto its own entities. Returns text ids -> entities
/// (the same ids, unless an object had to be made again).
pub fn bring_back(world: &mut World, away: PutAway) -> Result<EntityHashMap<Entity>, String> {
    editor_runtime::scene::clear_scene(world);
    for &e in &away.entities {
        if let Ok(mut ec) = world.get_entity_mut(e) {
            ec.remove::<(EditorOnly, PutAwayForPrefabMode)>();
        }
    }
    let scene = parse(world, &away.text)?;
    let mut map: EntityHashMap<Entity> =
        scene.entities.iter().map(|de| de.entity).filter(|e| world.get_entity(*e).is_ok()).map(|e| (e, e)).collect();
    let registry = world.resource::<AppTypeRegistry>().clone();
    scene
        .write_to_world_with(world, &mut map, &registry.read())
        .map_err(|e| format!("could not put the scene back: {e}"))?;
    let ordered: Vec<Entity> = scene.entities.iter().filter_map(|de| map.get(&de.entity).copied()).collect();
    editor_runtime::scene::rebuild_children(world, &ordered);
    editor_runtime::scene::set_root_order(world, &ordered);
    Ok(map)
}

/// Scene text -> `DynamicWorld` (asset paths load through the asset server
/// when there is one; unit tests have none and no assets).
fn parse(world: &World, text: &str) -> Result<bevy::world_serialization::DynamicWorld, String> {
    if world.contains_resource::<AssetServer>() {
        return editor_runtime::scene::parse_scene(world, text);
    }
    struct NoLoads;
    impl bevy::asset::LoadFromPath for NoLoads {
        fn load_from_path_erased(&mut self, _: std::any::TypeId, path: bevy::asset::AssetPath<'static>) -> bevy::asset::UntypedHandle {
            panic!("no asset server to load {path}")
        }
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    editor_runtime::scene_format::read_world(text, &registry, &mut NoLoads).map(|(scene, _)| scene)
}

/// Scene view tools that hold an object (terrain brush, spline, mesh or
/// collider editing) let go of it: it is about to be put away or cleared.
fn drop_scene_tools(world: &mut World) {
    if let Some(mut ui) = world.get_resource_mut::<crate::ui::EditorUiState>() {
        ui.scene_tool = crate::ui::scene_tools::SceneTool::None;
        ui.shape_edit = None;
        ui.shape_drag = None;
    }
}

/// Put away everything that belongs to what is open now.
fn stash(world: &mut World) -> Result<Stash, String> {
    drop_scene_tools(world);
    let snapshot = history::snapshot(world)?;
    let away = put_away(world, snapshot.text());
    let history = world.remove_resource::<History>().unwrap_or_default();
    world.insert_resource(History::default());
    let selection = std::mem::take(&mut *world.resource_mut::<Selection>());
    let camera = world.query::<&EditorCamera>().iter(world).next().cloned();
    let (scene_path, scene_2d) = {
        let st = world.resource::<EditorState>();
        (st.scene_path.clone(), st.scene_2d)
    };
    let watch = world.remove_resource::<SceneWatch>();
    Ok(Stash { away, history, selection, camera, scene_path, scene_2d, watch })
}

/// Bring back what [`stash`] put away.
fn unstash(world: &mut World, stash: Stash) -> Result<(), String> {
    drop_scene_tools(world);
    let result = bring_back(world, stash.away);
    world.insert_resource(stash.history);
    let mut selection = stash.selection;
    selection.retain_alive(world);
    world.insert_resource(selection);
    if let Some(saved) = stash.camera {
        for mut cam in world.query::<&mut EditorCamera>().iter_mut(world) {
            *cam = saved.clone();
            cam.drag = None;
            cam.turn_to = None;
        }
    }
    {
        let mut st = world.resource_mut::<EditorState>();
        st.scene_path = stash.scene_path;
        st.scene_2d = stash.scene_2d;
    }
    match stash.watch {
        Some(w) => world.insert_resource(w),
        None => {
            world.remove_resource::<SceneWatch>();
        }
    }
    crate::project_ops::cancel_pending_frame(world);
    result.map(|_| ())
}

/// A spawn that was still on its way into an object when it was put away (a
/// model still loading): the spawner's instance goes again at once.
fn drop_spawns_into_put_away(
    ev: On<bevy::world_serialization::WorldInstanceReady>,
    put_away: Query<(), With<PutAwayForPrefabMode>>,
    mut spawner: ResMut<bevy::world_serialization::WorldInstanceSpawner>,
) {
    if put_away.contains(ev.entity) {
        spawner.despawn_instance(ev.instance_id);
    }
}

// ---- entering and leaving -----------------------------------------------------

/// Open `rel` (a prefab file relative to assets/) in Prefab Mode; from
/// inside Prefab Mode it opens one level deeper (a nested prefab).
pub fn open(world: &mut World, rel: &str) -> Result<(), String> {
    if !world.resource::<EditorState>().mode.is_standalone() {
        return Err("Prefab Mode needs a project (the standalone editor)".into());
    }
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("stop Play mode before opening a prefab".into());
    }
    let rel = crate::prefab_variants::checked_rel(rel)?;
    let path = crate::project_ops::assets_dir(world)?.join(&rel);
    if !path.is_file() {
        return Err(format!("{rel} does not exist"));
    }
    {
        let stack = world.resource::<PrefabStage>().context.stack();
        if stack.last().is_some_and(|p| p.rel == rel) {
            return Ok(());
        }
        if stack.iter().any(|p| p.rel == rel) {
            return Err(format!("{rel} is already open further back in the breadcrumb; go back to it"));
        }
    }
    // An edit in progress becomes an undo step of what is open now.
    history::commit(world, "edit");
    let outer = stash(world)?;
    if let Err(e) = editor_runtime::scene::load_scene_file(world, &path) {
        unstash(world, outer)?;
        return Err(e);
    }
    world.resource_mut::<EditorState>().scene_path = Some(path.clone());
    crate::scene_watch::note_written(world, &path);
    history::reset(world);
    crate::project_ops::frame_scene(world);
    let name = crate::prefab_variants::stem(&rel);
    let (depth, needs_light) = {
        let mut stage = world.resource_mut::<PrefabStage>();
        stage.context.push(OpenPrefab { rel: rel.clone(), path, outer });
        (stage.context.stack().len(), stage.light.is_none())
    };
    if needs_light {
        let light = world
            .spawn((
                Name::new("Prefab Mode Light"),
                EditorOnly,
                DirectionalLight::default(),
                Transform::from_xyz(4.0, 8.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
            ))
            .id();
        world.resource_mut::<PrefabStage>().light = Some(light);
    }
    let nested = if depth > 1 { " (nested)" } else { "" };
    set_status(world, format!("Prefab Mode: {name}{nested}. Leave with the Hierarchy's back arrow"));
    Ok(())
}

/// What to do with the shown prefab's unsaved changes when leaving it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsaved {
    Save,
    Discard,
}

/// Leave the shown prefab (one breadcrumb level back). Returns where the
/// editor is now (the scene's or the outer prefab's name).
pub fn close(world: &mut World, unsaved: Unsaved) -> Result<String, String> {
    if !is_open(world) {
        return Err("no prefab is open (Prefab Mode is off)".into());
    }
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("stop Play mode first".into());
    }
    history::commit(world, "edit");
    if unsaved == Unsaved::Save && world.resource::<History>().is_dirty() {
        crate::project_ops::save_scene(world)?;
    }
    let top = world.resource_mut::<PrefabStage>().context.pop().ok_or("no prefab is open")?;
    let left = top.name();
    let result = unstash(world, top.outer);
    if !is_open(world) {
        let light = world.resource_mut::<PrefabStage>().light.take();
        if let Some(light) = light
            && let Ok(ec) = world.get_entity_mut(light)
        {
            ec.despawn();
        }
    }
    result?;
    let now = current(world)
        .map(|r| crate::prefab_variants::stem(&r))
        .unwrap_or_else(|| world.resource::<EditorState>().scene_name().trim_end_matches(".scn.ron").to_string());
    set_status(world, format!("Left {left}; back in {now}"));
    Ok(now)
}

/// Leave every open prefab (the editor shows the scene again).
pub fn close_all(world: &mut World, unsaved: Unsaved) -> Result<(), String> {
    while is_open(world) {
        close(world, unsaved)?;
    }
    Ok(())
}

/// Write the shown prefab to its file.
pub fn save(world: &mut World) -> Result<String, String> {
    let rel = current(world).ok_or("no prefab is open (Prefab Mode is off)")?;
    history::commit(world, "edit");
    crate::project_ops::save_scene(world)?;
    Ok(rel)
}

/// Before something that needs the scene (Play, opening or making a scene):
/// leave Prefab Mode, saving with Auto Save; with unsaved changes and Auto
/// Save off, refuse (the UI asks first, see `ui::prefab_stage`).
pub fn leave_before(world: &mut World, what: &str) -> Result<(), String> {
    if !is_open(world) {
        return Ok(());
    }
    if world.resource::<PrefabStage>().auto_save {
        return close_all(world, Unsaved::Save);
    }
    if any_level_dirty(world) {
        return Err(format!(
            "Prefab Mode has unsaved changes: save them (editor.prefab_save, Save in the Scene view) or close the prefab (editor.prefab_close) before {what}"
        ));
    }
    close_all(world, Unsaved::Discard)
}

/// `history` committed an edit (or undid / redid one): with Auto Save, the
/// shown prefab's file follows.
pub fn after_commit(world: &mut World) {
    if !is_open(world) || !world.resource::<PrefabStage>().auto_save {
        return;
    }
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return;
    }
    if let Err(e) = crate::project_ops::save_scene(world) {
        set_status(world, format!("Auto Save of the prefab failed: {e}"));
    }
}

/// Turn Auto Save on or off; switching it on saves what is unsaved.
pub fn set_auto_save(world: &mut World, on: bool) -> Result<(), String> {
    world.resource_mut::<PrefabStage>().auto_save = on;
    if on && is_dirty(world) {
        save(world)?;
    }
    Ok(())
}

// ---- API -------------------------------------------------------------------------

/// What `editor.prefab_stage` reports.
pub fn stage_json(world: &World) -> Value {
    let Some(stage) = world.get_resource::<PrefabStage>() else { return json!({ "context": "scene" }) };
    let stack: Vec<Value> = stage.context.stack().iter().map(|p| json!({ "path": p.rel, "name": p.name() })).collect();
    let context = if stack.is_empty() { "scene" } else { "prefab" };
    json!({
        "context": context,
        "prefab": current(world),
        "stack": stack,
        "breadcrumb": breadcrumb(world),
        "dirty": is_dirty(world),
        "auto_save": stage.auto_save,
        "scene": scene_path(world).and_then(|p| crate::project_ops::assets_relative(world, &p)),
    })
}

/// `editor.prefab_open {path}`
pub fn m_prefab_open(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = p_str(&params, "path").ok_or("missing 'path' (a prefab file relative to assets/, e.g. prefabs/Lamp.scn.ron)")?;
    open(world, &rel)?;
    Ok(stage_json(world))
}

/// `editor.prefab_close {save?, all?}`
pub fn m_prefab_close(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let all = p_bool(&params, "all").unwrap_or(false);
    let unsaved = match p_bool(&params, "save") {
        Some(true) => Unsaved::Save,
        Some(false) => Unsaved::Discard,
        None if world.get_resource::<PrefabStage>().is_some_and(|s| s.auto_save) => Unsaved::Save,
        None if (all && any_level_dirty(world)) || is_dirty(world) => {
            return Err("the prefab has unsaved changes (Auto Save is off): pass save=true to keep them or save=false to drop them".into());
        }
        None => Unsaved::Discard,
    };
    if all {
        close_all(world, unsaved)?;
    } else {
        close(world, unsaved)?;
    }
    Ok(stage_json(world))
}

/// `editor.prefab_stage {auto_save?}`
pub fn m_prefab_stage(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    if let Some(on) = p_bool(&params, "auto_save") {
        set_auto_save(world, on)?;
    }
    Ok(stage_json(world))
}

/// `editor.prefab_save`
pub fn m_prefab_save(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    let rel = save(world)?;
    let mut out = stage_json(world);
    out["saved"] = json!(rel);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_runtime::scene::{SceneComponentInfo, SceneComponentRegistry};

    /// A world that saves Name and Transform (no assets, no editor).
    fn scene_world() -> World {
        let mut world = World::new();
        let registry = AppTypeRegistry::default();
        {
            let mut r = registry.write();
            r.register::<Name>();
            r.register::<Transform>();
            r.register::<ChildOf>();
            r.register::<editor_runtime::scene_format::MissingComponents>();
        }
        world.insert_resource(registry);
        let mut scene = SceneComponentRegistry::default();
        for (type_id, type_path) in [
            (std::any::TypeId::of::<Name>(), <Name as bevy::reflect::TypePath>::type_path()),
            (std::any::TypeId::of::<Transform>(), <Transform as bevy::reflect::TypePath>::type_path()),
            (std::any::TypeId::of::<ChildOf>(), <ChildOf as bevy::reflect::TypePath>::type_path()),
        ] {
            scene.entries.push(SceneComponentInfo {
                type_id,
                type_path: type_path.to_string(),
                name: type_path.rsplit("::").next().unwrap_or(type_path).to_string(),
                category: "Test".into(),
                addable: true,
            });
        }
        world.insert_resource(scene);
        world
    }

    fn names(world: &mut World) -> Vec<String> {
        let all = editor_runtime::scene::collect_scene_entities(world);
        all.iter().filter_map(|e| world.get::<Name>(*e).map(|n| n.as_str().to_string())).collect()
    }

    #[test]
    fn a_prefab_visit_keeps_the_scene_and_its_unsaved_changes() {
        let mut world = scene_world();
        let cube = world.spawn((Name::new("Cube"), Transform::from_xyz(1.0, 0.0, 0.0))).id();
        let child = world.spawn((Name::new("Child"), Transform::default(), ChildOf(cube))).id();
        let ground = world.spawn((Name::new("Ground"), Transform::default())).id();
        // An unsaved change: only in the world, never written to a file.
        world.entity_mut(cube).insert(Transform::from_xyz(5.0, 0.0, 0.0));
        let text = editor_runtime::scene::save_scene_to_string(&mut world).unwrap();

        // Enter: the scene is put away, its ids stay taken.
        let away = put_away(&mut world, text);
        assert_eq!(away.entities.len(), 3);
        assert!(names(&mut world).is_empty(), "nothing of the scene shows");
        assert!(world.get_entity(cube).is_ok() && world.get::<Name>(cube).is_none(), "an empty entity keeps the id");

        // The prefab's objects, edited (as if loaded from its file).
        let lamp = world.spawn((Name::new("Lamp"), Transform::default())).id();
        world.spawn((Name::new("Bulb"), Transform::default(), ChildOf(lamp)));
        world.entity_mut(lamp).insert(Transform::from_xyz(0.0, 2.0, 0.0));
        assert_eq!(names(&mut world), vec!["Lamp".to_string(), "Bulb".to_string()]);

        // Leave: the prefab's objects go, the scene is back as it was.
        let map = bring_back(&mut world, away).unwrap();
        assert!(map.iter().all(|(a, b)| a == b), "same ids");
        assert_eq!(names(&mut world), vec!["Cube".to_string(), "Child".to_string(), "Ground".to_string()]);
        assert_eq!(world.get::<Transform>(cube).unwrap().translation, Vec3::new(5.0, 0.0, 0.0), "the unsaved change is kept");
        assert_eq!(world.get::<ChildOf>(child).map(|c| c.parent()), Some(cube));
        assert!(world.get::<Children>(cube).is_some_and(|c| c.contains(&child)));
        assert!(world.get::<EditorOnly>(ground).is_none() && world.get::<PutAwayForPrefabMode>(ground).is_none());
        assert!(world.get_entity(lamp).is_err(), "the prefab's objects are gone");
    }

    #[test]
    fn a_ported_games_objects_are_not_put_away() {
        let mut world = scene_world();
        let built = world.spawn((Name::new("Player"), Transform::default(), editor_runtime::game_code::GameSpawned)).id();
        world.spawn((Name::new("Cube"), Transform::default()));
        let text = editor_runtime::scene::save_scene_to_string(&mut world).unwrap();
        let away = put_away(&mut world, text);
        assert_eq!(away.entities.len(), 1);
        assert_eq!(world.get::<Name>(built).map(|n| n.as_str()), Some("Player"));
        bring_back(&mut world, away).unwrap();
        assert_eq!(world.get::<Name>(built).map(|n| n.as_str()), Some("Player"));
        assert_eq!(names(&mut world).len(), 2);
    }

    fn open_prefab(rel: &str) -> OpenPrefab {
        OpenPrefab { rel: rel.into(), path: PathBuf::from(rel), outer: Stash::default() }
    }

    #[test]
    fn the_context_is_scene_or_a_stack_of_prefabs() {
        let mut c = EditContext::Scene;
        assert!(c.pop().is_none(), "nothing to leave in the scene");
        c.push(open_prefab("prefabs/Lamp.scn.ron"));
        c.push(open_prefab("prefabs/Bulb.scn.ron"));
        assert_eq!(c.stack().iter().map(OpenPrefab::name).collect::<Vec<_>>(), vec!["Lamp".to_string(), "Bulb".to_string()]);
        assert_eq!(c.pop().map(|p| p.rel), Some("prefabs/Bulb.scn.ron".to_string()));
        assert!(matches!(c, EditContext::Prefab { .. }));
        assert_eq!(c.pop().map(|p| p.rel), Some("prefabs/Lamp.scn.ron".to_string()));
        assert!(matches!(c, EditContext::Scene), "the last level goes back to the scene");
    }
}
