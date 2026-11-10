//! Audio Mixers (`*.mixer.ron`, Unity's AudioMixer): groups in a tree
//! (Master, then Music / SFX / UI / Voice ...), each with a volume in dB,
//! mute, solo and bypass; snapshots (named sets of every group's volume,
//! blended over time by `TransitionTo`); exposed parameters (a group's
//! volume under a name that scripts set, Unity's `SetFloat`).
//!
//! An `AudioSource3d` names its group in its `output` field
//! (`"audio/main.mixer.ron#SFX"`, see [`split_output`]); its sound plays at
//! its own volume times its group's gain ([`MixerLive::gains`]): the group's
//! volume and every parent's up to Master, silent when one of them is muted
//! or when another group is soloed. An empty output plays without a mixer
//! (Unity's None).
//!
//! What lives where:
//! * The file: [`AudioMixer`] (serde RON, loaded as [`AudioMixerAsset`]).
//!   Its edits are [`MixerOp`]s (the editor's window and `editor.mixer_edit`).
//! * The running game: [`AudioMixers`] keeps every loaded mixer's live
//!   state ([`MixerLive`]: the snapshot or the blend in progress, the
//!   parameters scripts set) and the gains it gives each group. It changes
//!   on explicit events only: a mixer file loaded or edited
//!   (`AssetEvent`), a [`MixerRequest`] (scripts' `mixer_set` /
//!   `mixer_transition`, the editor), a transition ticking while it runs,
//!   Stop. Each change sends [`MixerGainsChanged`]; the gameplay crate
//!   then sets the volume of the sounds routed to that mixer.
//!
//! Effects (low-pass, reverb ...) are not here: bevy_audio 0.19 plays each
//! sound on its own rodio sink with a volume and a speed, and has no place
//! to put a filter on a group of them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use bevy::asset::io::Reader;
use bevy::asset::{AssetEventSystems, AssetLoadFailedEvent, AssetLoader, LoadContext};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::SimulationState;

/// File extension of mixers (without the leading dot).
pub const MIXER_EXTENSION: &str = "mixer.ron";
/// The quietest volume (Unity's fader range): at or below it a group is silent.
pub const MIN_DB: f32 = -80.0;
/// The loudest volume (Unity's fader range).
pub const MAX_DB: f32 = 20.0;

pub fn is_mixer_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".mixer.ron")
}

/// A path as the mixers are keyed: trimmed, forward slashes.
pub fn normalize_path(path: &str) -> String {
    path.trim().replace('\\', "/").trim_start_matches("./").to_string()
}

/// Volume in dB as a factor: 0 dB = 1, -6 dB about 0.5, [`MIN_DB`] and
/// below = 0 (silent, as in Unity).
pub fn db_to_gain(db: f32) -> f32 {
    if db <= MIN_DB { 0.0 } else { 10f32.powf(db.min(MAX_DB) / 20.0) }
}

/// A factor as dB, within [`MIN_DB`]..[`MAX_DB`] (0 = [`MIN_DB`]).
pub fn gain_to_db(gain: f32) -> f32 {
    if gain <= 0.0 { MIN_DB } else { (20.0 * gain.log10()).clamp(MIN_DB, MAX_DB) }
}

/// A source's `output`: `"audio/main.mixer.ron#SFX"` -> (mixer file, group).
/// None for an empty output (no mixer) or one without a group.
pub fn split_output(output: &str) -> Option<(&str, &str)> {
    let (path, group) = output.trim().rsplit_once('#')?;
    (!path.trim().is_empty() && !group.trim().is_empty()).then_some((path.trim(), group.trim()))
}

/// The output value for a group of a mixer file.
pub fn output_ref(mixer: &str, group: &str) -> String {
    format!("{}#{group}", normalize_path(mixer))
}

/// Every mixer file under `assets` (relative paths, sorted; hidden folders
/// and the editor's generated `_imported` folder are skipped).
pub fn mixer_files(assets: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![assets.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == "_imported" {
                continue;
            }
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if is_mixer_file(&name)
                && let Ok(rel) = path.strip_prefix(assets)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

// ---------------------------------------------------------------------------
// The file
// ---------------------------------------------------------------------------

/// A group (Unity's AudioMixerGroup) and the groups under it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct MixerGroup {
    pub name: String,
    /// Silent, and so is every group under it (Unity's M).
    pub mute: bool,
    /// While any group of the mixer is soloed, only soloed groups and the
    /// groups under them are heard (Unity's S).
    pub solo: bool,
    /// The group's own volume is skipped: its sound passes at 0 dB (Unity's
    /// B bypasses a group's effects; this mixer has no effects, so it
    /// bypasses the fader, for comparing with and without it).
    pub bypass: bool,
    pub children: Vec<MixerGroup>,
}

impl MixerGroup {
    pub fn new(name: &str) -> Self {
        Self { name: name.to_string(), ..default() }
    }
}

/// A snapshot (Unity's AudioMixerSnapshot): every group's volume in dB.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct MixerSnapshot {
    pub name: String,
    /// Group name -> volume in dB. Reading a file fills in a group that is
    /// missing at 0 dB (Unity's fader default), see [`AudioMixer::from_ron`].
    pub volumes: BTreeMap<String, f32>,
}

/// A group's volume exposed to scripts under a name (Unity's Exposed
/// Parameters): `mixer_set("MusicVolume", -10.0)`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ExposedParam {
    pub name: String,
    /// The group whose volume it is.
    pub group: String,
}

/// A mixer file's contents.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AudioMixer {
    /// The root group (Unity's Master); every other group is under it.
    pub master: MixerGroup,
    /// At least one.
    pub snapshots: Vec<MixerSnapshot>,
    /// The snapshot the game starts at (Unity's start snapshot, the star).
    pub start_snapshot: String,
    pub exposed: Vec<ExposedParam>,
}

impl Default for AudioMixer {
    /// Unity's new mixer: a Master group and one snapshot.
    fn default() -> Self {
        Self {
            master: MixerGroup::new("Master"),
            snapshots: vec![MixerSnapshot { name: "Snapshot".into(), volumes: BTreeMap::from([("Master".to_string(), 0.0)]) }],
            start_snapshot: "Snapshot".into(),
            exposed: Vec::new(),
        }
    }
}

/// One row of the group tree, in tree order.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupRow {
    pub name: String,
    /// None for the master group.
    pub parent: Option<String>,
    pub depth: usize,
}

fn find<'a>(g: &'a MixerGroup, name: &str) -> Option<&'a MixerGroup> {
    if g.name == name {
        return Some(g);
    }
    g.children.iter().find_map(|c| find(c, name))
}

fn find_mut<'a>(g: &'a mut MixerGroup, name: &str) -> Option<&'a mut MixerGroup> {
    if g.name == name {
        return Some(g);
    }
    g.children.iter_mut().find_map(|c| find_mut(c, name))
}

/// Take the group `name` (and what is under it) out of the tree below `g`.
fn take(g: &mut MixerGroup, name: &str) -> Option<MixerGroup> {
    if let Some(i) = g.children.iter().position(|c| c.name == name) {
        return Some(g.children.remove(i));
    }
    g.children.iter_mut().find_map(|c| take(c, name))
}

fn rows(g: &MixerGroup, parent: Option<&str>, depth: usize, out: &mut Vec<GroupRow>) {
    out.push(GroupRow { name: g.name.clone(), parent: parent.map(str::to_string), depth });
    for c in &g.children {
        rows(c, Some(&g.name), depth + 1, out);
    }
}

fn subtree_names(g: &MixerGroup, out: &mut Vec<String>) {
    out.push(g.name.clone());
    for c in &g.children {
        subtree_names(c, out);
    }
}

/// A name for a group, a snapshot or a parameter: trimmed, not empty, no
/// `#` (outputs are written `file#group`).
fn valid_name(name: &str, what: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err(format!("a {what} needs a name"));
    }
    if n.contains('#') {
        return Err(format!("'{n}': a {what} name can't contain '#'"));
    }
    Ok(n.to_string())
}

fn check_db(db: f32) -> Result<f32, String> {
    if !db.is_finite() || !(MIN_DB..=MAX_DB).contains(&db) {
        return Err(format!("{db} dB is outside {MIN_DB}..{MAX_DB}"));
    }
    Ok(db)
}

/// One edit of a mixer file (the Audio Mixer window and `editor.mixer_edit`
/// send these; JSON `{"op": "add_group", "name": "Ambience", "parent": "SFX"}`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MixerOp {
    /// A new group at 0 dB in every snapshot; `parent` None = under Master.
    AddGroup {
        name: String,
        #[serde(default)]
        parent: Option<String>,
    },
    /// The group and every group under it (not Master).
    RemoveGroup { name: String },
    /// Snapshots and exposed parameters follow; sources naming the old
    /// name lose their group (they play without the mixer until set again).
    RenameGroup { name: String, new_name: String },
    /// Put a group (and what is under it) under another.
    MoveGroup { name: String, parent: String },
    /// A group's volume in a snapshot; `snapshot` None = the start snapshot.
    SetVolume {
        group: String,
        db: f32,
        #[serde(default)]
        snapshot: Option<String>,
    },
    /// Mute / solo / bypass (the ones given).
    SetGroup {
        name: String,
        #[serde(default)]
        mute: Option<bool>,
        #[serde(default)]
        solo: Option<bool>,
        #[serde(default)]
        bypass: Option<bool>,
    },
    /// A new snapshot with the volumes of `copy_from` (None = the start snapshot).
    AddSnapshot {
        name: String,
        #[serde(default)]
        copy_from: Option<String>,
    },
    /// Not the last one; when it was the start snapshot, the first left is.
    RemoveSnapshot { name: String },
    RenameSnapshot { name: String, new_name: String },
    SetStartSnapshot { name: String },
    /// Expose a group's volume to scripts under `name`.
    Expose { name: String, group: String },
    Unexpose { name: String },
    RenameExposed { name: String, new_name: String },
}

impl MixerOp {
    /// The undo step's name.
    pub fn label(&self) -> &'static str {
        match self {
            MixerOp::AddGroup { .. } => "Add Mixer Group",
            MixerOp::RemoveGroup { .. } => "Remove Mixer Group",
            MixerOp::RenameGroup { .. } => "Rename Mixer Group",
            MixerOp::MoveGroup { .. } => "Move Mixer Group",
            MixerOp::SetVolume { .. } => "Mixer Volume",
            MixerOp::SetGroup { .. } => "Mixer Group Mute / Solo / Bypass",
            MixerOp::AddSnapshot { .. } => "Add Snapshot",
            MixerOp::RemoveSnapshot { .. } => "Remove Snapshot",
            MixerOp::RenameSnapshot { .. } => "Rename Snapshot",
            MixerOp::SetStartSnapshot { .. } => "Set Start Snapshot",
            MixerOp::Expose { .. } => "Expose Parameter",
            MixerOp::Unexpose { .. } => "Remove Exposed Parameter",
            MixerOp::RenameExposed { .. } => "Rename Exposed Parameter",
        }
    }
}

impl AudioMixer {
    /// A new project mixer: Master with Music, SFX, UI and Voice under it,
    /// one snapshot, each group's volume exposed as `<Group>Volume`.
    pub fn starter() -> Self {
        let mut m = Self::default();
        for g in ["Music", "SFX", "UI", "Voice"] {
            m.master.children.push(MixerGroup::new(g));
        }
        m.exposed = ["Master", "Music", "SFX", "UI", "Voice"]
            .iter()
            .map(|g| ExposedParam { name: format!("{g}Volume"), group: g.to_string() })
            .collect();
        m.normalized()
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::default().struct_names(false);
        let body = ron::ser::to_string_pretty(self, config).unwrap_or_default();
        format!(
            "// An Audio Mixer (Window > Audio > Audio Mixer): groups, snapshots and exposed parameters.\n\
             // A sound plays through a group when its AudioSource3d's output is \"<this file>#<group>\".\n{body}\n"
        )
    }

    /// Read a file; every snapshot then lists every group (a missing one at
    /// 0 dB) and nothing else.
    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str::<Self>(text).map(Self::normalized).map_err(|e| e.to_string())
    }

    /// Every snapshot lists every group (a missing one at 0 dB, Unity's
    /// fader default) and no group that doesn't exist.
    pub fn normalized(mut self) -> Self {
        let names = self.group_names();
        for s in &mut self.snapshots {
            s.volumes.retain(|g, _| names.contains(g));
            for n in &names {
                s.volumes.entry(n.clone()).or_insert(0.0);
            }
        }
        self
    }

    /// The groups in tree order.
    pub fn rows(&self) -> Vec<GroupRow> {
        let mut out = Vec::new();
        rows(&self.master, None, 0, &mut out);
        out
    }

    pub fn group_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        subtree_names(&self.master, &mut out);
        out
    }

    pub fn group(&self, name: &str) -> Option<&MixerGroup> {
        find(&self.master, name)
    }

    fn group_mut(&mut self, name: &str) -> Option<&mut MixerGroup> {
        find_mut(&mut self.master, name)
    }

    /// The group `name`, its parent, ... up to Master (empty: no such group).
    pub fn chain(&self, name: &str) -> Vec<&MixerGroup> {
        let rows = self.rows();
        let mut out = Vec::new();
        let mut at = Some(name.to_string());
        while let Some(n) = at {
            let Some(row) = rows.iter().find(|r| r.name == n) else { break };
            if let Some(g) = self.group(&n) {
                out.push(g);
            }
            at = row.parent.clone();
        }
        out
    }

    pub fn snapshot(&self, name: &str) -> Option<&MixerSnapshot> {
        self.snapshots.iter().find(|s| s.name == name)
    }

    /// A group's volume in a snapshot (dB). A group a snapshot doesn't list
    /// is at 0 dB, as [`AudioMixer::normalized`] fills it in.
    pub fn snapshot_db(&self, snapshot: &str, group: &str) -> f32 {
        self.snapshot(snapshot).and_then(|s| s.volumes.get(group)).copied().unwrap_or(0.0)
    }

    pub fn exposed_param(&self, name: &str) -> Option<&ExposedParam> {
        self.exposed.iter().find(|e| e.name == name)
    }

    /// Each group's gain (a factor) for the volumes `db` (group -> dB): the
    /// group's and its parents' volumes multiplied, 0 when one of them is
    /// muted or when the mixer has a soloed group that neither it nor a
    /// parent is.
    pub fn gains(&self, db: &BTreeMap<String, f32>) -> BTreeMap<String, f32> {
        let rows = self.rows();
        let any_solo = rows.iter().any(|r| self.group(&r.name).is_some_and(|g| g.solo));
        rows.iter()
            .map(|r| {
                let chain = self.chain(&r.name);
                let silent = chain.iter().any(|g| g.mute) || (any_solo && !chain.iter().any(|g| g.solo));
                let gain: f32 = if silent {
                    0.0
                } else {
                    chain.iter().filter(|g| !g.bypass).map(|g| db.get(&g.name).map_or(1.0, |v| db_to_gain(*v))).product::<f32>()
                };
                (r.name.clone(), gain)
            })
            .collect()
    }

    /// What is wrong with the file (empty = nothing).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let names = self.group_names();
        let mut seen = BTreeSet::new();
        for n in &names {
            if n.trim().is_empty() || n.contains('#') {
                out.push(format!("group name '{n}' is empty or has a '#'"));
            }
            if !seen.insert(n.as_str()) {
                out.push(format!("two groups are named '{n}'"));
            }
        }
        if self.snapshots.is_empty() {
            out.push("a mixer needs a snapshot".into());
        }
        let mut snaps = BTreeSet::new();
        for s in &self.snapshots {
            if !snaps.insert(s.name.as_str()) {
                out.push(format!("two snapshots are named '{}'", s.name));
            }
            for (g, db) in &s.volumes {
                if check_db(*db).is_err() {
                    out.push(format!("snapshot '{}': {g} at {db} dB is outside {MIN_DB}..{MAX_DB}", s.name));
                }
            }
        }
        if self.snapshot(&self.start_snapshot).is_none() {
            out.push(format!("the start snapshot '{}' is not one of the snapshots", self.start_snapshot));
        }
        let mut params = BTreeSet::new();
        for e in &self.exposed {
            if !params.insert(e.name.as_str()) {
                out.push(format!("two exposed parameters are named '{}'", e.name));
            }
            if self.group(&e.group).is_none() {
                out.push(format!("exposed parameter '{}' names no group ('{}')", e.name, e.group));
            }
        }
        out
    }

    /// Apply one edit (nothing changes when it fails).
    pub fn apply(&mut self, op: &MixerOp) -> Result<(), String> {
        match op {
            MixerOp::AddGroup { name, parent } => {
                let name = valid_name(name, "group")?;
                if self.group(&name).is_some() {
                    return Err(format!("there is a group named '{name}' already"));
                }
                let parent = parent.clone().unwrap_or_else(|| self.master.name.clone());
                let p = self.group_mut(&parent).ok_or_else(|| format!("no group named '{parent}'"))?;
                p.children.push(MixerGroup::new(&name));
                for s in &mut self.snapshots {
                    s.volumes.insert(name.clone(), 0.0);
                }
            }
            MixerOp::RemoveGroup { name } => {
                if *name == self.master.name {
                    return Err(format!("the {name} group can't be removed"));
                }
                let removed = take(&mut self.master, name).ok_or_else(|| format!("no group named '{name}'"))?;
                let mut gone = Vec::new();
                subtree_names(&removed, &mut gone);
                for s in &mut self.snapshots {
                    s.volumes.retain(|g, _| !gone.contains(g));
                }
                self.exposed.retain(|e| !gone.contains(&e.group));
            }
            MixerOp::RenameGroup { name, new_name } => {
                let new_name = valid_name(new_name, "group")?;
                if new_name == *name {
                    return Ok(());
                }
                if self.group(&new_name).is_some() {
                    return Err(format!("there is a group named '{new_name}' already"));
                }
                let g = self.group_mut(name).ok_or_else(|| format!("no group named '{name}'"))?;
                g.name = new_name.clone();
                for s in &mut self.snapshots {
                    if let Some(db) = s.volumes.remove(name) {
                        s.volumes.insert(new_name.clone(), db);
                    }
                }
                for e in self.exposed.iter_mut().filter(|e| e.group == *name) {
                    e.group = new_name.clone();
                }
            }
            MixerOp::MoveGroup { name, parent } => {
                if *name == self.master.name {
                    return Err(format!("the {name} group can't move"));
                }
                let g = self.group(name).ok_or_else(|| format!("no group named '{name}'"))?;
                let mut under = Vec::new();
                subtree_names(g, &mut under);
                if under.contains(parent) {
                    return Err(format!("'{name}' can't go under '{parent}': it is '{name}' or under it"));
                }
                if self.group(parent).is_none() {
                    return Err(format!("no group named '{parent}'"));
                }
                let moved = take(&mut self.master, name).ok_or_else(|| format!("no group named '{name}'"))?;
                if let Some(p) = self.group_mut(parent) {
                    p.children.push(moved);
                }
            }
            MixerOp::SetVolume { group, db, snapshot } => {
                let db = check_db(*db)?;
                if self.group(group).is_none() {
                    return Err(format!("no group named '{group}'"));
                }
                let snap = snapshot.clone().unwrap_or_else(|| self.start_snapshot.clone());
                let s = self.snapshots.iter_mut().find(|s| s.name == snap).ok_or_else(|| format!("no snapshot named '{snap}'"))?;
                s.volumes.insert(group.clone(), db);
            }
            MixerOp::SetGroup { name, mute, solo, bypass } => {
                let g = self.group_mut(name).ok_or_else(|| format!("no group named '{name}'"))?;
                if let Some(v) = mute {
                    g.mute = *v;
                }
                if let Some(v) = solo {
                    g.solo = *v;
                }
                if let Some(v) = bypass {
                    g.bypass = *v;
                }
            }
            MixerOp::AddSnapshot { name, copy_from } => {
                let name = valid_name(name, "snapshot")?;
                if self.snapshot(&name).is_some() {
                    return Err(format!("there is a snapshot named '{name}' already"));
                }
                let from = copy_from.clone().unwrap_or_else(|| self.start_snapshot.clone());
                let volumes = self.snapshot(&from).ok_or_else(|| format!("no snapshot named '{from}'"))?.volumes.clone();
                self.snapshots.push(MixerSnapshot { name, volumes });
            }
            MixerOp::RemoveSnapshot { name } => {
                let i = self.snapshots.iter().position(|s| s.name == *name).ok_or_else(|| format!("no snapshot named '{name}'"))?;
                if self.snapshots.len() == 1 {
                    return Err("a mixer keeps at least one snapshot".into());
                }
                self.snapshots.remove(i);
                if self.start_snapshot == *name {
                    self.start_snapshot = self.snapshots[0].name.clone();
                }
            }
            MixerOp::RenameSnapshot { name, new_name } => {
                let new_name = valid_name(new_name, "snapshot")?;
                if new_name == *name {
                    return Ok(());
                }
                if self.snapshot(&new_name).is_some() {
                    return Err(format!("there is a snapshot named '{new_name}' already"));
                }
                let s = self.snapshots.iter_mut().find(|s| s.name == *name).ok_or_else(|| format!("no snapshot named '{name}'"))?;
                s.name = new_name.clone();
                if self.start_snapshot == *name {
                    self.start_snapshot = new_name;
                }
            }
            MixerOp::SetStartSnapshot { name } => {
                if self.snapshot(name).is_none() {
                    return Err(format!("no snapshot named '{name}'"));
                }
                self.start_snapshot = name.clone();
            }
            MixerOp::Expose { name, group } => {
                let name = valid_name(name, "parameter")?;
                if self.exposed_param(&name).is_some() {
                    return Err(format!("a parameter is named '{name}' already"));
                }
                if self.group(group).is_none() {
                    return Err(format!("no group named '{group}'"));
                }
                if let Some(e) = self.exposed.iter().find(|e| e.group == *group) {
                    return Err(format!("{group}'s volume is exposed as '{}' already", e.name));
                }
                self.exposed.push(ExposedParam { name, group: group.clone() });
            }
            MixerOp::Unexpose { name } => {
                let before = self.exposed.len();
                self.exposed.retain(|e| e.name != *name);
                if self.exposed.len() == before {
                    return Err(format!("no exposed parameter named '{name}'"));
                }
            }
            MixerOp::RenameExposed { name, new_name } => {
                let new_name = valid_name(new_name, "parameter")?;
                if new_name == *name {
                    return Ok(());
                }
                if self.exposed_param(&new_name).is_some() {
                    return Err(format!("a parameter is named '{new_name}' already"));
                }
                let e = self.exposed.iter_mut().find(|e| e.name == *name).ok_or_else(|| format!("no exposed parameter named '{name}'"))?;
                e.name = new_name;
            }
        }
        Ok(())
    }

    /// Apply edits in order, all or none.
    pub fn apply_all(&mut self, ops: &[MixerOp]) -> Result<(), String> {
        let mut next = self.clone();
        for (i, op) in ops.iter().enumerate() {
            next.apply(op).map_err(|e| format!("op {i} ({}): {e}", op.label()))?;
        }
        *self = next;
        Ok(())
    }
}

/// A mixer file, loaded.
#[derive(Asset, TypePath, Clone, Debug, Default)]
pub struct AudioMixerAsset(pub AudioMixer);

#[derive(Default, TypePath)]
pub struct AudioMixerLoader;

impl AssetLoader for AudioMixerLoader {
    type Asset = AudioMixerAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), load_context: &mut LoadContext<'_>) -> Result<AudioMixerAsset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
        let m = AudioMixer::from_ron(text).map_err(|e| std::io::Error::other(format!("{}: {e}", load_context.path())))?;
        Ok(AudioMixerAsset(m))
    }

    fn extensions(&self) -> &[&str] {
        &[MIXER_EXTENSION]
    }
}

// ---------------------------------------------------------------------------
// The running game
// ---------------------------------------------------------------------------

/// Where a mixer's volumes are now.
#[derive(Clone, Debug, PartialEq)]
pub enum SnapshotState {
    /// At a snapshot.
    At(String),
    /// Moving from the volumes it had when the transition started (group ->
    /// dB) to a snapshot, linearly in dB over `seconds` (Unity's TransitionTo).
    Blending { from: BTreeMap<String, f32>, to: String, elapsed: f32, seconds: f32 },
}

/// One loaded mixer while the game runs.
#[derive(Clone, Debug, PartialEq)]
pub struct MixerLive {
    /// The file's contents (the loaded asset's, copied when it changes).
    pub mixer: AudioMixer,
    pub snapshot: SnapshotState,
    /// Exposed parameters scripts set (name -> dB): they hold their group's
    /// volume whatever the snapshot says, until cleared (Unity's SetFloat /
    /// ClearFloat).
    pub overrides: BTreeMap<String, f32>,
    /// Each group's volume now (dB): the snapshot or blend, then the overrides.
    pub volumes: BTreeMap<String, f32>,
    /// Each group's gain now (a factor, its parents', mute and solo included):
    /// what the sounds routed to the group are multiplied by.
    pub gains: BTreeMap<String, f32>,
}

impl MixerLive {
    pub fn new(mixer: AudioMixer) -> Self {
        let snapshot = SnapshotState::At(mixer.start_snapshot.clone());
        let mut live = Self { mixer, snapshot, overrides: BTreeMap::new(), volumes: BTreeMap::new(), gains: BTreeMap::new() };
        live.recompute();
        live
    }

    /// The snapshot it is at or moving to.
    pub fn target_snapshot(&self) -> &str {
        match &self.snapshot {
            SnapshotState::At(s) => s,
            SnapshotState::Blending { to, .. } => to,
        }
    }

    /// How far a transition is (0..1), None when at a snapshot.
    pub fn blend_progress(&self) -> Option<f32> {
        match &self.snapshot {
            SnapshotState::At(_) => None,
            SnapshotState::Blending { elapsed, seconds, .. } => Some((elapsed / seconds).clamp(0.0, 1.0)),
        }
    }

    /// The file changed (an edit, a reload): keep the snapshot and the
    /// parameters that still exist.
    pub fn set_mixer(&mut self, mixer: AudioMixer) {
        if mixer.snapshot(self.target_snapshot()).is_none() {
            self.snapshot = SnapshotState::At(mixer.start_snapshot.clone());
        }
        self.overrides.retain(|name, _| mixer.exposed_param(name).is_some());
        self.mixer = mixer;
        self.recompute();
    }

    /// The snapshot's (or the blend's) volumes, without the overrides.
    pub fn snapshot_volumes(&self) -> BTreeMap<String, f32> {
        let names = self.mixer.group_names();
        match &self.snapshot {
            SnapshotState::At(s) => names.into_iter().map(|g| (g.clone(), self.mixer.snapshot_db(s, &g))).collect(),
            SnapshotState::Blending { from, to, elapsed, seconds } => {
                let t = (elapsed / seconds).clamp(0.0, 1.0);
                names
                    .into_iter()
                    .map(|g| {
                        let end = self.mixer.snapshot_db(to, &g);
                        // A group added during the transition starts where it ends.
                        let start = from.get(&g).copied().unwrap_or(end);
                        (g, start + (end - start) * t)
                    })
                    .collect()
            }
        }
    }

    pub fn recompute(&mut self) {
        let mut volumes = self.snapshot_volumes();
        for e in &self.mixer.exposed {
            if let Some(db) = self.overrides.get(&e.name) {
                volumes.insert(e.group.clone(), *db);
            }
        }
        self.gains = self.mixer.gains(&volumes);
        self.volumes = volumes;
    }

    /// Start moving to `snapshot` (at once when `seconds` is 0). False: no
    /// such snapshot.
    pub fn transition_to(&mut self, snapshot: &str, seconds: f32) -> bool {
        if self.mixer.snapshot(snapshot).is_none() {
            return false;
        }
        self.snapshot = if seconds > 0.0 && seconds.is_finite() {
            SnapshotState::Blending { from: self.snapshot_volumes(), to: snapshot.to_string(), elapsed: 0.0, seconds }
        } else {
            SnapshotState::At(snapshot.to_string())
        };
        self.recompute();
        true
    }

    /// A transition goes on by `dt` seconds (it ends at its snapshot).
    pub fn tick(&mut self, dt: f32) {
        let done = match &mut self.snapshot {
            SnapshotState::At(_) => return,
            SnapshotState::Blending { elapsed, seconds, to, .. } => {
                *elapsed += dt;
                (*elapsed >= *seconds).then(|| to.clone())
            }
        };
        if let Some(to) = done {
            self.snapshot = SnapshotState::At(to);
        }
        self.recompute();
    }

    /// Back to the start snapshot without overrides (Stop).
    pub fn reset(&mut self) {
        self.snapshot = SnapshotState::At(self.mixer.start_snapshot.clone());
        self.overrides.clear();
        self.recompute();
    }

    /// An exposed parameter's value now (dB).
    pub fn param_db(&self, name: &str) -> Option<f32> {
        let e = self.mixer.exposed_param(name)?;
        self.volumes.get(&e.group).copied()
    }
}

/// What a source routed to a mixer group plays at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OutputGain {
    /// No output: the sound plays without a mixer.
    NoMixer,
    /// The mixer is still loading: the sound waits silent (its volume is set
    /// when the mixer arrives, [`MixerGainsChanged`]).
    Loading,
    /// The mixer file could not be read, or has no such group: the sound
    /// plays without a mixer.
    Missing,
    /// The group's gain.
    Gain(f32),
}

/// Ask the running mixers for something (scripts' `mixer_set`,
/// `mixer_clear`, `mixer_transition`; the editor). Applied in PostUpdate.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct MixerRequest {
    /// The mixer file; None = every loaded mixer that has the parameter or snapshot.
    pub mixer: Option<String>,
    pub action: MixerAction,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MixerAction {
    /// An exposed parameter's value in dB (clamped to [`MIN_DB`]..[`MAX_DB`],
    /// Unity's range).
    SetParam { name: String, db: f32 },
    /// The parameter follows the snapshots again.
    ClearParam { name: String },
    /// Move to a snapshot over `seconds`.
    TransitionTo { snapshot: String, seconds: f32 },
}

/// A mixer's gains changed (loaded, edited, a parameter set, a transition,
/// Stop): the sounds routed to it take their new volume.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct MixerGainsChanged {
    /// The mixer file (normalized path).
    pub mixer: String,
}

/// The loaded mixers and their live state.
#[derive(Resource, Default)]
pub struct AudioMixers {
    handles: HashMap<String, Handle<AudioMixerAsset>>,
    live: BTreeMap<String, MixerLive>,
    /// Mixer files that could not be loaded, and why.
    failed: BTreeMap<String, String>,
}

impl AudioMixers {
    /// Load a mixer file (kept loaded); its live state comes when it arrives.
    pub fn load(&mut self, server: &AssetServer, path: &str) -> Handle<AudioMixerAsset> {
        let path = normalize_path(path);
        self.handles.entry(path.clone()).or_insert_with(|| server.load(path)).clone()
    }

    pub fn handle(&self, path: &str) -> Option<&Handle<AudioMixerAsset>> {
        self.handles.get(&normalize_path(path))
    }

    fn path_of(&self, id: AssetId<AudioMixerAsset>) -> Option<String> {
        self.handles.iter().find(|(_, h)| h.id() == id).map(|(p, _)| p.clone())
    }

    pub fn live(&self, path: &str) -> Option<&MixerLive> {
        self.live.get(&normalize_path(path))
    }

    /// Why a mixer file could not be loaded.
    pub fn load_error(&self, path: &str) -> Option<&str> {
        self.failed.get(&normalize_path(path)).map(String::as_str)
    }

    /// The loaded mixers (path, live state), by path.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &MixerLive)> {
        self.live.iter().map(|(p, l)| (p.as_str(), l))
    }

    /// A loaded (or edited) mixer's contents: its live state takes them.
    pub fn adopt(&mut self, path: &str, mixer: AudioMixer) {
        let path = normalize_path(path);
        self.failed.remove(&path);
        match self.live.get_mut(&path) {
            Some(l) => l.set_mixer(mixer),
            None => {
                self.live.insert(path, MixerLive::new(mixer));
            }
        }
    }

    /// What a source with this `output` plays at.
    pub fn output_gain(&self, output: &str) -> OutputGain {
        let Some((path, group)) = split_output(output) else { return OutputGain::NoMixer };
        let path = normalize_path(path);
        match self.live.get(&path) {
            Some(l) => l.gains.get(group).map_or(OutputGain::Missing, |g| OutputGain::Gain(*g)),
            None if self.failed.contains_key(&path) || !self.handles.contains_key(&path) => OutputGain::Missing,
            None => OutputGain::Loading,
        }
    }

    /// Every exposed parameter's value now (name -> dB; the first mixer's
    /// when several expose the same name).
    pub fn exposed_values(&self) -> BTreeMap<String, f32> {
        let mut out = BTreeMap::new();
        for l in self.live.values() {
            for e in &l.mixer.exposed {
                if let Some(db) = l.param_db(&e.name) {
                    out.entry(e.name.clone()).or_insert(db);
                }
            }
        }
        out
    }

    /// Every snapshot name of the loaded mixers.
    pub fn snapshot_names(&self) -> BTreeSet<String> {
        self.live.values().flat_map(|l| l.mixer.snapshots.iter().map(|s| s.name.clone())).collect()
    }

    /// An exposed parameter's value now in dB (the first loaded mixer's
    /// that exposes it).
    pub fn param_db(&self, name: &str) -> Option<f32> {
        self.live.values().find_map(|l| l.param_db(name))
    }

    /// Whether some loaded mixer would take this action, with the scripts'
    /// rules and messages (Rhai's `known_param`): the parameter must be
    /// exposed, the snapshot must exist; the error names what there is.
    pub fn check_action(&self, action: &MixerAction) -> Result<(), String> {
        match action {
            MixerAction::SetParam { name, .. } | MixerAction::ClearParam { name } => {
                if self.live.values().any(|l| l.mixer.exposed_param(name).is_some()) {
                    return Ok(());
                }
                let names: BTreeSet<&str> =
                    self.live.values().flat_map(|l| l.mixer.exposed.iter().map(|e| e.name.as_str())).collect();
                let has = if names.is_empty() {
                    "none (Audio Mixer window > Exposed Parameters)".to_string()
                } else {
                    names.into_iter().collect::<Vec<_>>().join(", ")
                };
                Err(format!("no Audio Mixer exposes a parameter named '{name}'; exposed: {has}"))
            }
            MixerAction::TransitionTo { snapshot, .. } => {
                if self.live.values().any(|l| l.mixer.snapshot(snapshot).is_some()) {
                    return Ok(());
                }
                let names: Vec<String> = self.snapshot_names().into_iter().collect();
                Err(format!("no Audio Mixer has a snapshot named '{snapshot}'; snapshots: {}", names.join(", ")))
            }
        }
    }

    /// Do a request; returns the mixers it changed (an error when none has
    /// the parameter or snapshot).
    pub fn request(&mut self, r: &MixerRequest) -> Result<Vec<String>, String> {
        let only = r.mixer.as_deref().map(normalize_path);
        if let Some(p) = &only
            && !self.live.contains_key(p)
        {
            return Err(format!("the mixer {p} is not loaded"));
        }
        let mut changed = Vec::new();
        for (path, l) in self.live.iter_mut().filter(|(p, _)| only.as_ref().is_none_or(|o| o == *p)) {
            let done = match &r.action {
                MixerAction::SetParam { name, db } => {
                    let has = l.mixer.exposed_param(name).is_some();
                    if has {
                        let db = if db.is_finite() { db.clamp(MIN_DB, MAX_DB) } else { MIN_DB };
                        l.overrides.insert(name.clone(), db);
                        l.recompute();
                    }
                    has
                }
                MixerAction::ClearParam { name } => {
                    let has = l.mixer.exposed_param(name).is_some();
                    if l.overrides.remove(name).is_some() {
                        l.recompute();
                    }
                    has
                }
                MixerAction::TransitionTo { snapshot, seconds } => l.transition_to(snapshot, *seconds),
            };
            if done {
                changed.push(path.clone());
            }
        }
        if changed.is_empty() {
            return Err(match &r.action {
                MixerAction::SetParam { name, .. } | MixerAction::ClearParam { name } => {
                    format!("no loaded mixer exposes a parameter named '{name}'")
                }
                MixerAction::TransitionTo { snapshot, .. } => format!("no loaded mixer has a snapshot named '{snapshot}'"),
            });
        }
        Ok(changed)
    }

    /// Transitions go on by `dt`; returns the mixers that moved.
    pub fn tick(&mut self, dt: f32) -> Vec<String> {
        let mut out = Vec::new();
        for (path, l) in &mut self.live {
            if matches!(l.snapshot, SnapshotState::Blending { .. }) {
                l.tick(dt);
                out.push(path.clone());
            }
        }
        out
    }

    pub fn any_blending(&self) -> bool {
        self.live.values().any(|l| matches!(l.snapshot, SnapshotState::Blending { .. }))
    }

    /// Every mixer back to its start snapshot, overrides cleared; returns
    /// the ones that changed.
    pub fn reset_all(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for (path, l) in &mut self.live {
            let before = (l.snapshot.clone(), l.overrides.clone());
            l.reset();
            if before != (l.snapshot.clone(), l.overrides.clone()) {
                out.push(path.clone());
            }
        }
        out
    }
}

/// The Audio Mixers for game code (Unity's `AudioMixer.SetFloat` /
/// `GetFloat` / `ClearFloat`, `AudioMixerSnapshot.TransitionTo`; the Rhai
/// `mixer_set` / `mixer_get` / `mixer_clear` / `mixer_transition`):
///
/// ```ignore
/// fn mute_music(keys: Res<ButtonInput<KeyCode>>, mut mixer: Mixer) {
///     if keys.just_pressed(KeyCode::KeyM) {
///         mixer.set("MusicVolume", MIN_DB);        // -80 dB: silent
///     }
///     if keys.just_pressed(KeyCode::KeyQ) {
///         mixer.transition_to("Quiet", 1.0);       // blend over a second
///     }
/// }
/// ```
///
/// Every loaded mixer that exposes the parameter (has the snapshot) takes
/// it, in `PostUpdate` of the same frame ([`MixerSystems`]); [`Mixer::get`]
/// reads the values as of then. A parameter or snapshot no loaded mixer
/// has is logged as an error naming the ones there are, once per name, and
/// the call returns false (Unity's `SetFloat` returns false too). The
/// project's mixers load when the game starts.
#[derive(bevy::ecs::system::SystemParam)]
pub struct Mixer<'w, 's> {
    mixers: Res<'w, AudioMixers>,
    requests: MessageWriter<'w, MixerRequest>,
    reported: Local<'s, crate::report::ReportOnce>,
}

impl Mixer<'_, '_> {
    /// An exposed parameter in dB, clamped to [`MIN_DB`] (silent) ..
    /// [`MAX_DB`]; it holds until [`Self::clear`]. Whether a mixer has it.
    pub fn set(&mut self, name: &str, db: f32) -> bool {
        if db.is_nan() {
            self.reported.error(format!("Mixer::set(\"{name}\", ..): the value is not a number"));
            return false;
        }
        // Unity's range; -inf (a linear 0 turned into dB) is silent.
        let db = db.clamp(MIN_DB, MAX_DB);
        self.send(MixerAction::SetParam { name: name.to_string(), db })
    }

    /// The parameter follows the mixer's snapshots again. Whether a mixer has it.
    pub fn clear(&mut self, name: &str) -> bool {
        self.send(MixerAction::ClearParam { name: name.to_string() })
    }

    /// Blend to a snapshot over `seconds` (0: at once). Whether a mixer has it.
    pub fn transition_to(&mut self, snapshot: &str, seconds: f32) -> bool {
        let seconds = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
        self.send(MixerAction::TransitionTo { snapshot: snapshot.to_string(), seconds })
    }

    /// An exposed parameter's value now, in dB (None: no loaded mixer exposes it; reported).
    pub fn get(&self, name: &str) -> Option<f32> {
        let value = self.mixers.param_db(name);
        if value.is_none()
            && let Err(why) = self.mixers.check_action(&MixerAction::ClearParam { name: name.to_string() })
        {
            self.reported.error(why);
        }
        value
    }

    fn send(&mut self, action: MixerAction) -> bool {
        match self.mixers.check_action(&action) {
            Ok(()) => {
                self.requests.write(MixerRequest { mixer: None, action });
                true
            }
            Err(why) => {
                self.reported.error(why);
                false
            }
        }
    }
}

/// The mixer systems (PostUpdate, after Bevy's asset events). The gameplay
/// crate sets the sounds' volumes after them.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MixerSystems;

pub(crate) fn build(app: &mut App) {
    app.init_asset::<AudioMixerAsset>()
        .init_asset_loader::<AudioMixerLoader>()
        .init_resource::<AudioMixers>()
        .add_message::<MixerRequest>()
        .add_message::<MixerGainsChanged>()
        .configure_sets(PostUpdate, MixerSystems.after(AssetEventSystems))
        .add_systems(
            PostUpdate,
            (
                follow_mixer_assets,
                handle_mixer_requests,
                // A transition is a timed process: it ticks while one runs, while playing.
                tick_transitions.run_if(in_state(SimulationState::Playing)).run_if(any_blending),
            )
                .chain()
                .in_set(MixerSystems),
        )
        .add_systems(OnEnter(SimulationState::Editing), reset_mixers);
}

/// A mixer file loaded, reloaded or edited in memory: its live state takes it.
fn follow_mixer_assets(
    mut events: MessageReader<AssetEvent<AudioMixerAsset>>,
    mut failures: MessageReader<AssetLoadFailedEvent<AudioMixerAsset>>,
    assets: Res<Assets<AudioMixerAsset>>,
    mut mixers: ResMut<AudioMixers>,
    mut changed: MessageWriter<MixerGainsChanged>,
) {
    for ev in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id }) = ev else { continue };
        let Some(path) = mixers.path_of(*id) else { continue };
        let Some(asset) = assets.get(*id) else { continue };
        if mixers.live(&path).is_some_and(|l| l.mixer == asset.0) {
            continue;
        }
        mixers.adopt(&path, asset.0.clone());
        changed.write(MixerGainsChanged { mixer: path });
    }
    for f in failures.read() {
        let Some(path) = mixers.path_of(f.id) else { continue };
        warn!("audio mixer {path}: {}", f.error);
        mixers.failed.insert(path.clone(), f.error.to_string());
        changed.write(MixerGainsChanged { mixer: path });
    }
}

fn handle_mixer_requests(mut requests: MessageReader<MixerRequest>, mut mixers: ResMut<AudioMixers>, mut changed: MessageWriter<MixerGainsChanged>) {
    for r in requests.read() {
        match mixers.request(r) {
            Ok(paths) => {
                for mixer in paths {
                    changed.write(MixerGainsChanged { mixer });
                }
            }
            Err(e) => warn!(target: "script", "{e}"),
        }
    }
}

fn any_blending(mixers: Res<AudioMixers>) -> bool {
    mixers.any_blending()
}

fn tick_transitions(time: Res<Time>, mut mixers: ResMut<AudioMixers>, mut changed: MessageWriter<MixerGainsChanged>) {
    for mixer in mixers.tick(time.delta_secs()) {
        changed.write(MixerGainsChanged { mixer });
    }
}

/// Stop: every mixer back to its start snapshot, scripts' parameters cleared.
fn reset_mixers(mut mixers: ResMut<AudioMixers>, mut changed: MessageWriter<MixerGainsChanged>) {
    for mixer in mixers.reset_all() {
        changed.write(MixerGainsChanged { mixer });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn decibels_and_factors() {
        assert!(close(db_to_gain(0.0), 1.0));
        assert!(close(db_to_gain(-6.0206), 0.5));
        assert_eq!(db_to_gain(MIN_DB), 0.0);
        assert_eq!(db_to_gain(-200.0), 0.0);
        assert!(close(gain_to_db(0.5), -6.0206));
        assert_eq!(gain_to_db(0.0), MIN_DB);
        assert_eq!(split_output("audio/main.mixer.ron#SFX"), Some(("audio/main.mixer.ron", "SFX")));
        assert_eq!(split_output(" audio/main.mixer.ron # SFX "), Some(("audio/main.mixer.ron", "SFX")));
        assert_eq!(split_output(""), None);
        assert_eq!(split_output("audio/main.mixer.ron"), None);
        assert_eq!(split_output("audio/main.mixer.ron#"), None);
        assert_eq!(output_ref("audio\\main.mixer.ron", "UI"), "audio/main.mixer.ron#UI");
        assert!(is_mixer_file("audio/Main.MIXER.ron") && !is_mixer_file("audio/main.ron"));
    }

    #[test]
    fn the_file_round_trips_and_fills_missing_volumes() {
        let m = AudioMixer::starter();
        assert_eq!(m.group_names(), ["Master", "Music", "SFX", "UI", "Voice"]);
        assert!(m.problems().is_empty(), "{:?}", m.problems());
        assert_eq!(AudioMixer::from_ron(&m.to_ron()).unwrap(), m);
        // A hand-written file: a group missing from the snapshot is at 0 dB, an unknown one goes.
        let m = AudioMixer::from_ron(
            "(master: (name: \"Master\", children: [(name: \"Music\")]), snapshots: [(name: \"A\", volumes: {\"Music\": -10.0, \"Gone\": 3.0})], start_snapshot: \"A\")",
        )
        .unwrap();
        assert_eq!(m.snapshot_db("A", "Music"), -10.0);
        assert_eq!(m.snapshot("A").unwrap().volumes.get("Master"), Some(&0.0));
        assert!(!m.snapshot("A").unwrap().volumes.contains_key("Gone"));
        assert!(AudioMixer::from_ron("(master: 3)").is_err());
    }

    #[test]
    fn gains_multiply_down_the_tree_with_mute_solo_and_bypass() {
        let mut m = AudioMixer::starter();
        m.apply_all(&[
            MixerOp::AddGroup { name: "Steps".into(), parent: Some("SFX".into()) },
            MixerOp::SetVolume { group: "Master".into(), db: -6.0206, snapshot: None },
            MixerOp::SetVolume { group: "SFX".into(), db: -6.0206, snapshot: None },
        ])
        .unwrap();
        let live = MixerLive::new(m.clone());
        assert!(close(live.gains["Master"], 0.5));
        assert!(close(live.gains["SFX"], 0.25));
        assert!(close(live.gains["Steps"], 0.25), "Steps at 0 dB under SFX");
        assert!(close(live.gains["Music"], 0.5));
        // Mute SFX: it and Steps go silent.
        m.apply(&MixerOp::SetGroup { name: "SFX".into(), mute: Some(true), solo: None, bypass: None }).unwrap();
        let live = MixerLive::new(m.clone());
        assert_eq!((live.gains["SFX"], live.gains["Steps"]), (0.0, 0.0));
        assert!(close(live.gains["Music"], 0.5));
        // Solo Music: everything else is silent (Master too: only Music's path is heard).
        m.apply(&MixerOp::SetGroup { name: "SFX".into(), mute: Some(false), solo: None, bypass: None }).unwrap();
        m.apply(&MixerOp::SetGroup { name: "Music".into(), mute: None, solo: Some(true), bypass: None }).unwrap();
        let live = MixerLive::new(m.clone());
        assert!(close(live.gains["Music"], 0.5));
        assert_eq!((live.gains["SFX"], live.gains["Steps"], live.gains["UI"]), (0.0, 0.0, 0.0));
        // Solo SFX too: Steps is heard through its soloed parent.
        m.apply(&MixerOp::SetGroup { name: "SFX".into(), mute: None, solo: Some(true), bypass: None }).unwrap();
        assert!(close(MixerLive::new(m.clone()).gains["Steps"], 0.25));
        // Bypass Master: its fader is skipped.
        m.apply(&MixerOp::SetGroup { name: "Master".into(), mute: None, solo: None, bypass: Some(true) }).unwrap();
        assert!(close(MixerLive::new(m).gains["SFX"], 0.5));
    }

    #[test]
    fn edits_keep_snapshots_and_parameters_in_step() {
        let mut m = AudioMixer::starter();
        m.apply_all(&[
            MixerOp::AddSnapshot { name: "Quiet".into(), copy_from: None },
            MixerOp::SetVolume { group: "Music".into(), db: -20.0, snapshot: Some("Quiet".into()) },
            MixerOp::RenameGroup { name: "Music".into(), new_name: "Score".into() },
        ])
        .unwrap();
        assert_eq!(m.snapshot_db("Quiet", "Score"), -20.0);
        assert_eq!(m.snapshot_db("Snapshot", "Score"), 0.0);
        assert_eq!(m.exposed_param("MusicVolume").map(|e| e.group.as_str()), Some("Score"));
        // All or none: the second op fails, the first is not kept.
        let before = m.clone();
        let err = m
            .apply_all(&[MixerOp::AddGroup { name: "Amb".into(), parent: None }, MixerOp::AddGroup { name: "Amb".into(), parent: None }])
            .unwrap_err();
        assert!(err.starts_with("op 1 (Add Mixer Group)"), "{err}");
        assert_eq!(m, before);
        // Removing SFX takes what is under it, its volumes and its parameter.
        m.apply_all(&[MixerOp::AddGroup { name: "Steps".into(), parent: Some("SFX".into()) }, MixerOp::RemoveGroup { name: "SFX".into() }])
            .unwrap();
        assert!(m.group("Steps").is_none() && m.exposed_param("SFXVolume").is_none());
        assert!(!m.snapshot("Quiet").unwrap().volumes.contains_key("Steps"));
        assert!(m.apply(&MixerOp::RemoveGroup { name: "Master".into() }).is_err());
        // No loops when moving.
        m.apply(&MixerOp::AddGroup { name: "Inner".into(), parent: Some("UI".into()) }).unwrap();
        assert!(m.apply(&MixerOp::MoveGroup { name: "UI".into(), parent: "Inner".into() }).is_err());
        m.apply(&MixerOp::MoveGroup { name: "Inner".into(), parent: "Voice".into() }).unwrap();
        assert_eq!(m.chain("Inner").iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Inner", "Voice", "Master"]);
        // Snapshots: the last stays; removing the start one moves the star.
        m.apply(&MixerOp::SetStartSnapshot { name: "Quiet".into() }).unwrap();
        m.apply(&MixerOp::RemoveSnapshot { name: "Quiet".into() }).unwrap();
        assert_eq!(m.start_snapshot, "Snapshot");
        assert!(m.apply(&MixerOp::RemoveSnapshot { name: "Snapshot".into() }).is_err());
        assert!(m.apply(&MixerOp::SetVolume { group: "UI".into(), db: 30.0, snapshot: None }).is_err());
        assert!(m.apply(&MixerOp::Expose { name: "Other".into(), group: "UI".into() }).unwrap_err().contains("UIVolume"));
        assert!(m.apply(&MixerOp::AddGroup { name: "a#b".into(), parent: None }).is_err());
        assert!(m.problems().is_empty(), "{:?}", m.problems());
    }

    #[test]
    fn ops_read_from_json() {
        let op: MixerOp = serde_json::from_value(serde_json::json!({"op": "add_group", "name": "Amb", "parent": "SFX"})).unwrap();
        assert_eq!(op, MixerOp::AddGroup { name: "Amb".into(), parent: Some("SFX".into()) });
        let op: MixerOp = serde_json::from_value(serde_json::json!({"op": "set_volume", "group": "Music", "db": -3})).unwrap();
        assert_eq!(op, MixerOp::SetVolume { group: "Music".into(), db: -3.0, snapshot: None });
        let op: MixerOp = serde_json::from_value(serde_json::json!({"op": "set_group", "name": "SFX", "mute": true})).unwrap();
        assert_eq!(op, MixerOp::SetGroup { name: "SFX".into(), mute: Some(true), solo: None, bypass: None });
        assert!(serde_json::from_value::<MixerOp>(serde_json::json!({"op": "explode"})).is_err());
    }

    #[test]
    fn transitions_blend_in_decibels_and_parameters_override() {
        let mut m = AudioMixer::starter();
        m.apply_all(&[
            MixerOp::AddSnapshot { name: "Quiet".into(), copy_from: None },
            MixerOp::SetVolume { group: "Music".into(), db: -20.0, snapshot: Some("Quiet".into()) },
        ])
        .unwrap();
        let mut mixers = AudioMixers::default();
        mixers.adopt("audio/main.mixer.ron", m.clone());
        let path = "audio/main.mixer.ron".to_string();
        let to_quiet = MixerRequest { mixer: None, action: MixerAction::TransitionTo { snapshot: "Quiet".into(), seconds: 2.0 } };
        assert_eq!(mixers.request(&to_quiet).unwrap(), vec![path.clone()]);
        assert!(mixers.any_blending());
        assert_eq!(mixers.tick(1.0), vec![path.clone()]);
        assert!(close(mixers.live(&path).unwrap().volumes["Music"], -10.0), "halfway in dB");
        assert_eq!(mixers.live(&path).unwrap().blend_progress(), Some(0.5));
        mixers.tick(1.5);
        assert!(!mixers.any_blending());
        assert_eq!(mixers.live(&path).unwrap().snapshot, SnapshotState::At("Quiet".into()));
        assert!(close(mixers.live(&path).unwrap().volumes["Music"], -20.0));
        // A parameter holds its group's volume until cleared.
        let set = MixerRequest { mixer: None, action: MixerAction::SetParam { name: "MusicVolume".into(), db: -3.0 } };
        mixers.request(&set).unwrap();
        assert!(close(mixers.exposed_values()["MusicVolume"], -3.0));
        let gain = match mixers.output_gain("audio/main.mixer.ron#Music") {
            OutputGain::Gain(g) => g,
            other => panic!("{other:?}"),
        };
        assert!(close(gain, db_to_gain(-3.0)));
        mixers.request(&MixerRequest { mixer: None, action: MixerAction::ClearParam { name: "MusicVolume".into() } }).unwrap();
        assert!(close(mixers.exposed_values()["MusicVolume"], -20.0));
        // A clamped value, unknown names refused.
        mixers.request(&MixerRequest { mixer: None, action: MixerAction::SetParam { name: "SFXVolume".into(), db: f32::NEG_INFINITY } }).unwrap();
        assert_eq!(mixers.live(&path).unwrap().gains["SFX"], 0.0);
        assert!(mixers.request(&MixerRequest { mixer: None, action: MixerAction::SetParam { name: "Nope".into(), db: 0.0 } }).is_err());
        assert!(mixers.request(&MixerRequest { mixer: None, action: MixerAction::TransitionTo { snapshot: "Nope".into(), seconds: 1.0 } }).is_err());
        // Stop: the start snapshot, no overrides.
        assert_eq!(mixers.reset_all(), vec![path.clone()]);
        assert!(close(mixers.live(&path).unwrap().volumes["Music"], 0.0));
        assert_eq!(mixers.output_gain(""), OutputGain::NoMixer);
        assert_eq!(mixers.output_gain("audio/main.mixer.ron#Nope"), OutputGain::Missing);
        assert_eq!(mixers.output_gain("audio/other.mixer.ron#SFX"), OutputGain::Missing, "never asked for");
        // An edit while playing keeps the snapshot the game is at.
        mixers.request(&to_quiet).unwrap();
        mixers.tick(5.0);
        m.apply(&MixerOp::SetVolume { group: "Music".into(), db: -30.0, snapshot: Some("Quiet".into()) }).unwrap();
        mixers.adopt(&path, m);
        assert!(close(mixers.live(&path).unwrap().volumes["Music"], -30.0));
    }

    #[test]
    fn game_code_asks_the_mixer_and_hears_about_wrong_names_once() {
        use bevy::ecs::system::RunSystemOnce;
        let mut m = AudioMixer::starter();
        m.apply(&MixerOp::AddSnapshot { name: "Quiet".into(), copy_from: None }).unwrap();
        let mut mixers = AudioMixers::default();
        mixers.adopt("audio/main.mixer.ron", m);
        let mut world = World::new();
        world.insert_resource(mixers);
        world.init_resource::<Messages<MixerRequest>>();
        world
            .run_system_once(|mut mixer: Mixer| {
                assert!(mixer.set("MusicVolume", -200.0));
                assert!(mixer.clear("MusicVolume"));
                assert!(mixer.transition_to("Quiet", f32::NAN));
                assert!(!mixer.set("Nope", 0.0));
                assert!(!mixer.set("Nope", 1.0));
                assert!(!mixer.transition_to("Loud", 1.0));
                assert_eq!(mixer.get("MusicVolume"), Some(0.0), "the requests apply in PostUpdate");
                let reported = mixer.reported.reported();
                assert_eq!(reported.len(), 2, "{reported:?}");
                assert!(reported[0].contains("no Audio Mixer exposes a parameter named 'Nope'") && reported[0].contains("MusicVolume"));
                assert!(reported[1].contains("no Audio Mixer has a snapshot named 'Loud'") && reported[1].contains("Quiet"));
            })
            .unwrap();
        let sent: Vec<MixerRequest> = world.resource::<Messages<MixerRequest>>().iter_current_update_messages().cloned().collect();
        assert_eq!(
            sent,
            vec![
                MixerRequest { mixer: None, action: MixerAction::SetParam { name: "MusicVolume".into(), db: MIN_DB } },
                MixerRequest { mixer: None, action: MixerAction::ClearParam { name: "MusicVolume".into() } },
                MixerRequest { mixer: None, action: MixerAction::TransitionTo { snapshot: "Quiet".into(), seconds: 0.0 } },
            ]
        );
    }

    #[test]
    fn a_loaded_mixer_follows_its_asset_and_requests_in_an_app() {
        use bevy::asset::AssetPlugin;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::state::app::StatesPlugin));
        app.init_state::<SimulationState>();
        build(&mut app);
        let handle = {
            let mut assets = app.world_mut().resource_mut::<Assets<AudioMixerAsset>>();
            assets.add(AudioMixerAsset(AudioMixer::starter()))
        };
        // Known under a path (as `load` would make it).
        app.world_mut().resource_mut::<AudioMixers>().handles.insert("audio/main.mixer.ron".into(), handle.clone());
        app.update();
        let live = app.world().resource::<AudioMixers>().live("audio/main.mixer.ron").cloned();
        assert!(live.is_some_and(|l| l.target_snapshot() == "Snapshot"), "adopted on Added");
        app.world_mut().write_message(MixerRequest { mixer: None, action: MixerAction::SetParam { name: "UIVolume".into(), db: -80.0 } });
        app.update();
        let gain = app.world().resource::<AudioMixers>().output_gain("audio/main.mixer.ron#UI");
        assert_eq!(gain, OutputGain::Gain(0.0));
        // An in-memory edit (the editor's window) reaches the live state.
        if let Some(mut a) = app.world_mut().resource_mut::<Assets<AudioMixerAsset>>().get_mut(&handle) {
            a.0.apply(&MixerOp::SetGroup { name: "Music".into(), mute: Some(true), solo: None, bypass: None }).unwrap();
        }
        app.update();
        let gain = app.world().resource::<AudioMixers>().output_gain("audio/main.mixer.ron#Music");
        assert_eq!(gain, OutputGain::Gain(0.0));
    }
}
