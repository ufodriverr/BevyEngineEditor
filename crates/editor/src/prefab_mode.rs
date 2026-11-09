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
//!
//! **In Context** (Unity's Prefab Mode opened from an instance,
//! [`open_in_context`]): instead of being emptied, what was open stays drawn
//! around the prefab ([`keep_as_context`]): its objects (and what they hold)
//! become editor-only ([`PrefabContextObject`]: not saved, not listed in the
//! Hierarchy, not pickable) under one holder placed so the prefab shows at
//! the instance's place, and the instance itself is hidden. The bar's
//! Context setting ([`ContextMode`]: Normal, Gray, Hidden) changes how it is
//! drawn. Leaving empties those objects exactly as [`put_away`] does and
//! [`bring_back`] restores them from the kept text, as in isolation.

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

    /// Opened In Context: what was open before stays drawn around it.
    pub fn in_context(&self) -> bool {
        self.outer.context.is_some()
    }
}

/// How the scene around a prefab opened In Context is drawn (Unity's
/// Prefab Mode bar "Context" setting).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContextMode {
    /// As it is.
    #[default]
    Normal,
    /// Its meshes in one plain gray material.
    Gray,
    /// Not drawn (as in isolation).
    Hidden,
}

impl ContextMode {
    pub const ALL: [ContextMode; 3] = [ContextMode::Normal, ContextMode::Gray, ContextMode::Hidden];

    pub fn name(self) -> &'static str {
        match self {
            ContextMode::Normal => "normal",
            ContextMode::Gray => "gray",
            ContextMode::Hidden => "hidden",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ContextMode::Normal => "Normal",
            ContextMode::Gray => "Gray",
            ContextMode::Hidden => "Hidden",
        }
    }

    pub fn from_name(name: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| format!("unknown context mode '{name}' (normal, gray, hidden)"))
    }
}

/// Prefab Mode's state.
#[derive(Resource)]
pub struct PrefabStage {
    pub context: EditContext,
    /// Unity's Auto Save: every committed edit writes the prefab file.
    pub auto_save: bool,
    /// How the scene around a prefab open In Context is drawn.
    pub context_mode: ContextMode,
    /// The light Prefab Mode adds (the scene's lights are put away with it;
    /// hidden while the scene shows around the prefab, its lights with it).
    light: Option<Entity>,
    /// The material [`ContextMode::Gray`] draws the context with (made once).
    gray: Option<Handle<StandardMaterial>>,
}

impl Default for PrefabStage {
    fn default() -> Self {
        Self { context: EditContext::Scene, auto_save: true, context_mode: ContextMode::Normal, light: None, gray: None }
    }
}

/// An object of what was open, kept drawn around a prefab opened In
/// Context (with `EditorOnly`: not saved, listed or pickable). It gets its
/// own state back from the kept text when Prefab Mode is left.
#[derive(Component)]
pub struct PrefabContextObject;

/// A context object drawn gray: its own material, put back for Normal.
#[derive(Component)]
struct ContextMaterial(Handle<StandardMaterial>);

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
    /// Kept drawn around the prefab (In Context): the holder of its objects.
    context: Option<Entity>,
}

pub fn build(app: &mut App) {
    app.init_resource::<PrefabStage>()
        .init_resource::<crate::ui::prefab_stage::PrefabDialogs>()
        .add_observer(drop_spawns_into_put_away)
        .add_observer(mark_spawns_into_context);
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
    let entities = scene_objects(world);
    empty_objects(world, &entities, Refill::LaterFrame);
    PutAway { text, entities }
}

/// The objects of what is open (not what a ported game's code built).
fn scene_objects(world: &mut World) -> Vec<Entity> {
    let scene = editor_runtime::scene::collect_scene_entities(world);
    scene.into_iter().filter(|e| world.get::<editor_runtime::game_code::GameSpawned>(*e).is_none()).collect()
}

/// When [`bring_back`] fills emptied objects again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Refill {
    /// Later (isolation: when Prefab Mode is left).
    LaterFrame,
    /// In this same frame (leaving Prefab Mode In Context). A light emptied
    /// and filled again in one frame keeps shadow views that point at its
    /// old render entity, and Bevy's shadow pass panics ("Failed to get
    /// directional light visible entities"); so lights go instead, and
    /// [`bring_back`] makes them again (with new ids).
    SameFrame,
}

/// Make `entities` (the objects of what is open) empty, hidden entities that
/// keep their ids; what they hold that isn't one of them goes.
fn empty_objects(world: &mut World, entities: &[Entity], refill: Refill) {
    let in_scene: EntityHashSet = entities.iter().copied().collect();
    let mut generated: Vec<Entity> = Vec::new();
    for &e in entities {
        if let Some(children) = world.get::<Children>(e) {
            generated.extend(children.iter().filter(|c| !in_scene.contains(c)));
        }
    }
    // Detach the objects from each other first: despawning what they hold
    // must not take an object added under an instance's part with it.
    for &e in entities {
        if world.get::<ChildOf>(e).is_some() {
            world.entity_mut(e).remove::<ChildOf>();
        }
    }
    for g in generated {
        if let Ok(ec) = world.get_entity_mut(g) {
            ec.despawn();
        }
    }
    for &e in entities {
        let Ok(mut ec) = world.get_entity_mut(e) else { continue };
        let light = ec.contains::<DirectionalLight>() || ec.contains::<PointLight>() || ec.contains::<SpotLight>();
        if refill == Refill::SameFrame && light {
            ec.despawn();
            continue;
        }
        ec.clear();
        ec.insert((EditorOnly, PutAwayForPrefabMode));
    }
}

/// Prefab Mode In Context: keep what is open drawn around the prefab
/// instead of emptying it. Its objects and everything they hold become
/// editor-only [`PrefabContextObject`]s (not saved with the prefab, not in
/// the Hierarchy, not pickable) under a holder that moves them so the
/// prefab, at the origin, shows where `instance` is; the instance is hidden
/// (the prefab is shown in its place). Returns what [`bring_back`] needs
/// (after [`empty_objects`] when leaving) and the holder.
pub fn keep_as_context(world: &mut World, text: String, instance: Entity) -> (PutAway, Entity) {
    let entities = scene_objects(world);
    let in_scene: EntityHashSet = entities.iter().copied().collect();
    let at = world.get::<GlobalTransform>(instance).copied().unwrap_or_default();
    let place = Transform::from_matrix(Mat4::from(at.affine().inverse()));
    let holder = world.spawn((Name::new("Prefab Mode Context"), EditorOnly, PrefabContextObject, place, Visibility::Inherited)).id();
    let mut stack = entities.clone();
    while let Some(e) = stack.pop() {
        if let Ok(mut ec) = world.get_entity_mut(e) {
            ec.insert((EditorOnly, PrefabContextObject));
        }
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter());
        }
    }
    for &e in &entities {
        let parent = world.get::<ChildOf>(e).map(|c| c.parent());
        if parent.is_none_or(|p| !in_scene.contains(&p)) {
            world.entity_mut(e).insert(ChildOf(holder));
        }
    }
    if let Ok(mut ec) = world.get_entity_mut(instance) {
        ec.insert(Visibility::Hidden);
    }
    (PutAway { text, entities }, holder)
}

/// Spawns into a context object (one of its prefab or model instances spawns
/// again because the prefab being edited was saved): what they make is
/// context too, or it would be saved into the prefab.
fn mark_spawns_into_context(
    ev: On<bevy::world_serialization::WorldInstanceReady>,
    context: Query<(), With<PrefabContextObject>>,
    spawner: Res<bevy::world_serialization::WorldInstanceSpawner>,
    mut commands: Commands,
) {
    if !context.contains(ev.entity) {
        return;
    }
    for e in spawner.iter_instance_entities(ev.instance_id) {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.insert((EditorOnly, PrefabContextObject));
        }
    }
}

/// Show the context of the shown prefab level as its mode says (only the
/// shown level's: deeper levels hide the ones they were opened from), and
/// Prefab Mode's own light only where the scene's lights don't show. Called
/// whenever a level opens or closes or the mode changes.
fn show_context(world: &mut World) {
    let (levels, mode, light) = {
        let s = world.resource::<PrefabStage>();
        (s.context.stack().iter().map(|p| p.outer.context).collect::<Vec<_>>(), s.context_mode, s.light)
    };
    let top = levels.len().checked_sub(1);
    for (i, holder) in levels.iter().enumerate() {
        let Some(h) = *holder else { continue };
        let shown = Some(i) == top && mode != ContextMode::Hidden;
        if let Ok(mut ec) = world.get_entity_mut(h) {
            ec.insert(if shown { Visibility::Inherited } else { Visibility::Hidden });
        }
    }
    let top_holder = top.and_then(|t| levels[t]);
    if let Some(h) = top_holder {
        set_gray(world, h, mode == ContextMode::Gray);
    }
    let isolated = top_holder.is_none() || mode == ContextMode::Hidden;
    if let Some(l) = light
        && let Ok(mut ec) = world.get_entity_mut(l)
    {
        ec.insert(if isolated { Visibility::Inherited } else { Visibility::Hidden });
    }
}

/// Draw the meshes below `holder` gray (their own materials kept), or give
/// them their own back.
fn set_gray(world: &mut World, holder: Entity, gray: bool) {
    let mut below: Vec<Entity> = Vec::new();
    let mut stack: Vec<Entity> = world.get::<Children>(holder).map(|c| c.to_vec()).unwrap_or_default();
    while let Some(e) = stack.pop() {
        below.push(e);
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter());
        }
    }
    if gray {
        let material = gray_material(world);
        for e in below {
            let Some(own) = world.get::<MeshMaterial3d<StandardMaterial>>(e).map(|m| m.0.clone()) else { continue };
            if own != material {
                world.entity_mut(e).insert((ContextMaterial(own), MeshMaterial3d(material.clone())));
            }
        }
    } else {
        for e in below {
            if let Some(own) = world.get::<ContextMaterial>(e).map(|c| c.0.clone()) {
                world.entity_mut(e).insert(MeshMaterial3d(own)).remove::<ContextMaterial>();
            }
        }
    }
}

/// The plain gray of [`ContextMode::Gray`] (made the first time).
fn gray_material(world: &mut World) -> Handle<StandardMaterial> {
    if let Some(h) = world.resource::<PrefabStage>().gray.clone() {
        return h;
    }
    let material = StandardMaterial { base_color: Color::srgb(0.55, 0.55, 0.55), perceptual_roughness: 1.0, ..default() };
    let h = world.resource_mut::<Assets<StandardMaterial>>().add(material);
    world.resource_mut::<PrefabStage>().gray = Some(h.clone());
    h
}

/// Switch how the scene around a prefab open In Context is drawn.
pub fn set_context_mode(world: &mut World, mode: ContextMode) {
    world.resource_mut::<PrefabStage>().context_mode = mode;
    show_context(world);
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

/// Put away everything that belongs to what is open now; with `context_at`
/// (an instance) its objects stay drawn around the prefab (In Context).
fn stash(world: &mut World, context_at: Option<Entity>) -> Result<Stash, String> {
    drop_scene_tools(world);
    let snapshot = history::snapshot(world)?;
    let (away, context) = match context_at {
        None => (put_away(world, snapshot.text()), None),
        Some(instance) => {
            let (away, holder) = keep_as_context(world, snapshot.text(), instance);
            (away, Some(holder))
        }
    };
    let history = world.remove_resource::<History>().unwrap_or_default();
    world.insert_resource(History::default());
    let selection = std::mem::take(&mut *world.resource_mut::<Selection>());
    let camera = world.query::<&EditorCamera>().iter(world).next().cloned();
    let (scene_path, scene_2d) = {
        let st = world.resource::<EditorState>();
        (st.scene_path.clone(), st.scene_2d)
    };
    let watch = world.remove_resource::<SceneWatch>();
    Ok(Stash { away, history, selection, camera, scene_path, scene_2d, watch, context })
}

/// Bring back what [`stash`] put away.
fn unstash(world: &mut World, stash: Stash) -> Result<(), String> {
    drop_scene_tools(world);
    if let Some(holder) = stash.context {
        // Kept drawn around the prefab: emptied now as put_away would have
        // (what spawned into it meanwhile goes too), then written back below.
        empty_objects(world, &stash.away.entities, Refill::SameFrame);
        if let Ok(ec) = world.get_entity_mut(holder) {
            ec.despawn();
        }
    }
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

/// Open `rel` (a prefab file relative to assets/) in Prefab Mode, in
/// isolation (Unity's Open from the Project window); from inside Prefab
/// Mode it opens one level deeper (a nested prefab).
pub fn open(world: &mut World, rel: &str) -> Result<(), String> {
    open_with(world, rel, None)
}

/// Open the prefab of `instance` (or `rel`) In Context (Unity's Open from an
/// instance): what is open now stays drawn around it, the prefab shown at
/// the instance's place, not editable (see [`keep_as_context`]).
pub fn open_in_context(world: &mut World, instance: Entity, rel: Option<&str>) -> Result<(), String> {
    if world.get_entity(instance).is_err() {
        return Err(format!("entity {instance} does not exist"));
    }
    let rel = match rel {
        Some(r) => r.to_string(),
        None => world
            .get::<editor_runtime::Prefab>(instance)
            .map(|p| p.path.clone())
            .ok_or_else(|| format!("{} is not a prefab instance", crate::ops::entity_label(world, instance)))?,
    };
    open_with(world, &rel, Some(instance))
}

fn open_with(world: &mut World, rel: &str, context_at: Option<Entity>) -> Result<(), String> {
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
    let outer = stash(world, context_at)?;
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
    show_context(world);
    let nested = if depth > 1 { " (nested)" } else { "" };
    let how = if context_at.is_some() { " in context" } else { "" };
    set_status(world, format!("Prefab Mode: {name}{nested}{how}. Leave with the Hierarchy's back arrow"));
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
    show_context(world);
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
    let stack: Vec<Value> =
        stage.context.stack().iter().map(|p| json!({ "path": p.rel, "name": p.name(), "in_context": p.in_context() })).collect();
    let context = if stack.is_empty() { "scene" } else { "prefab" };
    json!({
        "context": context,
        "prefab": current(world),
        "stack": stack,
        "breadcrumb": breadcrumb(world),
        "dirty": is_dirty(world),
        "auto_save": stage.auto_save,
        "in_context": in_context(world),
        "context_mode": stage.context_mode.name(),
        "scene": scene_path(world).and_then(|p| crate::project_ops::assets_relative(world, &p)),
    })
}

/// The shown prefab was opened In Context.
pub fn in_context(world: &World) -> bool {
    world.get_resource::<PrefabStage>().and_then(|s| s.context.stack().last().map(OpenPrefab::in_context)).unwrap_or(false)
}

/// `editor.prefab_open {path?, instance?}`
pub fn m_prefab_open(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let path = p_str(&params, "path");
    match params.as_ref().and_then(|p| p.get("instance")).cloned() {
        Some(v) => {
            let instance = crate::remote::resolve_entity(world, &v)?;
            open_in_context(world, instance, path.as_deref())?;
        }
        None => {
            let rel = path.ok_or("missing 'path' (a prefab file relative to assets/, e.g. prefabs/Lamp.scn.ron) or 'instance'")?;
            open(world, &rel)?;
        }
    }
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
    if let Some(mode) = p_str(&params, "context_mode") {
        set_context_mode(world, ContextMode::from_name(&mode)?);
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

    #[test]
    fn a_prefab_in_context_keeps_the_scene_drawn_and_gives_it_back() {
        let mut world = scene_world();
        let cube = world.spawn((Name::new("Cube"), Transform::from_xyz(1.0, 0.0, 0.0))).id();
        let child = world.spawn((Name::new("Child"), Transform::default(), ChildOf(cube))).id();
        let at = Transform::from_xyz(5.0, 0.0, 0.0);
        let instance = world.spawn((Name::new("Lamp"), at, GlobalTransform::from(at))).id();
        // An unsaved change.
        world.entity_mut(cube).insert(Transform::from_xyz(2.0, 0.0, 0.0));
        let text = editor_runtime::scene::save_scene_to_string(&mut world).unwrap();

        let (away, holder) = keep_as_context(&mut world, text, instance);
        // Still there (drawn), but not objects of what is open now.
        assert!(names(&mut world).is_empty(), "not listed, not saved with the prefab");
        assert_eq!(world.get::<Name>(cube).map(|n| n.as_str()), Some("Cube"), "kept as it is");
        assert_eq!(world.get::<ChildOf>(cube).map(|c| c.parent()), Some(holder));
        assert_eq!(world.get::<ChildOf>(child).map(|c| c.parent()), Some(cube), "the hierarchy stays");
        assert!(world.get::<PrefabContextObject>(child).is_some() && world.get::<EditorOnly>(child).is_some());
        assert_eq!(world.get::<Visibility>(instance), Some(&Visibility::Hidden), "the prefab shows in its place");
        assert!(world.get::<Transform>(holder).unwrap().translation.abs_diff_eq(Vec3::new(-5.0, 0.0, 0.0), 1e-5), "the instance's place is the origin");

        // The prefab's objects, then leaving (as `unstash` does).
        let part = world.spawn((Name::new("Bulb"), Transform::default())).id();
        assert_eq!(names(&mut world), vec!["Bulb".to_string()]);
        empty_objects(&mut world, &away.entities, Refill::SameFrame);
        world.entity_mut(holder).despawn();
        let map = bring_back(&mut world, away).unwrap();
        assert!(map.iter().all(|(a, b)| a == b), "same ids");
        let mut shown = names(&mut world);
        shown.sort();
        assert_eq!(shown, vec!["Child".to_string(), "Cube".to_string(), "Lamp".to_string()]);
        assert_eq!(world.get::<Transform>(cube).unwrap().translation, Vec3::new(2.0, 0.0, 0.0), "the unsaved change is kept");
        assert!(world.get::<ChildOf>(cube).is_none(), "a root again");
        assert_eq!(world.get::<ChildOf>(child).map(|c| c.parent()), Some(cube));
        assert!(world.get::<PrefabContextObject>(cube).is_none() && world.get::<EditorOnly>(child).is_none());
        assert!(world.get_entity(part).is_err() && world.get_entity(holder).is_err());
    }

    #[test]
    fn context_modes_have_names() {
        for m in ContextMode::ALL {
            assert_eq!(ContextMode::from_name(m.name()), Ok(m));
        }
        assert_eq!(ContextMode::from_name(" Gray "), Ok(ContextMode::Gray));
        assert!(ContextMode::from_name("sepia").is_err());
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
