//! Audio Mixer files (`*.mixer.ron`, Unity's AudioMixer) in the editor:
//! create them, edit them (the Audio Mixer window, `ui/audio_mixer_window.rs`,
//! and `editor.mixer_edit`), undo, and the list of groups an AudioSource3d's
//! Output picks from.
//!
//! An edit is a list of `MixerOp`s (`editor_runtime::audio_mixer`). While a
//! fader is dragged it is a draft; the loaded asset takes every change at
//! once, so the running game's sounds follow (Unity's Edit in Play Mode),
//! and letting go writes the file as one undo step. The game's own live
//! state (the snapshot it is at, the parameters scripts set) is the
//! runtime's `AudioMixers`; the editor asks it for transitions and
//! parameter values while playing ([`live_request`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::audio_mixer::{
    self, AudioMixer, AudioMixerAsset, AudioMixers, MIXER_EXTENSION, MixerAction, MixerGainsChanged, MixerOp, MixerRequest, is_mixer_file,
};
use serde_json::{Value, json};

use crate::state::set_status;

impl crate::written_files::EditedFile for AudioMixerAsset {
    type Value = AudioMixer;
    fn value(&self) -> &Self::Value {
        &self.0
    }
    fn value_mut(&mut self) -> &mut Self::Value {
        &mut self.0
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<MixerEdits>()
        .init_resource::<crate::ui::audio_mixer_window::AudioMixerWindow>()
        .add_plugins(crate::written_files::plugin::<AudioMixerAsset>)
        // A fader still held when the editor closes is written.
        .add_systems(Last, flush_now.run_if(on_message::<AppExit>));
}

/// The project's mixer files, read when asked after a change.
enum MixerIndex {
    /// Files changed (or one was written) since it was read.
    Stale,
    Built(Vec<MixerFile>),
}

/// A mixer file of the project (for the Output field and the window's list).
#[derive(Clone, Debug)]
pub struct MixerFile {
    pub path: String,
    pub groups: Vec<String>,
    /// Why it can't be read.
    pub error: Option<String>,
}

/// Edits in progress (a fader being dragged) and the project's mixer list.
#[derive(Resource)]
pub struct MixerEdits {
    drafts: HashMap<String, Draft>,
    index: MixerIndex,
}

impl Default for MixerEdits {
    fn default() -> Self {
        Self { drafts: HashMap::new(), index: MixerIndex::Stale }
    }
}

struct Draft {
    mixer: AudioMixer,
    /// The file's text before the edit (the undo step restores it).
    before: Option<String>,
    /// The undo step's name.
    label: String,
}

pub fn normalize(rel: &str) -> String {
    let r = rel.trim().replace('\\', "/");
    let r = r.trim_start_matches('/');
    r.strip_prefix("assets/").unwrap_or(r).to_string()
}

/// A path given to the API: relative to assets/, ".mixer.ron" added when missing.
pub fn mixer_path(rel: &str) -> Result<String, String> {
    let rel = normalize(rel);
    if rel.is_empty() {
        return Err("missing 'path' (e.g. 'audio/main.mixer.ron')".into());
    }
    if rel.split('/').any(|c| c == ".." || c.is_empty()) || rel.contains(':') {
        return Err(format!("'{rel}' is not a path inside assets/"));
    }
    if is_mixer_file(&rel) {
        Ok(rel)
    } else if rel.to_ascii_lowercase().ends_with(".ron") {
        Err(format!("'{rel}' is not an Audio Mixer (*.mixer.ron)"))
    } else {
        Ok(format!("{rel}.{MIXER_EXTENSION}"))
    }
}

/// The mixer's handle (it stays loaded: the runtime's `AudioMixers` keeps it).
fn handle(world: &mut World, rel: &str) -> Handle<AudioMixerAsset> {
    let server = world.resource::<AssetServer>().clone();
    world.resource_mut::<AudioMixers>().load(&server, rel)
}

fn read_file(world: &World, rel: &str) -> Result<AudioMixer, String> {
    let path = crate::project_ops::assets_dir(world)?.join(rel);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("can't read assets/{rel}: {e}"))?;
    AudioMixer::from_ron(&text).map_err(|e| format!("assets/{rel} is not a valid Audio Mixer: {e}"))
}

/// The mixer as the editor shows it: the draft being edited, what the
/// editor wrote last, the loaded asset, else the file (while it loads).
pub fn current(world: &mut World, rel: &str) -> Result<AudioMixer, String> {
    let rel = normalize(rel);
    if let Some(d) = world.resource::<MixerEdits>().drafts.get(&rel) {
        return Ok(d.mixer.clone());
    }
    if let Some(m) = crate::written_files::written::<AudioMixerAsset>(world, &rel) {
        return Ok(m);
    }
    let h = handle(world, &rel);
    if let Some(a) = world.resource::<Assets<AudioMixerAsset>>().get(&h) {
        return Ok(a.0.clone());
    }
    if let Some(e) = world.resource::<AudioMixers>().load_error(&rel) {
        return Err(e.to_string());
    }
    read_file(world, &rel)
}

/// Whether `rel` has an edit not written yet.
pub fn has_draft(world: &World, rel: &str) -> bool {
    world.get_resource::<MixerEdits>().is_some_and(|m| m.drafts.contains_key(&normalize(rel)))
}

/// The loaded asset takes `mixer` now, and so does the running game's live
/// state, this frame (its `AssetEvent` then finds nothing new): a snapshot
/// added in the window can be transitioned to at once.
fn show_live(world: &mut World, rel: &str, mixer: &AudioMixer) {
    let h = handle(world, rel);
    let differs = world.resource::<Assets<AudioMixerAsset>>().get(&h).is_some_and(|a| a.0 != *mixer);
    if differs && let Some(mut a) = world.resource_mut::<Assets<AudioMixerAsset>>().get_mut(&h) {
        a.0 = mixer.clone();
    }
    if world.resource::<AudioMixers>().live(rel).is_some_and(|l| l.mixer != *mixer) {
        world.resource_mut::<AudioMixers>().adopt(rel, mixer.clone());
        world.write_message(MixerGainsChanged { mixer: audio_mixer::normalize_path(rel) });
    }
}

/// Apply edits to `rel` (all or none). Kept as a draft while `finished` is
/// false (a fader being dragged), written as one undo step when it is.
pub fn apply_ops(world: &mut World, rel: &str, ops: &[MixerOp], finished: bool) -> Result<AudioMixer, String> {
    let rel = normalize(rel);
    let mut mixer = current(world, &rel)?;
    mixer.apply_all(ops)?;
    let label = ops.first().map_or("Edit Audio Mixer", MixerOp::label).to_string();
    let before = match world.resource::<MixerEdits>().drafts.get(&rel) {
        Some(d) => d.before.clone(),
        None => crate::project_ops::assets_dir(world).ok().and_then(|root| std::fs::read_to_string(root.join(&rel)).ok()),
    };
    let label = world.resource::<MixerEdits>().drafts.get(&rel).map_or(label, |d| d.label.clone());
    world.resource_mut::<MixerEdits>().drafts.insert(rel.clone(), Draft { mixer: mixer.clone(), before, label });
    show_live(world, &rel, &mixer);
    if finished {
        save(world, &rel)?;
    }
    Ok(mixer)
}

/// Write the draft of `rel` (one undo step).
pub fn save(world: &mut World, rel: &str) -> Result<(), String> {
    let rel = normalize(rel);
    let Some(Draft { mixer, before, label }) = world.resource_mut::<MixerEdits>().drafts.remove(&rel) else { return Ok(()) };
    let root = crate::project_ops::assets_dir(world)?;
    let path = root.join(&rel);
    let after = mixer.to_ron();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, &after).map_err(|e| format!("could not save assets/{rel}: {e}"))?;
    let h = handle(world, &rel);
    crate::written_files::record(world, &rel, h, mixer.clone());
    show_live(world, &rel, &mixer);
    world.resource_mut::<MixerEdits>().index = MixerIndex::Stale;
    if let Some(before) = before.filter(|b| *b != after) {
        crate::history::push_file_step(world, &label, &rel, before, after);
    }
    Ok(())
}

/// Write every draft now (before an undo, or when the editor closes).
pub fn flush_now(world: &mut World) {
    let rels: Vec<String> = world.get_resource::<MixerEdits>().map(|m| m.drafts.keys().cloned().collect()).unwrap_or_default();
    for rel in rels {
        if let Err(e) = save(world, &rel) {
            set_status(world, e);
        }
    }
}

/// Undo / redo wrote `rel` with `text`: a mixer shows it at once.
pub fn file_restored(world: &mut World, rel: &str, text: &str) {
    if !is_mixer_file(rel) || world.get_resource::<MixerEdits>().is_none() {
        return;
    }
    let rel = normalize(rel);
    world.resource_mut::<MixerEdits>().drafts.remove(&rel);
    world.resource_mut::<MixerEdits>().index = MixerIndex::Stale;
    if let Ok(m) = AudioMixer::from_ron(text) {
        let h = handle(world, &rel);
        crate::written_files::record(world, &rel, h, m.clone());
        show_live(world, &rel, &m);
    }
}

/// The project's files changed (`file_watch.rs`): mixers come, go or change.
pub fn files_changed(world: &mut World, changed: &[PathBuf]) {
    let mixers: Vec<String> = changed
        .iter()
        .filter(|p| is_mixer_file(&p.to_string_lossy()))
        .filter_map(|p| crate::project_ops::assets_relative(world, p))
        .collect();
    if mixers.is_empty() || world.get_resource::<MixerEdits>().is_none() {
        return;
    }
    world.resource_mut::<MixerEdits>().index = MixerIndex::Stale;
    // A new file: the running game knows it (scripts' parameters, sources' outputs).
    let root = crate::project_ops::assets_dir(world).ok();
    for rel in mixers {
        if root.as_ref().is_some_and(|r| r.join(&rel).is_file()) {
            handle(world, &rel);
        }
    }
}

/// A file or folder under assets/ moved (`asset_ops::move_asset`): a moved
/// mixer's draft and the window follow it.
pub fn paths_moved(world: &mut World, from: &str, to: &str, is_dir: bool) {
    let moved = |rel: &str| crate::asset_ops::renamed_value(rel, from, to, is_dir);
    if let Some(mut edits) = world.get_resource_mut::<MixerEdits>() {
        let drafts: Vec<(String, Draft)> = edits.drafts.drain().collect();
        for (rel, d) in drafts {
            edits.drafts.insert(moved(&rel).unwrap_or(rel), d);
        }
        edits.index = MixerIndex::Stale;
    }
    if let Some(mut win) = world.get_resource_mut::<crate::ui::audio_mixer_window::AudioMixerWindow>()
        && let Some(new) = win.path.as_deref().and_then(moved)
    {
        win.path = Some(new);
    }
}

/// The project's mixers (read again after a change).
pub fn project_mixers(world: &mut World) -> Vec<MixerFile> {
    if let Some(MixerIndex::Built(list)) = world.get_resource::<MixerEdits>().map(|e| &e.index) {
        return list.clone();
    }
    let Ok(root) = crate::project_ops::assets_dir(world) else { return Vec::new() };
    let list: Vec<MixerFile> = audio_mixer::mixer_files(&root)
        .into_iter()
        .map(|path| match std::fs::read_to_string(root.join(&path)).map_err(|e| e.to_string()).and_then(|t| AudioMixer::from_ron(&t)) {
            Ok(m) => MixerFile { path, groups: m.group_names(), error: None },
            Err(e) => MixerFile { path, groups: Vec::new(), error: Some(e) },
        })
        .collect();
    if let Some(mut edits) = world.get_resource_mut::<MixerEdits>() {
        edits.index = MixerIndex::Built(list.clone());
    }
    list
}

/// The values an AudioSource3d's Output can take: (value, label "SFX (main)").
pub fn output_choices(world: &mut World) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for f in project_mixers(world) {
        let stem = f.path.rsplit('/').next().unwrap_or(&f.path).trim_end_matches(".mixer.ron").to_string();
        for g in &f.groups {
            out.push((audio_mixer::output_ref(&f.path, g), format!("{g} ({stem})")));
        }
    }
    out
}

/// Create a mixer file (`starter`: Master with Music, SFX, UI and Voice, their
/// volumes exposed; else Unity's empty mixer). `unique` numbers a taken name.
pub fn create(world: &mut World, rel: &str, starter: bool, unique: bool) -> Result<String, String> {
    let mut rel = mixer_path(rel)?;
    let root = crate::project_ops::assets_dir(world)?;
    if root.join(&rel).exists() {
        if !unique {
            return Err(format!("assets/{rel} exists already"));
        }
        let stem = rel.trim_end_matches(".mixer.ron").to_string();
        rel = (1..).map(|n| format!("{stem}_{n}.mixer.ron")).find(|r| !root.join(r).exists()).unwrap_or(rel);
    }
    let path = root.join(&rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mixer = if starter { AudioMixer::starter() } else { AudioMixer::default() };
    std::fs::write(&path, mixer.to_ron()).map_err(|e| format!("can't write assets/{rel}: {e}"))?;
    // There was no file at this path: an edit kept for it and the asset still
    // loaded under it belong to a file that is gone (deleted, moved away).
    // The editor shows what it just wrote, as after a save; left alone, the
    // new mixer read as the old one until the file watcher's reload.
    let mut edits = world.resource_mut::<MixerEdits>();
    edits.drafts.remove(&rel);
    edits.index = MixerIndex::Stale;
    let h = handle(world, &rel);
    crate::written_files::record(world, &rel, h, mixer.clone());
    show_live(world, &rel, &mixer);
    crate::ui::request(world, crate::ui::UiRequest::FilesChanged(vec![path]));
    Ok(rel)
}

/// Assets > Create > Audio Mixer: a mixer in `dir` (absolute, inside
/// assets/), shown in the Audio Mixer window.
pub fn new_mixer_file(world: &mut World, dir: &Path, name: &str) {
    let result = crate::project_ops::assets_dir(world).and_then(|root| {
        let folder = dir.strip_prefix(&root).map_err(|_| "the folder is outside assets/".to_string())?;
        let stem: String = name
            .trim()
            .trim_end_matches(".ron")
            .trim_end_matches(".mixer")
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect();
        let stem = if stem.is_empty() { "new_mixer".to_string() } else { stem };
        let rel = folder.join(&stem).to_string_lossy().replace('\\', "/");
        create(world, &rel, true, true)
    });
    match result {
        Ok(rel) => {
            set_status(world, format!("Created {rel}"));
            crate::ui::audio_mixer_window::open(world, &rel);
        }
        Err(e) => set_status(world, format!("Could not create the Audio Mixer: {e}")),
    }
}

fn playing(world: &World) -> bool {
    world.get_resource::<State<SimulationState>>().is_some_and(|s| *s.get() != SimulationState::Editing)
}

/// Ask the running game's mixer `rel` for a transition or a parameter
/// (only while playing); applied now, its sounds follow this frame.
pub fn live_request(world: &mut World, rel: &str, action: MixerAction) -> Result<(), String> {
    if !playing(world) {
        return Err("only while playing: the mixer's live state (snapshot transitions, parameters) belongs to the running game".into());
    }
    let rel = normalize(rel);
    let changed = world.resource_mut::<AudioMixers>().request(&MixerRequest { mixer: Some(rel), action })?;
    for mixer in changed {
        world.write_message(MixerGainsChanged { mixer });
    }
    Ok(())
}

/// Objects in the scene whose AudioSource3d plays through `rel`: (entity, group).
pub fn routed(world: &World, rel: &str) -> Vec<(Entity, String)> {
    let rel = normalize(rel);
    let Ok((t, _)) = crate::ops::resolve_component_type(world, "AudioSource3d") else { return Vec::new() };
    let Some(cid) = world.components().get_id(t) else { return Vec::new() };
    let registry = world.resource::<AppTypeRegistry>().clone();
    let reg = registry.read();
    let Some(rc) = reg.get(t).and_then(|r| r.data::<ReflectComponent>()) else { return Vec::new() };
    let entities: Vec<Entity> =
        world.archetypes().iter().filter(|a| a.contains(cid)).flat_map(|a| a.entities().iter().map(|e| e.id())).collect();
    let mut out = Vec::new();
    for e in entities {
        if world.get::<editor_runtime::EditorOnly>(e).is_some() {
            continue;
        }
        let Some(value) = world.get_entity(e).ok().and_then(|er| rc.reflect(er)) else { continue };
        let Some(output) = value.reflect_path("output").ok().and_then(|f| f.try_downcast_ref::<String>()) else { continue };
        if let Some((path, group)) = audio_mixer::split_output(output)
            && normalize(path) == rel
        {
            out.push((e, group.to_string()));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// JSON (the API)
// ---------------------------------------------------------------------------

pub fn info_json(world: &mut World, rel: &str) -> Result<Value, String> {
    let rel = normalize(rel);
    let mixer = current(world, &rel)?;
    let groups: Vec<Value> = mixer
        .rows()
        .iter()
        .map(|r| {
            let g = mixer.group(&r.name);
            let volumes: serde_json::Map<String, Value> =
                mixer.snapshots.iter().map(|s| (s.name.clone(), json!(mixer.snapshot_db(&s.name, &r.name)))).collect();
            json!({
                "name": r.name,
                "parent": r.parent,
                "depth": r.depth,
                "mute": g.is_some_and(|g| g.mute),
                "solo": g.is_some_and(|g| g.solo),
                "bypass": g.is_some_and(|g| g.bypass),
                "volumes": volumes,
                "exposed_as": mixer.exposed.iter().find(|e| e.group == r.name).map(|e| e.name.clone()),
                "output": audio_mixer::output_ref(&rel, &r.name),
            })
        })
        .collect();
    let is_playing = playing(world);
    let live = world.resource::<AudioMixers>().live(&rel).filter(|_| is_playing).map(|l| {
        json!({
            "snapshot": l.target_snapshot(),
            "blend": l.blend_progress(),
            "overrides": l.overrides,
            "volumes": l.volumes,
            "gains": l.gains,
        })
    });
    let routed: Vec<Value> = routed(world, &rel)
        .into_iter()
        .map(|(e, group)| json!({ "entity": crate::remote::entity_ref_json(world, e), "group": group }))
        .collect();
    let mut out = json!({
        "path": rel,
        "unsaved": has_draft(world, &rel),
        "groups": groups,
        "snapshots": mixer.snapshots.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
        "start_snapshot": mixer.start_snapshot,
        "exposed": mixer.exposed.iter().map(|e| json!({ "name": e.name, "group": e.group })).collect::<Vec<_>>(),
        "problems": mixer.problems(),
        "playing": is_playing,
        "live": live,
        "routed": routed,
    });
    if let Some(win) = crate::ui::audio_mixer_window::drawn_json(world, &rel) {
        out["window"] = win;
    }
    Ok(out)
}

pub fn m_mixer_create(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    crate::remote::require_project(world)?;
    let path = crate::remote::p_str(&params, "path").ok_or("missing 'path' (e.g. 'audio/main.mixer.ron')")?;
    let starter = match crate::remote::p_str(&params, "template").as_deref().map(str::to_ascii_lowercase).as_deref() {
        None | Some("starter") => true,
        Some("empty") => false,
        Some(other) => return Err(format!("template '{other}': starter or empty")),
    };
    let rel = create(world, &path, starter, false)?;
    if crate::remote::p_bool(&params, "open").unwrap_or(false) {
        crate::ui::audio_mixer_window::open(world, &rel);
    }
    info_json(world, &rel)
}

pub fn m_mixer_info(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    crate::remote::require_project(world)?;
    let Some(path) = crate::remote::p_str(&params, "path").filter(|p| !p.trim().is_empty()) else {
        let list: Vec<Value> =
            project_mixers(world).into_iter().map(|f| json!({ "path": f.path, "groups": f.groups, "error": f.error })).collect();
        return Ok(json!({ "mixers": list }));
    };
    let rel = mixer_path(&path)?;
    if crate::remote::p_bool(&params, "open").unwrap_or(false) {
        crate::ui::audio_mixer_window::open(world, &rel);
    }
    info_json(world, &rel)
}

/// The ops that act on the running game, not the file.
const LIVE_OPS: [&str; 3] = ["transition_to", "set_param", "clear_param"];

fn live_action(op: &Value) -> Result<MixerAction, String> {
    let s = |k: &str| op.get(k).and_then(Value::as_str).map(str::to_string).ok_or_else(|| format!("missing '{k}'"));
    let f = |k: &str| op.get(k).and_then(Value::as_f64).map(|v| v as f32);
    match op.get("op").and_then(Value::as_str) {
        Some("transition_to") => Ok(MixerAction::TransitionTo { snapshot: s("snapshot")?, seconds: f("seconds").unwrap_or(0.0) }),
        Some("set_param") => Ok(MixerAction::SetParam { name: s("name")?, db: f("db").ok_or("missing 'db'")? }),
        Some("clear_param") => Ok(MixerAction::ClearParam { name: s("name")? }),
        other => Err(format!("{other:?} is not a live op")),
    }
}

pub fn m_mixer_edit(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    crate::remote::require_project(world)?;
    let rel = mixer_path(&crate::remote::p_str(&params, "path").unwrap_or_default())?;
    let list = crate::remote::p(&params, "ops").and_then(|v| v.as_array()).cloned().ok_or("missing 'ops' (a list of {op: ...})")?;
    let mut ops: Vec<MixerOp> = Vec::new();
    let mut live: Vec<MixerAction> = Vec::new();
    for (i, op) in list.iter().enumerate() {
        let name = op.get("op").and_then(Value::as_str).unwrap_or_default();
        if LIVE_OPS.contains(&name) {
            live.push(live_action(op).map_err(|e| format!("op {i} ({name}): {e}"))?);
        } else {
            ops.push(serde_json::from_value(op.clone()).map_err(|e| format!("op {i}: {e}"))?);
        }
    }
    if !live.is_empty() && !playing(world) {
        return Err("transition_to / set_param / clear_param act on the running game: call editor.play first".into());
    }
    let save = crate::remote::p_bool(&params, "save").unwrap_or(true);
    if !ops.is_empty() {
        apply_ops(world, &rel, &ops, save)?;
    }
    // The window's snapshot follows a transition (as when it is picked there).
    for action in live {
        if let MixerAction::TransitionTo { snapshot, .. } = &action
            && let Some(mut win) = world.get_resource_mut::<crate::ui::audio_mixer_window::AudioMixerWindow>()
            && win.path.as_deref() == Some(rel.as_str())
        {
            win.snapshot = Some(snapshot.clone());
        }
        live_request(world, &rel, action)?;
    }
    let mut out = info_json(world, &rel)?;
    out["saved"] = json!(save && !ops.is_empty());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_paths_are_mixer_files_inside_assets() {
        assert_eq!(mixer_path("audio/main").unwrap(), "audio/main.mixer.ron");
        assert_eq!(mixer_path("assets/audio/main.mixer.ron").unwrap(), "audio/main.mixer.ron");
        assert_eq!(mixer_path(" audio\\Main.MIXER.ron ").unwrap(), "audio/Main.MIXER.ron");
        assert!(mixer_path("").is_err());
        assert!(mixer_path("../x").is_err());
        assert!(mixer_path("audio/notes.ron").is_err());
    }

    #[test]
    fn live_ops_read_from_json() {
        assert_eq!(
            live_action(&json!({"op": "transition_to", "snapshot": "Quiet", "seconds": 2})).unwrap(),
            MixerAction::TransitionTo { snapshot: "Quiet".into(), seconds: 2.0 }
        );
        assert_eq!(
            live_action(&json!({"op": "set_param", "name": "MusicVolume", "db": -6.5})).unwrap(),
            MixerAction::SetParam { name: "MusicVolume".into(), db: -6.5 }
        );
        assert!(live_action(&json!({"op": "set_param", "name": "MusicVolume"})).is_err());
    }
}
