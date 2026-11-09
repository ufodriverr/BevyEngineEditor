//! Playing one model's animation clips on another model: Unity's rig types
//! (Animation Type None / Generic / Humanoid) and retargeting. The gameplay
//! crate's `ModelAnimation` and `Animator`, the editor's Rig tab and its clip
//! preview all use this module, so a built game plays what the editor shows.
//!
//! **Clip references.** A clip field may name another model's clip as
//! `"<model path>#<clip name>"`, e.g. `"models/creature_wolf_corrupted.fbx#run"`
//! or `"models/Fox.glb#Run"` ([`parse_clip_ref`]). A plain name keeps meaning
//! the object's own clip. The clip name is found like an own clip
//! ([`find_clip`]: exact, any case, the part after the last `|` of an FBX
//! take, or its number). The editor stores every clip it picks as a
//! reference, also one of the object's own model, so a controller works on
//! any model (Unity's Motion names one clip asset). A reference to the very
//! model file the object shows plays its own clip directly, nothing
//! retargeted ([`own_model_clip`]).
//!
//! **How a clip plays on another skeleton.** Bevy binds a clip's curves to
//! entities by [`AnimationTargetId`], a hash of the node names from the
//! animation root (the glTF scene's top node) down to the node. A clip from
//! another file only plays when every name on that path matches, including
//! the file's own root and the armature's name. Retargeting builds a new clip
//! once, with the curves re-keyed to the target's ids, and caches it per
//! (source model, clip, target model):
//! - **Generic** ([`match_generic`]): a target node takes the source node with
//!   the same path below the skeleton root, whatever the roots are called
//!   (the skeleton roots are found by trying the first few levels and keeping
//!   the pairing that matches most nodes, or set as Root node in the Rig
//!   tab); a node that still has no partner takes the source node with the
//!   same name when that name is unique on both sides. Unmatched nodes are
//!   left alone. The curves are copied as they are (local transforms), like
//!   Unity's Generic rig.
//! - **Humanoid** ([`retarget_humanoid`]): both models have an avatar, a map
//!   from human bones (Hips, Spine, ..., fingers) to their nodes
//!   ([`auto_avatar`] fills it from common naming conventions; the Rig tab
//!   edits it). Each frame, each source bone's model-space rotation is turned
//!   into a delta from its rest pose and applied onto the target bone's rest
//!   pose in model space, so bones with other local axes and proportions
//!   work; the hips move by the source's hips motion scaled by the ratio of
//!   the hips heights. The clip is resampled at [`HUMANOID_FPS`].
//!
//! **Renamed parts.** Both kinds match the nodes as the model *files* name
//! them. A part renamed in a scene (a model instance override) keeps its
//! file name as `ModelNodeName`, and its `AnimationTargetId` was set from
//! the file's names when it spawned, so the model's own clips, Generic and
//! Humanoid retargeting all keep animating it; the new name is only a label.
//!
//! **Rig settings** ([`RigSettings`]) live in `<model path>.rig.ron` next to
//! the model (`models/char_grunt.fbx.rig.ron`, `models/Fox.glb.rig.ron`), are
//! written by the editor's Rig tab and ship with a built game. No file means
//! Generic with automatic matching.
//!
//! **FBX models** load as the GLB the editor generated for them
//! (`_imported/fbx/<id>/model.glb`). The editor keeps
//! [`FBX_INDEX_FILE`] (source path -> import id) up to date on every import;
//! it ships with the game, so a reference to `models/wolf.fbx` and the rig
//! settings of a generated GLB resolve in the built game too
//! ([`model_file`], [`model_source`]).
//!
//! **Runtime flow.** Gameplay sends a [`RetargetRequest`] (the object, the
//! reference); [`process_retarget_requests`] answers with a [`RetargetDone`]
//! when the models have loaded (it retries when a glTF finishes loading,
//! never on a timer). The editor calls [`clip_for_model`] directly.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use bevy::animation::animation_curves::{AnimatableCurve, AnimatableKeyframeCurve, AnimatedField};
use bevy::animation::{AnimatedBy, AnimationTargetId, animated_field};
use bevy::asset::{AssetLoadFailedEvent, LoadState};
use bevy::ecs::message::{MessageCursor, Messages};
use bevy::gltf::{Gltf, GltfNode};
use bevy::prelude::*;
use bevy::world_serialization::WorldAssetRoot;
use serde::{Deserialize, Serialize};

use crate::GltfModel;

// ---------------------------------------------------------------------------
// Clip references
// ---------------------------------------------------------------------------

/// What a clip field names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipRef<'a> {
    /// A clip of the object's own model: its name or number ("" = the first).
    Own(&'a str),
    /// `"<model path>#<clip name>"`: a clip of another model, retargeted.
    Other { model: &'a str, clip: &'a str },
}

/// A model file the editor places (`.glb`, `.gltf`, `.fbx`).
pub fn is_model_path(path: &str) -> bool {
    let l = path.trim().to_ascii_lowercase();
    l.ends_with(".glb") || l.ends_with(".gltf") || l.ends_with(".fbx")
}

/// Read a clip field: `"models/wolf.fbx#run"` names another model's clip,
/// anything else (also a `#` after something that is no model path) is the
/// object's own clip.
pub fn parse_clip_ref(text: &str) -> ClipRef<'_> {
    let text = text.trim();
    if let Some((model, clip)) = text.split_once('#') {
        let (model, clip) = (model.trim(), clip.trim());
        if is_model_path(model) && !clip.is_empty() {
            return ClipRef::Other { model, clip };
        }
    }
    ClipRef::Own(text)
}

/// The clip field text for another model's clip.
pub fn clip_ref(model: &str, clip: &str) -> String {
    format!("{}#{}", normalize(model), clip.trim())
}

/// Which of a model's clip `names` a clip field means: the same name, the
/// name in any case, the part after the last `|` (Blender's FBX takes are
/// "Armature|Run": "Run" finds them), else its number in the file.
pub fn find_clip(names: &[&str], clip: &str) -> Option<usize> {
    let clip = clip.trim();
    names
        .iter()
        .position(|n| *n == clip)
        .or_else(|| names.iter().position(|n| n.eq_ignore_ascii_case(clip)))
        .or_else(|| names.iter().position(|n| n.rsplit('|').next().is_some_and(|last| last.eq_ignore_ascii_case(clip))))
        .or_else(|| clip.parse::<usize>().ok().filter(|i| *i < names.len()))
}

/// A model's clips in file order: (name, clip).
pub fn gltf_clips(gltf: &Gltf) -> Vec<(String, Handle<AnimationClip>)> {
    gltf.animations
        .iter()
        .map(|h| {
            let name = gltf.named_animations.iter().find(|(_, nh)| *nh == h).map(|(n, _)| n.to_string()).unwrap_or_default();
            (name, h.clone())
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Model files: FBX sources and their generated GLBs
// ---------------------------------------------------------------------------

/// Where the editor writes the GLBs it imports FBX models into (under assets/).
pub const GENERATED_FBX_DIR: &str = "_imported/fbx";
/// FBX source path -> import id, kept by the editor, shipped with builds.
pub const FBX_INDEX_FILE: &str = "_imported/fbx/index.ron";

/// The generated GLB of an FBX import id, relative to assets/ (the editor's
/// `model_import::generated_path` writes the same path).
pub fn generated_fbx_glb(id: &str) -> String {
    format!("{GENERATED_FBX_DIR}/{id}/model.glb")
}

fn normalize(path: &str) -> String {
    path.trim().replace('\\', "/").trim_start_matches("./").to_string()
}

fn is_fbx(path: &str) -> bool {
    path.trim().to_ascii_lowercase().ends_with(".fbx")
}

/// [`FBX_INDEX_FILE`]: which import id each FBX under assets/ has.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct FbxIndex {
    /// FBX path (relative to assets/) -> import id.
    pub models: BTreeMap<String, String>,
}

impl FbxIndex {
    /// The index in `assets` (empty when there is none yet).
    pub fn read(assets: &Path) -> Self {
        std::fs::read_to_string(assets.join(FBX_INDEX_FILE)).ok().and_then(|t| ron::from_str(&t).ok()).unwrap_or_default()
    }

    /// The generated GLB of an FBX.
    pub fn glb_for(&self, source: &str) -> Option<String> {
        self.models.get(&normalize(source)).map(|id| generated_fbx_glb(id))
    }

    /// The FBX a generated GLB came from.
    pub fn source_for(&self, glb: &str) -> Option<String> {
        let glb = normalize(glb);
        self.models.iter().find(|(_, id)| generated_fbx_glb(id) == glb).map(|(source, _)| source.clone())
    }

    /// `source` imports as `id`; another source with that id (the same FBX
    /// before a rename) is forgotten. Returns whether anything changed.
    pub fn record(&mut self, source: &str, id: &str) -> bool {
        let source = normalize(source);
        if self.models.get(&source).is_some_and(|i| i == id) && self.models.values().filter(|i| *i == id).count() == 1 {
            return false;
        }
        self.models.retain(|s, i| i != id && *s != source);
        self.models.insert(source, id.to_string());
        true
    }
}

/// The editor imported the FBX at `source` (relative to assets/) as `id`:
/// keep [`FBX_INDEX_FILE`] up to date (written only when it changes).
pub fn record_fbx_import(assets: &Path, source: &str, id: &str) -> Result<(), String> {
    let mut index = FbxIndex::read(assets);
    if !index.record(source, id) {
        return Ok(());
    }
    let path = assets.join(FBX_INDEX_FILE);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    }
    let text = ron::ser::to_string_pretty(&index, ron::ser::PrettyConfig::default()).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("can't write {}: {e}", path.display()))
}

/// The import id in an FBX's editor sidecar (`<fbx>.import.ron`), read
/// directly when the index doesn't know the FBX yet (editor only: builds
/// don't ship sidecars).
fn sidecar_import_id(assets: &Path, source: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Sidecar {
        id: String,
    }
    let text = std::fs::read_to_string(assets.join(format!("{source}.import.ron"))).ok()?;
    ron::from_str::<Sidecar>(&text).ok().map(|s| s.id)
}

/// The file Bevy loads for a model path: a GLB / glTF as it is, an FBX as
/// its generated GLB.
pub fn model_file(assets: Option<&Path>, path: &str) -> Result<String, String> {
    let path = normalize(path);
    if !is_fbx(&path) {
        return Ok(path);
    }
    let assets = assets.ok_or_else(|| format!("{path}: FBX models need the project's assets folder"))?;
    FbxIndex::read(assets)
        .glb_for(&path)
        .or_else(|| sidecar_import_id(assets, &path).map(|id| generated_fbx_glb(&id)))
        .ok_or_else(|| format!("{path} has not been imported (open the project in the editor once)"))
}

/// The model path a user sees for a loaded file: the FBX a generated GLB
/// was imported from, else the same path. Rig settings are stored by it.
pub fn model_source(assets: Option<&Path>, file: &str) -> String {
    let file = normalize(file);
    if file.starts_with(&format!("{GENERATED_FBX_DIR}/"))
        && let Some(source) = assets.and_then(|a| FbxIndex::read(a).source_for(&file))
    {
        return source;
    }
    file
}

/// Whether a reference's model (`"models/wolf.fbx"`, as the user sees it)
/// is the model file an object shows (its `GltfModel` path: a GLB / glTF,
/// or an FBX's generated GLB). Both sides go through [`model_file`].
pub fn names_model_file(assets: Option<&Path>, reference_model: &str, object_model: &str) -> bool {
    let file = |p: &str| model_file(assets, p).unwrap_or_else(|_| normalize(p));
    let object = file(object_model);
    !object.is_empty() && file(reference_model) == object
}

/// The short-circuit for a clip reference to the object's own model
/// (`"models/wolf.fbx#run"` on an object showing `models/wolf.fbx`): the
/// clip name to play from its own clips, directly. None for a plain name
/// (already an own clip) and for another model's clip (retargeted).
pub fn own_model_clip<'a>(reference: &'a str, assets: Option<&Path>, object_model: &str) -> Option<&'a str> {
    match parse_clip_ref(reference) {
        ClipRef::Other { model, clip } if names_model_file(assets, model, object_model) => Some(clip),
        _ => None,
    }
}

/// The project's assets folder, for the files Bevy's asset server doesn't
/// load (rig settings, the FBX index). The gameplay plugin inserts it.
#[derive(Resource, Clone, Debug)]
pub struct ModelAssetsDir(pub PathBuf);

fn assets_dir(world: &World) -> Option<PathBuf> {
    world.get_resource::<ModelAssetsDir>().map(|d| d.0.clone())
}

// ---------------------------------------------------------------------------
// Rig settings
// ---------------------------------------------------------------------------

/// Rig settings files end with this, after the model's own file name.
pub const RIG_SUFFIX: &str = ".rig.ron";

/// `models/wolf.fbx` -> `models/wolf.fbx.rig.ron`.
pub fn rig_file_of(model: &str) -> String {
    format!("{}{RIG_SUFFIX}", normalize(model))
}

pub fn is_rig_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(RIG_SUFFIX)
}

/// Unity's Animation Type (Legacy is not offered).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AnimationType {
    /// The model plays no animation.
    None,
    /// Clips play by node names (paths below the skeleton root).
    #[default]
    Generic,
    /// Clips play through human bones (an avatar), on any humanoid.
    Humanoid,
}

impl AnimationType {
    pub const ALL: [AnimationType; 3] = [AnimationType::None, AnimationType::Generic, AnimationType::Humanoid];

    pub fn label(self) -> &'static str {
        match self {
            AnimationType::None => "None",
            AnimationType::Generic => "Generic",
            AnimationType::Humanoid => "Humanoid",
        }
    }
}

/// Unity's Avatar Definition.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub enum AvatarSource {
    /// This model's own bone map ([`RigSettings::human_bones`]; empty = found
    /// from the bone names).
    #[default]
    CreateFromThisModel,
    /// Another model's bone map (a model path; its rig settings must have one).
    CopyFromOther(String),
}

/// A model's rig settings (`<model>.rig.ron`).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct RigSettings {
    pub animation_type: AnimationType,
    /// Generic: the node the skeleton hangs from (e.g. the armature). Empty:
    /// found automatically.
    pub root_node: String,
    /// Humanoid: where the bone map comes from.
    pub avatar: AvatarSource,
    /// Humanoid: human bone -> node name. Empty: found from the node names
    /// ([`auto_avatar`]) when used.
    #[serde(with = "bone_list")]
    pub human_bones: BTreeMap<HumanBone, String>,
}

/// The bone map is saved as a list of `(Bone, "node")` pairs.
mod bone_list {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(map: &BTreeMap<HumanBone, String>, s: S) -> Result<S::Ok, S::Error> {
        map.iter().collect::<Vec<_>>().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<HumanBone, String>, D::Error> {
        Ok(Vec::<(HumanBone, String)>::deserialize(d)?.into_iter().collect())
    }
}

impl RigSettings {
    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }
}

/// The rig settings of `model` (its path as the user sees it, relative to
/// assets/). No file: the defaults (Generic).
pub fn read_rig(assets: Option<&Path>, model: &str) -> Result<RigSettings, String> {
    let Some(assets) = assets else { return Ok(RigSettings::default()) };
    let file = rig_file_of(model);
    match std::fs::read_to_string(assets.join(&file)) {
        Ok(text) => RigSettings::from_ron(&text).map_err(|e| format!("{file} is not valid rig settings: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RigSettings::default()),
        Err(e) => Err(format!("can't read {file}: {e}")),
    }
}

/// Save the rig settings of `model` (the editor's Rig tab ▸ Apply).
pub fn write_rig(assets: &Path, model: &str, settings: &RigSettings) -> Result<(), String> {
    let path = assets.join(rig_file_of(model));
    std::fs::write(&path, settings.to_ron()).map_err(|e| format!("can't write {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// Human bones
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finger {
    Thumb,
    Index,
    Middle,
    Ring,
    Little,
}

/// What a human bone is, without its side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyPart {
    Hips,
    Spine,
    Chest,
    UpperChest,
    Neck,
    Head,
    Shoulder,
    UpperArm,
    LowerArm,
    Hand,
    UpperLeg,
    LowerLeg,
    Foot,
    Toes,
    /// A finger's bone: 1 = proximal, 2 = intermediate, 3 = distal.
    Finger(Finger, u8),
}

macro_rules! human_bones {
    ($($bone:ident = $label:literal, $required:literal, $side:expr, $part:expr;)*) => {
        /// Unity's human bones (an avatar maps them to a model's nodes).
        #[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum HumanBone {
            $($bone,)*
        }

        impl HumanBone {
            /// Every human bone, parents before children.
            pub const ALL: &'static [HumanBone] = &[$(HumanBone::$bone,)*];

            /// Its name in the Rig tab ("Left Upper Arm").
            pub fn label(self) -> &'static str {
                match self {
                    $(HumanBone::$bone => $label,)*
                }
            }

            /// An avatar needs it (Unity's required bones).
            pub fn required(self) -> bool {
                match self {
                    $(HumanBone::$bone => $required,)*
                }
            }

            pub fn side(self) -> Option<Side> {
                match self {
                    $(HumanBone::$bone => $side,)*
                }
            }

            pub fn part(self) -> BodyPart {
                match self {
                    $(HumanBone::$bone => $part,)*
                }
            }
        }
    };
}

use BodyPart as P;
use Finger as F;
const L: Option<Side> = Some(Side::Left);
const R: Option<Side> = Some(Side::Right);

human_bones! {
    Hips = "Hips", true, None, P::Hips;
    Spine = "Spine", true, None, P::Spine;
    Chest = "Chest", false, None, P::Chest;
    UpperChest = "Upper Chest", false, None, P::UpperChest;
    Neck = "Neck", false, None, P::Neck;
    Head = "Head", true, None, P::Head;
    LeftShoulder = "Left Shoulder", false, L, P::Shoulder;
    LeftUpperArm = "Left Upper Arm", true, L, P::UpperArm;
    LeftLowerArm = "Left Lower Arm", true, L, P::LowerArm;
    LeftHand = "Left Hand", true, L, P::Hand;
    RightShoulder = "Right Shoulder", false, R, P::Shoulder;
    RightUpperArm = "Right Upper Arm", true, R, P::UpperArm;
    RightLowerArm = "Right Lower Arm", true, R, P::LowerArm;
    RightHand = "Right Hand", true, R, P::Hand;
    LeftUpperLeg = "Left Upper Leg", true, L, P::UpperLeg;
    LeftLowerLeg = "Left Lower Leg", true, L, P::LowerLeg;
    LeftFoot = "Left Foot", true, L, P::Foot;
    LeftToes = "Left Toes", false, L, P::Toes;
    RightUpperLeg = "Right Upper Leg", true, R, P::UpperLeg;
    RightLowerLeg = "Right Lower Leg", true, R, P::LowerLeg;
    RightFoot = "Right Foot", true, R, P::Foot;
    RightToes = "Right Toes", false, R, P::Toes;
    LeftThumbProximal = "Left Thumb Proximal", false, L, P::Finger(F::Thumb, 1);
    LeftThumbIntermediate = "Left Thumb Intermediate", false, L, P::Finger(F::Thumb, 2);
    LeftThumbDistal = "Left Thumb Distal", false, L, P::Finger(F::Thumb, 3);
    LeftIndexProximal = "Left Index Proximal", false, L, P::Finger(F::Index, 1);
    LeftIndexIntermediate = "Left Index Intermediate", false, L, P::Finger(F::Index, 2);
    LeftIndexDistal = "Left Index Distal", false, L, P::Finger(F::Index, 3);
    LeftMiddleProximal = "Left Middle Proximal", false, L, P::Finger(F::Middle, 1);
    LeftMiddleIntermediate = "Left Middle Intermediate", false, L, P::Finger(F::Middle, 2);
    LeftMiddleDistal = "Left Middle Distal", false, L, P::Finger(F::Middle, 3);
    LeftRingProximal = "Left Ring Proximal", false, L, P::Finger(F::Ring, 1);
    LeftRingIntermediate = "Left Ring Intermediate", false, L, P::Finger(F::Ring, 2);
    LeftRingDistal = "Left Ring Distal", false, L, P::Finger(F::Ring, 3);
    LeftLittleProximal = "Left Little Proximal", false, L, P::Finger(F::Little, 1);
    LeftLittleIntermediate = "Left Little Intermediate", false, L, P::Finger(F::Little, 2);
    LeftLittleDistal = "Left Little Distal", false, L, P::Finger(F::Little, 3);
    RightThumbProximal = "Right Thumb Proximal", false, R, P::Finger(F::Thumb, 1);
    RightThumbIntermediate = "Right Thumb Intermediate", false, R, P::Finger(F::Thumb, 2);
    RightThumbDistal = "Right Thumb Distal", false, R, P::Finger(F::Thumb, 3);
    RightIndexProximal = "Right Index Proximal", false, R, P::Finger(F::Index, 1);
    RightIndexIntermediate = "Right Index Intermediate", false, R, P::Finger(F::Index, 2);
    RightIndexDistal = "Right Index Distal", false, R, P::Finger(F::Index, 3);
    RightMiddleProximal = "Right Middle Proximal", false, R, P::Finger(F::Middle, 1);
    RightMiddleIntermediate = "Right Middle Intermediate", false, R, P::Finger(F::Middle, 2);
    RightMiddleDistal = "Right Middle Distal", false, R, P::Finger(F::Middle, 3);
    RightRingProximal = "Right Ring Proximal", false, R, P::Finger(F::Ring, 1);
    RightRingIntermediate = "Right Ring Intermediate", false, R, P::Finger(F::Ring, 2);
    RightRingDistal = "Right Ring Distal", false, R, P::Finger(F::Ring, 3);
    RightLittleProximal = "Right Little Proximal", false, R, P::Finger(F::Little, 1);
    RightLittleIntermediate = "Right Little Intermediate", false, R, P::Finger(F::Little, 2);
    RightLittleDistal = "Right Little Distal", false, R, P::Finger(F::Little, 3);
}

impl HumanBone {
    /// The Rig tab's group ("Body", "Left Arm", "Right Hand"…).
    pub fn group(self) -> &'static str {
        match (self.part(), self.side()) {
            (P::Hips | P::Spine | P::Chest | P::UpperChest, _) => "Body",
            (P::Neck | P::Head, _) => "Head",
            (P::Shoulder | P::UpperArm | P::LowerArm | P::Hand, Some(Side::Left)) => "Left Arm",
            (P::Shoulder | P::UpperArm | P::LowerArm | P::Hand, _) => "Right Arm",
            (P::UpperLeg | P::LowerLeg | P::Foot | P::Toes, Some(Side::Left)) => "Left Leg",
            (P::UpperLeg | P::LowerLeg | P::Foot | P::Toes, _) => "Right Leg",
            (P::Finger(..), Some(Side::Left)) => "Left Hand",
            (P::Finger(..), _) => "Right Hand",
        }
    }
}

// ---------------------------------------------------------------------------
// Skeletons
// ---------------------------------------------------------------------------

/// A model's node tree as its glTF file has it (every node, not only bones).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skeleton {
    pub nodes: Vec<SkeletonNode>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonNode {
    pub name: String,
    pub parent: Option<usize>,
    /// The node's local transform in the file (its rest pose).
    pub rest: Transform,
    /// 0 for the scene's top nodes (the animation roots).
    pub depth: usize,
}

impl Skeleton {
    /// Add a node under `parent` (which must be added already).
    pub fn add(&mut self, name: &str, parent: Option<usize>, rest: Transform) -> usize {
        let depth = parent.map(|p| self.nodes[p].depth + 1).unwrap_or(0);
        self.nodes.push(SkeletonNode { name: name.to_string(), parent, rest, depth });
        self.nodes.len() - 1
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The first node with this name.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.name == name)
    }

    /// Names from the top node down to node `i`.
    pub fn path(&self, i: usize) -> Vec<&str> {
        let mut out = Vec::with_capacity(self.nodes[i].depth + 1);
        let mut at = Some(i);
        while let Some(n) = at {
            out.push(self.nodes[n].name.as_str());
            at = self.nodes[n].parent;
        }
        out.reverse();
        out
    }

    /// The id Bevy's glTF loader gives node `i` (its name path from the top node).
    pub fn target_id(&self, i: usize) -> AnimationTargetId {
        AnimationTargetId::from_iter(self.path(i))
    }

    /// Whether `a` is a (strict) ancestor of `b`.
    pub fn is_ancestor(&self, a: usize, b: usize) -> bool {
        let mut at = self.nodes[b].parent;
        while let Some(p) = at {
            if p == a {
                return true;
            }
            at = self.nodes[p].parent;
        }
        false
    }

    /// Node indices, parents before children.
    pub fn depth_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.nodes.len()).collect();
        order.sort_by_key(|i| self.nodes[*i].depth);
        order
    }

    /// Model-space transforms for these local transforms (one per node).
    pub fn globals(&self, locals: &[Transform], order: &[usize]) -> Vec<Transform> {
        let mut out = locals.to_vec();
        for &i in order {
            if let Some(p) = self.nodes[i].parent {
                out[i] = out[p].mul_transform(locals[i]);
            }
        }
        out
    }

    pub fn rest_locals(&self) -> Vec<Transform> {
        self.nodes.iter().map(|n| n.rest).collect()
    }

    /// The node tree of a loaded glTF (None while its nodes are not loaded).
    pub fn from_gltf(gltf: &Gltf, nodes: &Assets<GltfNode>) -> Option<Skeleton> {
        let loaded: Vec<&GltfNode> = gltf.nodes.iter().map(|h| nodes.get(h)).collect::<Option<_>>()?;
        let position: HashMap<usize, usize> = loaded.iter().enumerate().map(|(i, n)| (n.index, i)).collect();
        let mut parent: Vec<Option<usize>> = vec![None; loaded.len()];
        for (i, node) in loaded.iter().enumerate() {
            for child in &node.children {
                if let Some(c) = nodes.get(child).and_then(|c| position.get(&c.index)) {
                    parent[*c] = Some(i);
                }
            }
        }
        let mut depth: Vec<Option<usize>> = vec![None; loaded.len()];
        fn depth_of(i: usize, parent: &[Option<usize>], depth: &mut [Option<usize>], guard: usize) -> usize {
            if let Some(d) = depth[i] {
                return d;
            }
            let d = match parent[i] {
                Some(p) if guard < parent.len() => depth_of(p, parent, depth, guard + 1) + 1,
                _ => 0,
            };
            depth[i] = Some(d);
            d
        }
        let nodes_out = (0..loaded.len())
            .map(|i| SkeletonNode {
                name: loaded[i].name.clone(),
                parent: parent[i],
                rest: loaded[i].transform,
                depth: depth_of(i, &parent, &mut depth, 0),
            })
            .collect();
        Some(Skeleton { nodes: nodes_out })
    }
}

// ---------------------------------------------------------------------------
// Generic matching
// ---------------------------------------------------------------------------

/// Skeleton roots are looked for in the first levels below the top node.
const MAX_ROOT_DEPTH: usize = 4;

/// Where paths are measured from: a depth (any node there), or one node.
#[derive(Clone, Copy, Debug)]
struct Frame {
    depth: usize,
    root: Option<usize>,
}

fn frames(sk: &Skeleton, root_node: &str) -> Vec<Frame> {
    let root_node = root_node.trim();
    if !root_node.is_empty()
        && let Some(r) = sk.find(root_node)
    {
        return vec![Frame { depth: sk.nodes[r].depth, root: Some(r) }];
    }
    let deepest = sk.nodes.iter().map(|n| n.depth).max().unwrap_or(0).min(MAX_ROOT_DEPTH);
    (0..=deepest).map(|depth| Frame { depth, root: None }).collect()
}

/// Node `i`'s names below the frame's root (None: not below it).
fn relative_path<'a>(sk: &'a Skeleton, i: usize, frame: Frame) -> Option<Vec<&'a str>> {
    if sk.nodes[i].depth <= frame.depth || frame.root.is_some_and(|r| !sk.is_ancestor(r, i)) {
        return None;
    }
    Some(sk.path(i).split_off(frame.depth + 1))
}

/// Nodes with the same relative path on both sides (paths that are not
/// unique on a side are skipped). (target, source) pairs.
fn path_pairs(source: &Skeleton, target: &Skeleton, fs: Frame, ft: Frame) -> Vec<(usize, usize)> {
    let mut sources: HashMap<Vec<&str>, Option<usize>> = HashMap::new();
    for s in 0..source.len() {
        if let Some(p) = relative_path(source, s, fs) {
            sources.entry(p).and_modify(|v| *v = None).or_insert(Some(s));
        }
    }
    let mut targets: HashMap<Vec<&str>, Option<usize>> = HashMap::new();
    for t in 0..target.len() {
        if let Some(p) = relative_path(target, t, ft) {
            targets.entry(p).and_modify(|v| *v = None).or_insert(Some(t));
        }
    }
    let mut pairs: Vec<(usize, usize)> = targets
        .iter()
        .filter_map(|(p, t)| match (t, sources.get(p)) {
            (Some(t), Some(Some(s))) => Some((*t, *s)),
            _ => None,
        })
        .collect();
    pairs.sort();
    pairs
}

/// Unity's Generic rig: which source node drives each target node,
/// (target, source) pairs sorted by target. A target node takes the source
/// node with the same names below the skeleton root, whatever the roots are
/// called (`*_root`: the Rig tab's Root node; empty = the levels that match
/// the most nodes); the skeleton roots pair up when their children did, the
/// top nodes when each side has one; a node left over takes the source node
/// with the same name when the name is unique on both sides.
pub fn match_generic(source: &Skeleton, target: &Skeleton, source_root: &str, target_root: &str) -> Vec<(usize, usize)> {
    let mut best: Option<((usize, std::cmp::Reverse<usize>, std::cmp::Reverse<usize>), Frame, Vec<(usize, usize)>)> = None;
    for fs in frames(source, source_root) {
        for ft in frames(target, target_root) {
            let pairs = path_pairs(source, target, fs, ft);
            let key = (pairs.len(), std::cmp::Reverse(fs.depth.abs_diff(ft.depth)), std::cmp::Reverse(fs.depth + ft.depth));
            if best.as_ref().is_none_or(|(k, ..)| key > *k) {
                best = Some((key, ft, pairs));
            }
        }
    }
    let (ft, mut pairs) = match best {
        Some((_, ft, pairs)) => (Some(ft), pairs),
        None => (None, Vec::new()),
    };
    let mut used_t: HashSet<usize> = pairs.iter().map(|p| p.0).collect();
    let mut used_s: HashSet<usize> = pairs.iter().map(|p| p.1).collect();

    // The skeleton roots: the parents of the pairs right below them.
    if let Some(ft) = ft {
        let mut votes: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        for &(t, s) in &pairs {
            if target.nodes[t].depth == ft.depth + 1
                && let (Some(pt), Some(ps)) = (target.nodes[t].parent, source.nodes[s].parent)
            {
                *votes.entry((pt, ps)).or_default() += 1;
            }
        }
        if let Some((&(pt, ps), _)) = votes.iter().max_by_key(|(k, n)| (**n, std::cmp::Reverse(**k)))
            && !used_t.contains(&pt)
            && !used_s.contains(&ps)
        {
            pairs.push((pt, ps));
            used_t.insert(pt);
            used_s.insert(ps);
        }
    }
    // The top nodes (the model roots, named after their files).
    let tops = |sk: &Skeleton| sk.nodes.iter().enumerate().filter(|(_, n)| n.parent.is_none()).map(|(i, _)| i).collect::<Vec<_>>();
    if let ([t], [s]) = (tops(target).as_slice(), tops(source).as_slice())
        && !used_t.contains(t)
        && !used_s.contains(s)
    {
        pairs.push((*t, *s));
        used_t.insert(*t);
        used_s.insert(*s);
    }
    // Same name, unique on both sides.
    fn count(sk: &Skeleton) -> HashMap<&str, usize> {
        let mut c: HashMap<&str, usize> = HashMap::new();
        for n in &sk.nodes {
            *c.entry(n.name.as_str()).or_default() += 1;
        }
        c
    }
    let (source_names, target_names) = (count(source), count(target));
    for t in 0..target.len() {
        let name = target.nodes[t].name.as_str();
        if used_t.contains(&t) || target_names.get(name) != Some(&1) || source_names.get(name) != Some(&1) {
            continue;
        }
        if let Some(s) = source.find(name)
            && !used_s.contains(&s)
        {
            pairs.push((t, s));
            used_t.insert(t);
            used_s.insert(s);
        }
    }
    pairs.sort();
    pairs
}

/// What a retarget did, for the Inspector and `editor.retarget_check`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct RetargetReport {
    /// How the clip was retargeted (the target's Animation Type).
    pub mode: AnimationType,
    /// (source node, target node) pairs that carry motion.
    pub matched: Vec<(String, String)>,
    /// Animated source nodes with no target: their motion is dropped.
    pub unmatched: Vec<String>,
}

/// The source nodes `clip` animates.
fn animated_nodes(clip: &AnimationClip, source: &Skeleton) -> Vec<usize> {
    let ids: HashMap<AnimationTargetId, usize> = (0..source.len()).map(|i| (source.target_id(i), i)).collect();
    let mut out: Vec<usize> = clip.curves().keys().filter_map(|id| ids.get(id).copied()).collect();
    out.sort();
    out
}

/// A Generic retarget: the source clip's curves, re-keyed to the target
/// nodes `pairs` (from [`match_generic`]) gives them.
pub fn retarget_generic(clip: &AnimationClip, source: &Skeleton, target: &Skeleton, pairs: &[(usize, usize)]) -> (AnimationClip, RetargetReport) {
    let target_of: HashMap<usize, usize> = pairs.iter().map(|&(t, s)| (s, t)).collect();
    let mut out = AnimationClip::default();
    let mut report = RetargetReport { mode: AnimationType::Generic, ..default() };
    for s in animated_nodes(clip, source) {
        let Some(curves) = clip.curves_for_target(source.target_id(s)) else { continue };
        match target_of.get(&s) {
            Some(&t) => {
                let id = target.target_id(t);
                for curve in curves {
                    out.add_variable_curve_to_target(id, curve.clone());
                }
                report.matched.push((source.nodes[s].name.clone(), target.nodes[t].name.clone()));
            }
            None => report.unmatched.push(source.nodes[s].name.clone()),
        }
    }
    out.set_duration(clip.duration());
    (out, report)
}

// ---------------------------------------------------------------------------
// Humanoid: avatars
// ---------------------------------------------------------------------------

/// A node name split into lowercase words: the namespace (`mixamorig:`) and
/// Rigify's `DEF-` go, camelCase / digits / separators split it.
fn name_tokens(name: &str) -> Vec<String> {
    let name = name.rsplit([':', '|']).next().unwrap_or(name);
    let lower = name.to_ascii_lowercase();
    let name = ["def-", "org-", "def_"].iter().find(|p| lower.starts_with(*p)).map(|p| &name[p.len()..]).unwrap_or(name);
    let mut out = Vec::new();
    let mut current = String::new();
    let mut prev: Option<char> = None;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            prev = None;
            continue;
        }
        if let Some(p) = prev
            && ((p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() != c.is_alphabetic()))
            && !current.is_empty()
        {
            out.push(std::mem::take(&mut current));
        }
        current.extend(c.to_lowercase());
        prev = Some(c);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Words that mark helper bones, never a human bone.
const NOT_HUMAN: &[&str] = &["end", "top", "nub", "tip", "twist", "ik", "pole", "target", "ctrl", "helper", "socket", "roll", "mch"];

/// Which human bone part a node name looks like.
fn name_part(name: &str) -> Option<(BodyPart, Option<Side>)> {
    let mut tokens = name_tokens(name);
    // 3ds Max Biped: "Bip01 L UpperArm".
    if let Some(i) = tokens.iter().position(|t| t == "bip") {
        tokens.remove(i);
        if tokens.get(i).is_some_and(|t| t.chars().all(|c| c.is_ascii_digit())) {
            tokens.remove(i);
        }
    }
    if tokens.iter().any(|t| NOT_HUMAN.contains(&t.as_str())) {
        return None;
    }
    let mut side = None;
    tokens.retain(|t| match t.as_str() {
        "l" | "left" => {
            side = Some(Side::Left);
            false
        }
        "r" | "right" => {
            side = Some(Side::Right);
            false
        }
        _ => true,
    });
    let number = tokens.iter().find_map(|t| t.parse::<u32>().ok());
    let core: String = tokens.iter().filter(|t| !t.chars().all(|c| c.is_ascii_digit())).map(String::as_str).collect();
    let part = match core.as_str() {
        "hips" | "pelvis" => P::Hips,
        "hip" if side.is_none() => P::Hips,
        "hip" => P::UpperLeg,
        "neck" => P::Neck,
        "head" => P::Head,
        "shoulder" | "clavicle" | "collar" | "collarbone" => P::Shoulder,
        "arm" | "upperarm" | "uparm" => P::UpperArm,
        "forearm" | "lowerarm" | "elbow" => P::LowerArm,
        "hand" | "wrist" => P::Hand,
        "upleg" | "upperleg" | "thigh" => P::UpperLeg,
        "leg" | "lowerleg" | "shin" | "calf" | "knee" => P::LowerLeg,
        "foot" | "ankle" => P::Foot,
        "toe" | "toes" | "toebase" | "ball" => P::Toes,
        _ => {
            let finger = [("thumb", F::Thumb), ("index", F::Index), ("middle", F::Middle), ("ring", F::Ring), ("little", F::Little), ("pinky", F::Little), ("pinkie", F::Little)]
                .iter()
                .find(|(word, _)| core.ends_with(word))
                .map(|(_, f)| *f)?;
            let n = match number {
                Some(n @ 1..=3) => n as u8,
                Some(_) => return None,
                None if tokens.iter().any(|t| t == "proximal") => 1,
                None if tokens.iter().any(|t| t == "intermediate") => 2,
                None if tokens.iter().any(|t| t == "distal") => 3,
                None => return None,
            };
            P::Finger(finger, n)
        }
    };
    Some((part, side))
}

/// An avatar found from the node names: Mixamo (`mixamorig:LeftUpLeg`),
/// Blender / Rigify (`upper_arm.L`, `thigh.R`), Unreal (`pelvis`,
/// `spine_01`, `thigh_l`), 3ds Max Biped. The spine bones between the hips
/// and the neck become Spine, Chest and Upper Chest.
pub fn auto_avatar(sk: &Skeleton) -> BTreeMap<HumanBone, String> {
    let parts: Vec<Option<(BodyPart, Option<Side>)>> = sk.nodes.iter().map(|n| name_part(&n.name)).collect();
    let mut found: BTreeMap<HumanBone, usize> = BTreeMap::new();
    for &bone in HumanBone::ALL {
        if matches!(bone.part(), P::Spine | P::Chest | P::UpperChest) {
            continue;
        }
        let want = Some((bone.part(), bone.side()));
        if let Some(i) = (0..sk.len()).filter(|i| parts[*i] == want).min_by_key(|i| (sk.nodes[*i].depth, *i)) {
            found.insert(bone, i);
        }
    }
    // No hips by name: the node both legs hang from.
    if !found.contains_key(&HumanBone::Hips)
        && let (Some(&l), Some(&r)) = (found.get(&HumanBone::LeftUpperLeg), found.get(&HumanBone::RightUpperLeg))
    {
        let mut at = sk.nodes[l].parent;
        while let Some(a) = at {
            if sk.is_ancestor(a, r) {
                found.insert(HumanBone::Hips, a);
                break;
            }
            at = sk.nodes[a].parent;
        }
    }
    // The spine: what lies between the hips and the neck (or head).
    if let Some(&hips) = found.get(&HumanBone::Hips)
        && let Some(&top) = found.get(&HumanBone::Neck).or(found.get(&HumanBone::Head))
        && sk.is_ancestor(hips, top)
    {
        let mut chain = Vec::new();
        let mut at = sk.nodes[top].parent;
        while let Some(a) = at
            && a != hips
        {
            chain.push(a);
            at = sk.nodes[a].parent;
        }
        chain.reverse();
        if let Some(&s) = chain.first() {
            found.insert(HumanBone::Spine, s);
        }
        if chain.len() >= 2 {
            found.insert(HumanBone::Chest, chain[1]);
        }
        if chain.len() >= 3 {
            found.insert(HumanBone::UpperChest, chain[chain.len() - 1]);
        }
    }
    found.into_iter().map(|(b, i)| (b, sk.nodes[i].name.clone())).collect()
}

/// An avatar's nodes in a skeleton, and the required bones it lacks
/// (unmapped, or naming a node the skeleton doesn't have).
pub fn resolve_avatar(sk: &Skeleton, bones: &BTreeMap<HumanBone, String>) -> (BTreeMap<HumanBone, usize>, Vec<HumanBone>) {
    let nodes: BTreeMap<HumanBone, usize> =
        bones.iter().filter_map(|(b, name)| sk.find(name.trim()).map(|i| (*b, i))).collect();
    let missing = HumanBone::ALL.iter().copied().filter(|b| b.required() && !nodes.contains_key(b)).collect();
    (nodes, missing)
}

// ---------------------------------------------------------------------------
// Humanoid: retargeting
// ---------------------------------------------------------------------------

/// Humanoid clips are resampled at this rate.
pub const HUMANOID_FPS: f32 = 60.0;

/// One frame of the target: the local transforms that give the wanted
/// model-space rotations (and position, for the hips), walking down from the
/// top so each bone sees its parent's new pose. Unwanted nodes keep their
/// rest pose.
fn solve_target_frame(target: &Skeleton, order: &[usize], rotations: &[Option<Quat>], positions: &[Option<Vec3>]) -> Vec<Transform> {
    let mut locals = target.rest_locals();
    let mut globals = locals.clone();
    for &i in order {
        let parent = target.nodes[i].parent.map(|p| globals[p]).unwrap_or(Transform::IDENTITY);
        if let Some(r) = rotations[i] {
            locals[i].rotation = (parent.rotation.inverse() * r).normalize();
        }
        if let Some(p) = positions[i] {
            let scale = Vec3::select(parent.scale.abs().cmpgt(Vec3::splat(1e-6)), parent.scale, Vec3::ONE);
            locals[i].translation = (parent.rotation.inverse() * (p - parent.translation)) / scale;
        }
        globals[i] = parent.mul_transform(locals[i]);
    }
    locals
}

/// A Humanoid retarget: for each human bone both avatars map, the source
/// bone's model-space rotation as a delta from its rest pose, applied onto
/// the target bone's rest pose; the hips also move by the source's hips
/// motion times the hips-height ratio. Non-human bones are not animated.
pub fn retarget_humanoid(
    clip: &AnimationClip,
    source: &Skeleton,
    source_avatar: &BTreeMap<HumanBone, usize>,
    target: &Skeleton,
    target_avatar: &BTreeMap<HumanBone, usize>,
) -> Result<(AnimationClip, RetargetReport), String> {
    let pairs: Vec<(HumanBone, usize, usize)> =
        HumanBone::ALL.iter().filter_map(|b| Some((*b, *source_avatar.get(b)?, *target_avatar.get(b)?))).collect();
    if pairs.is_empty() {
        return Err("the two avatars have no human bone in common".into());
    }
    let rotation = animated_field!(Transform::rotation);
    let translation = animated_field!(Transform::translation);
    let scale = animated_field!(Transform::scale);
    let source_ids: Vec<AnimationTargetId> = (0..source.len()).map(|i| source.target_id(i)).collect();
    // Source nodes that matter: the mapped bones and their ancestors.
    let mut needed = vec![false; source.len()];
    for &(_, s, _) in &pairs {
        let mut at = Some(s);
        while let Some(n) = at {
            needed[n] = true;
            at = source.nodes[n].parent;
        }
    }
    let animated: HashSet<usize> = animated_nodes(clip, source).into_iter().filter(|i| needed[*i]).collect();
    let (source_order, target_order) = (source.depth_order(), target.depth_order());
    let source_rest = source.globals(&source.rest_locals(), &source_order);
    let target_rest = target.globals(&target.rest_locals(), &target_order);
    let hips = pairs.iter().find(|(b, ..)| *b == HumanBone::Hips).map(|&(_, s, t)| (s, t));
    let hips_scale = hips
        .map(|(s, t)| {
            let (hs, ht) = (source_rest[s].translation.y, target_rest[t].translation.y);
            if hs.abs() > 1e-4 && (ht / hs).is_finite() { ht / hs } else { 1.0 }
        })
        .unwrap_or(1.0);

    let duration = clip.duration().max(0.0);
    let frames = ((duration * HUMANOID_FPS).ceil() as usize).max(1) + 1;
    let step = if duration > 0.0 { duration / (frames - 1) as f32 } else { 1.0 / HUMANOID_FPS };
    let mut rotation_keys: BTreeMap<usize, Vec<(f32, Quat)>> = BTreeMap::new();
    let mut hips_keys: Vec<(f32, Vec3)> = Vec::new();
    let mut locals = source.rest_locals();
    for f in 0..frames {
        let time = f as f32 * step;
        let sample_at = time.min(duration);
        for &i in &animated {
            let id = source_ids[i];
            let rest = source.nodes[i].rest;
            locals[i] = Transform {
                translation: clip.sample_clamped(translation.clone(), id, sample_at).unwrap_or(rest.translation),
                rotation: clip.sample_clamped(rotation.clone(), id, sample_at).unwrap_or(rest.rotation),
                scale: clip.sample_clamped(scale.clone(), id, sample_at).unwrap_or(rest.scale),
            };
        }
        let posed = source.globals(&locals, &source_order);
        let mut want_rotation = vec![None; target.len()];
        let mut want_position = vec![None; target.len()];
        for &(_, s, t) in &pairs {
            let delta = posed[s].rotation * source_rest[s].rotation.inverse();
            want_rotation[t] = Some((delta * target_rest[t].rotation).normalize());
        }
        if let Some((s, t)) = hips {
            want_position[t] = Some(target_rest[t].translation + (posed[s].translation - source_rest[s].translation) * hips_scale);
        }
        let solved = solve_target_frame(target, &target_order, &want_rotation, &want_position);
        for &(_, _, t) in &pairs {
            let keys = rotation_keys.entry(t).or_default();
            let mut q = solved[t].rotation;
            // Keep neighbouring keys in the same hemisphere: no flips between them.
            if keys.last().is_some_and(|(_, last)| last.dot(q) < 0.0) {
                q = -q;
            }
            keys.push((time, q));
        }
        if let Some((_, t)) = hips {
            hips_keys.push((time, solved[t].translation));
        }
    }

    let mut out = AnimationClip::default();
    for (t, keys) in rotation_keys {
        let curve = AnimatableKeyframeCurve::new(keys).map_err(|e| format!("can't build a rotation curve: {e:?}"))?;
        out.add_curve_to_target(target.target_id(t), AnimatableCurve::new(animated_field!(Transform::rotation), curve));
    }
    if let Some((_, t)) = hips {
        let curve = AnimatableKeyframeCurve::new(hips_keys).map_err(|e| format!("can't build the hips curve: {e:?}"))?;
        out.add_curve_to_target(target.target_id(t), AnimatableCurve::new(animated_field!(Transform::translation), curve));
    }
    out.set_duration(duration);

    let mapped_sources: HashSet<usize> = pairs.iter().map(|p| p.1).collect();
    let report = RetargetReport {
        mode: AnimationType::Humanoid,
        matched: pairs.iter().map(|&(_, s, t)| (source.nodes[s].name.clone(), target.nodes[t].name.clone())).collect(),
        unmatched: animated_nodes(clip, source)
            .into_iter()
            .filter(|s| !mapped_sources.contains(s))
            .map(|s| source.nodes[s].name.clone())
            .collect(),
    };
    Ok((out, report))
}

// ---------------------------------------------------------------------------
// Loading, caching, spawned instances
// ---------------------------------------------------------------------------

/// A retargeted clip and what the retarget matched.
#[derive(Clone, Debug)]
pub struct Retargeted {
    pub clip: Handle<AnimationClip>,
    pub report: RetargetReport,
}

/// Why a retarget has no clip (yet).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetargetWait {
    /// A model is still loading (or its instance spawning): try again later.
    Loading(String),
    /// It can't be done; the message says why.
    Failed(String),
}

impl RetargetWait {
    /// For a user: "still loading: …" or the reason.
    pub fn message(&self) -> String {
        match self {
            RetargetWait::Loading(m) => format!("still loading: {m}"),
            RetargetWait::Failed(m) => m.clone(),
        }
    }
}

/// Retargeted clips by (source file, clip name, target file), and the models
/// they came from (kept loaded).
#[derive(Resource, Default)]
pub struct RetargetCache {
    models: HashMap<String, Handle<Gltf>>,
    clips: HashMap<(String, String, String), Result<Retargeted, String>>,
    /// Requests waiting for a model to load.
    pending: Vec<RetargetRequest>,
}

impl RetargetCache {
    /// Forget the retargets that used the model file `file` (as source or
    /// target): its rig settings or its file changed.
    pub fn forget_model(&mut self, file: &str) {
        self.clips.retain(|(source, _, target), _| source != file && target != file);
    }
}

/// Sent when a model's rig settings changed (the Rig tab's Apply): objects
/// playing other models' clips set up again, so they retarget anew.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct RigSettingsChanged {
    /// The model's file as Bevy loads it (an FBX's generated GLB).
    pub model_file: String,
}

/// The rig settings of `model` changed (the Rig tab's Apply): its retargeted
/// clips are built again, and [`RigSettingsChanged`] tells the objects
/// playing other models' clips.
pub fn invalidate_model(world: &mut World, model: &str) {
    let assets = assets_dir(world);
    let file = model_file(assets.as_deref(), model).unwrap_or_else(|_| normalize(model));
    world.init_resource::<RetargetCache>();
    world.resource_mut::<RetargetCache>().forget_model(&file);
    if world.contains_resource::<Messages<RigSettingsChanged>>() {
        world.write_message(RigSettingsChanged { model_file: file });
    }
}

/// The model file of a spawned model object: its `GltfModel`, else the
/// scene its `WorldAssetRoot` spawns.
pub fn instance_model_file(world: &World, root: Entity) -> Option<String> {
    if let Some(m) = world.get::<GltfModel>(root)
        && !m.path.trim().is_empty()
    {
        return Some(normalize(&m.path));
    }
    let path = world.get::<WorldAssetRoot>(root)?.0.path()?;
    Some(path.path().to_string_lossy().replace('\\', "/"))
}

/// Load (or find loaded) the glTF of a model file and its node tree.
fn load_skeleton(world: &mut World, file: &str) -> Result<(Handle<Gltf>, Skeleton), RetargetWait> {
    world.init_resource::<RetargetCache>();
    let known = world.resource::<RetargetCache>().models.get(file).cloned();
    let handle = match known {
        Some(h) => h,
        None => {
            let h: Handle<Gltf> = world.resource::<AssetServer>().load(file.to_string());
            world.resource_mut::<RetargetCache>().models.insert(file.to_string(), h.clone());
            h
        }
    };
    let gltfs = world.get_resource::<Assets<Gltf>>().ok_or_else(|| RetargetWait::Failed("glTF support is not enabled".into()))?;
    let Some(gltf) = gltfs.get(&handle) else {
        return match world.resource::<AssetServer>().get_load_state(&handle) {
            Some(LoadState::Failed(e)) => Err(RetargetWait::Failed(format!("{file} could not be loaded: {e}"))),
            _ => Err(RetargetWait::Loading(format!("{file} is loading"))),
        };
    };
    let nodes = world.resource::<Assets<GltfNode>>();
    let skeleton = Skeleton::from_gltf(gltf, nodes).ok_or_else(|| RetargetWait::Loading(format!("{file}'s nodes are loading")))?;
    Ok((handle, skeleton))
}

/// The node tree of a model (path as the user sees it; FBX resolves to its
/// GLB). Starts loading it; `Loading` until it has.
pub fn model_skeleton(world: &mut World, model: &str) -> Result<Skeleton, RetargetWait> {
    let assets = assets_dir(world);
    let file = model_file(assets.as_deref(), model).map_err(RetargetWait::Failed)?;
    load_skeleton(world, &file).map(|(_, sk)| sk)
}

/// A model's clip names in file order (starts loading it).
pub fn model_clip_names(world: &mut World, model: &str) -> Result<Vec<String>, RetargetWait> {
    let assets = assets_dir(world);
    let file = model_file(assets.as_deref(), model).map_err(RetargetWait::Failed)?;
    let (handle, _) = load_skeleton(world, &file)?;
    let gltfs = world.resource::<Assets<Gltf>>();
    Ok(gltf_clips(gltfs.get(&handle).expect("loaded above")).into_iter().map(|(n, _)| n).collect())
}

/// A model's node tree and its clips in file order (starts loading it;
/// `Loading` until the model and its clips have loaded). For tools that
/// read clips, such as root motion info.
pub fn model_clips(world: &mut World, model: &str) -> Result<(Skeleton, Vec<(String, Handle<AnimationClip>)>), RetargetWait> {
    let assets = assets_dir(world);
    let file = model_file(assets.as_deref(), model).map_err(RetargetWait::Failed)?;
    let (handle, skeleton) = load_skeleton(world, &file)?;
    let clips = gltf_clips(world.resource::<Assets<Gltf>>().get(&handle).expect("loaded above"));
    let loaded = world.resource::<Assets<AnimationClip>>();
    if clips.iter().any(|(_, h)| loaded.get(h).is_none()) {
        return Err(RetargetWait::Loading(format!("{file}'s clips are loading")));
    }
    Ok((skeleton, clips))
}

/// The avatar a model uses, as nodes of its skeleton.
fn avatar_of(assets: Option<&Path>, model: &str, rig: &RigSettings, sk: &Skeleton) -> Result<BTreeMap<HumanBone, usize>, String> {
    let bones = match &rig.avatar {
        AvatarSource::CopyFromOther(other) => {
            let theirs = read_rig(assets, other)?;
            if theirs.human_bones.is_empty() {
                return Err(format!(
                    "{model} copies its avatar from {other}, which has none: open {other}'s Rig tab, set Humanoid and Apply"
                ));
            }
            theirs.human_bones
        }
        AvatarSource::CreateFromThisModel if rig.human_bones.is_empty() => auto_avatar(sk),
        AvatarSource::CreateFromThisModel => rig.human_bones.clone(),
    };
    let (nodes, missing) = resolve_avatar(sk, &bones);
    if missing.is_empty() {
        Ok(nodes)
    } else {
        Err(format!(
            "{model}'s avatar has no {} (Rig tab ▸ Configure…)",
            missing.iter().map(|b| b.label()).collect::<Vec<_>>().join(", ")
        ))
    }
}

/// Build (or find cached) a clip of `source_file` for `target_file`.
fn build_retarget(world: &mut World, source_file: &str, clip: &str, target_file: &str) -> Result<Retargeted, RetargetWait> {
    let assets = assets_dir(world);
    let (source_handle, source) = load_skeleton(world, source_file)?;
    let (_, target) = load_skeleton(world, target_file)?;
    let source_name = model_source(assets.as_deref(), source_file);
    let target_name = model_source(assets.as_deref(), target_file);
    let (clip_name, clip_handle) = {
        let clips = gltf_clips(world.resource::<Assets<Gltf>>().get(&source_handle).expect("loaded above"));
        let names: Vec<&str> = clips.iter().map(|(n, _)| n.as_str()).collect();
        let Some(i) = find_clip(&names, clip) else {
            return Err(RetargetWait::Failed(format!("{source_name} has no clip '{clip}' (it has: {})", names.join(", "))));
        };
        clips[i].clone()
    };
    let key = (source_file.to_string(), clip_name.clone(), target_file.to_string());
    if let Some(done) = world.resource::<RetargetCache>().clips.get(&key) {
        return done.clone().map_err(RetargetWait::Failed);
    }
    if world.resource::<Assets<AnimationClip>>().get(&clip_handle).is_none() {
        return Err(RetargetWait::Loading(format!("{source_name}#{clip_name} is loading")));
    }

    let built: Result<(Option<AnimationClip>, RetargetReport), String> = (|| {
        let source_rig = read_rig(assets.as_deref(), &source_name)?;
        let target_rig = read_rig(assets.as_deref(), &target_name)?;
        let source_clip = world.resource::<Assets<AnimationClip>>().get(&clip_handle).expect("checked above");
        match target_rig.animation_type {
            AnimationType::None => Err(format!("{target_name} has Animation Type None (Rig tab): it plays no animation")),
            AnimationType::Generic => {
                let pairs = match_generic(&source, &target, &source_rig.root_node, &target_rig.root_node);
                let (built, report) = retarget_generic(source_clip, &source, &target, &pairs);
                if report.matched.is_empty() {
                    return Err(format!(
                        "no bones match: none of the {} nodes {source_name}#{clip_name} animates is in {target_name} (Generic matches node names)",
                        report.unmatched.len()
                    ));
                }
                // The model's own clip: nothing to re-key.
                Ok((if source_file == target_file { None } else { Some(built) }, report))
            }
            AnimationType::Humanoid => {
                let source_avatar = avatar_of(assets.as_deref(), &source_name, &source_rig, &source)?;
                let target_avatar = avatar_of(assets.as_deref(), &target_name, &target_rig, &target)?;
                retarget_humanoid(source_clip, &source, &source_avatar, &target, &target_avatar).map(|(c, r)| (Some(c), r))
            }
        }
    })();
    let result = built.map(|(new_clip, report)| {
        let clip = match new_clip {
            Some(c) => world.resource_mut::<Assets<AnimationClip>>().add(c),
            None => clip_handle.clone(),
        };
        Retargeted { clip, report }
    });
    world.resource_mut::<RetargetCache>().clips.insert(key, result.clone());
    result.map_err(RetargetWait::Failed)
}

/// What retargeting `source_model`'s clip onto `target_model` matches,
/// without a spawned instance (`editor.retarget_check`).
pub fn check(world: &mut World, source_model: &str, clip: &str, target_model: &str) -> Result<RetargetReport, RetargetWait> {
    let assets = assets_dir(world);
    let source_file = model_file(assets.as_deref(), source_model).map_err(RetargetWait::Failed)?;
    let target_file = model_file(assets.as_deref(), target_model).map_err(RetargetWait::Failed)?;
    build_retarget(world, &source_file, clip, &target_file).map(|r| r.report)
}

/// Descendants of `root` (not itself), breadth first like Bevy's
/// `iter_descendants`.
fn descendants(world: &World, root: Entity) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut queue: VecDeque<Entity> = children_of(world, root).into();
    while let Some(e) = queue.pop_front() {
        out.push(e);
        queue.extend(children_of(world, e));
    }
    out
}

fn children_of(world: &World, e: Entity) -> Vec<Entity> {
    world.get::<Children>(e).map(|c| c.to_vec()).unwrap_or_default()
}

/// The animation player a model object's clips play on: the first one below
/// it (the gameplay crate picks the same).
pub fn first_player(world: &World, model_root: Entity) -> Option<Entity> {
    descendants(world, model_root).into_iter().find(|e| world.get::<AnimationPlayer>(*e).is_some())
}

/// A spawned model part's name in the model file: renaming a part in the
/// scene (a model override) does not change what animates it.
fn file_name(world: &World, e: Entity) -> Option<&str> {
    match world.get::<crate::prefab_overrides::ModelNodeName>(e) {
        Some(n) => Some(n.0.as_str()),
        None => world.get::<Name>(e).map(|n| n.as_str()),
    }
}

/// The entity the model's glTF scene spawned under `model_root` (its
/// children are the skeleton's top nodes).
fn instance_scene_root(world: &World, model_root: Entity, sk: &Skeleton) -> Option<Entity> {
    // Marked when the scene spawned.
    if let Some(scene) = crate::prefab_overrides::model_scene_root(world, model_root) {
        return Some(scene);
    }
    let tops: Vec<&str> = sk.nodes.iter().filter(|n| n.parent.is_none()).map(|n| n.name.as_str()).collect();
    let holds_tops = |e: Entity| {
        let names: HashSet<&str> = children_of(world, e).into_iter().filter_map(|c| file_name(world, c)).collect();
        !tops.is_empty() && tops.iter().all(|t| names.contains(t))
    };
    // Bevy spawns the glTF scene's own root entity under the object; the
    // top nodes hang from it (or from the object itself).
    children_of(world, model_root).into_iter().find(|c| holds_tops(*c)).or_else(|| holds_tops(model_root).then_some(model_root))
}

/// A model object's animation player. A model without clips of its own has
/// none: one is added to its biggest top node, so other models' clips can
/// play on it. None while the model is not loaded or spawned.
pub fn ensure_player(world: &mut World, model_root: Entity) -> Option<Entity> {
    if let Some(p) = first_player(world, model_root) {
        return Some(p);
    }
    let file = instance_model_file(world, model_root)?;
    let (_, sk) = load_skeleton(world, &file).ok()?;
    let scene = instance_scene_root(world, model_root, &sk)?;
    let tops: HashSet<&str> = sk.nodes.iter().filter(|n| n.parent.is_none()).map(|n| n.name.as_str()).collect();
    let top = children_of(world, scene)
        .into_iter()
        .filter(|e| file_name(world, *e).is_some_and(|n| tops.contains(n)))
        .max_by_key(|e| descendants(world, *e).len())?;
    world.entity_mut(top).insert(AnimationPlayer::default());
    Some(top)
}

/// Make every node of a spawned model animatable by its player: nodes Bevy
/// didn't give an `AnimationTargetId` (no clip of the model's own animates
/// below them) get the one their name path means. Returns the player.
fn ensure_targets(world: &mut World, model_root: Entity, sk: &Skeleton) -> Result<Entity, RetargetWait> {
    let not_spawned = || RetargetWait::Loading("the model has not spawned yet".into());
    let player = ensure_player(world, model_root).ok_or_else(not_spawned)?;
    let scene = instance_scene_root(world, model_root, sk).ok_or_else(not_spawned)?;
    let ids: HashSet<AnimationTargetId> = (0..sk.len()).map(|i| sk.target_id(i)).collect();
    let mut add: Vec<(Entity, Option<AnimationTargetId>)> = Vec::new();
    let mut stack: Vec<(Entity, Vec<String>)> = children_of(world, scene).into_iter().map(|e| (e, Vec::new())).collect();
    while let Some((e, mut path)) = stack.pop() {
        // The file's names: Bevy's target ids are a hash of them.
        let Some(name) = file_name(world, e) else { continue };
        path.push(name.to_string());
        let id = AnimationTargetId::from_iter(path.iter());
        if !ids.contains(&id) {
            continue;
        }
        match (world.get::<AnimationTargetId>(e).is_some(), world.get::<AnimatedBy>(e).is_some()) {
            (false, _) => add.push((e, Some(id))),
            (true, false) => add.push((e, None)),
            (true, true) => {}
        }
        stack.extend(children_of(world, e).into_iter().map(|child| (child, path.clone())));
    }
    for (e, id) in add {
        let mut entity = world.entity_mut(e);
        entity.insert(AnimatedBy(player));
        if let Some(id) = id {
            entity.insert(id);
        }
    }
    Ok(player)
}

/// Retarget `source_model`'s clip onto the spawned model under
/// `target_root` (and make its nodes animatable), with what was matched.
pub fn retarget_onto_instance(world: &mut World, source_model: &str, clip: &str, target_root: Entity) -> Result<Retargeted, RetargetWait> {
    let assets = assets_dir(world);
    let source_file = model_file(assets.as_deref(), source_model).map_err(RetargetWait::Failed)?;
    let target_file = instance_model_file(world, target_root)
        .ok_or_else(|| RetargetWait::Failed("the target object has no model (GltfModel)".into()))?;
    let done = build_retarget(world, &source_file, clip, &target_file)?;
    let (_, target) = load_skeleton(world, &target_file)?;
    ensure_targets(world, target_root, &target)?;
    Ok(done)
}

/// The editor's clip preview: `source_model`'s clip `clip_name` (paths
/// relative to assets/, an FBX as the user sees it) as a clip that plays on
/// the `AnimationPlayer` of the model instance under `target_root`
/// ([`first_player`]). `Err` says why not, e.g. "no bones match", or
/// "still loading: …" (call again once the models have loaded).
pub fn clip_for_model(world: &mut World, source_model: &str, clip_name: &str, target_root: Entity) -> Result<Handle<AnimationClip>, String> {
    retarget_onto_instance(world, source_model, clip_name, target_root).map(|r| r.clip).map_err(|w| w.message())
}

// ---------------------------------------------------------------------------
// Requests (gameplay)
// ---------------------------------------------------------------------------

/// Ask for another model's clip, retargeted onto a spawned model.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct RetargetRequest {
    /// Who asks (gets the [`RetargetDone`]).
    pub requester: Entity,
    /// The model object the clip plays on (has the `GltfModel`).
    pub target_root: Entity,
    /// The clip field's text, `"<model>#<clip>"`.
    pub reference: String,
}

/// The answer to a [`RetargetRequest`].
#[derive(Message, Clone, Debug)]
pub struct RetargetDone {
    pub requester: Entity,
    pub reference: String,
    pub result: Result<Handle<AnimationClip>, String>,
}

/// Answer [`RetargetRequest`]s. A request whose models are still loading
/// waits and is tried again when a glTF finishes loading (or fails), which
/// Bevy's asset events say; a model file that changed (reimported) is
/// retargeted again.
pub fn process_retarget_requests(
    world: &mut World,
    mut request_cursor: Local<MessageCursor<RetargetRequest>>,
    mut gltf_cursor: Local<MessageCursor<AssetEvent<Gltf>>>,
    mut failed_cursor: Local<MessageCursor<AssetLoadFailedEvent<Gltf>>>,
) {
    let new: Vec<RetargetRequest> =
        world.get_resource::<Messages<RetargetRequest>>().map(|m| request_cursor.read(m).cloned().collect()).unwrap_or_default();
    let mut retry = false;
    let mut modified: Vec<AssetId<Gltf>> = Vec::new();
    if let Some(m) = world.get_resource::<Messages<AssetEvent<Gltf>>>() {
        for ev in gltf_cursor.read(m) {
            match ev {
                AssetEvent::LoadedWithDependencies { .. } | AssetEvent::Added { .. } => retry = true,
                AssetEvent::Modified { id } => {
                    retry = true;
                    modified.push(*id);
                }
                _ => {}
            }
        }
    }
    if let Some(m) = world.get_resource::<Messages<AssetLoadFailedEvent<Gltf>>>() {
        retry |= failed_cursor.read(m).count() > 0;
    }
    if new.is_empty() && !retry {
        return;
    }
    world.init_resource::<RetargetCache>();
    if !modified.is_empty() {
        let mut cache = world.resource_mut::<RetargetCache>();
        let files: Vec<String> = cache.models.iter().filter(|(_, h)| modified.contains(&h.id())).map(|(f, _)| f.clone()).collect();
        for f in files {
            cache.forget_model(&f);
        }
    }
    let mut todo = if retry { std::mem::take(&mut world.resource_mut::<RetargetCache>().pending) } else { Vec::new() };
    todo.extend(new);
    for request in todo {
        let result = match parse_clip_ref(&request.reference) {
            ClipRef::Other { model, clip } => retarget_onto_instance(world, model, clip, request.target_root).map(|r| r.clip),
            ClipRef::Own(_) => Err(RetargetWait::Failed(format!("'{}' names no other model's clip", request.reference))),
        };
        let result = match result {
            Ok(clip) => Ok(clip),
            Err(RetargetWait::Loading(_)) => {
                world.resource_mut::<RetargetCache>().pending.push(request);
                continue;
            }
            Err(RetargetWait::Failed(e)) => Err(e),
        };
        world.write_message(RetargetDone { requester: request.requester, reference: request.reference, result });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skeleton(nodes: &[(&str, Option<usize>)]) -> Skeleton {
        let mut sk = Skeleton::default();
        for (name, parent) in nodes {
            sk.add(name, *parent, Transform::IDENTITY);
        }
        sk
    }

    fn names(sk_s: &Skeleton, sk_t: &Skeleton, pairs: &[(usize, usize)]) -> Vec<(String, String)> {
        pairs.iter().map(|&(t, s)| (sk_t.nodes[t].name.clone(), sk_s.nodes[s].name.clone())).collect()
    }

    /// Like creature_wolf_corrupted -> creature_wolf: other file roots,
    /// other armature names, mostly the same bones.
    fn wolves() -> (Skeleton, Skeleton) {
        let source = skeleton(&[
            ("creature_wolf_corrupted", None),       // 0
            ("WolfCorrupted_Rig", Some(0)),          // 1
            ("Pelvis", Some(1)),                     // 2
            ("Spine1", Some(2)),                     // 3
            ("Neck", Some(3)),                       // 4
            ("Tail1", Some(2)),                      // 5
            ("TentC_L_1", Some(2)),                  // 6
            ("WolfCorrupted_Body", Some(0)),         // 7
        ]);
        let target = skeleton(&[
            ("creature_wolf", None),  // 0
            ("Wolf_Rig", Some(0)),    // 1
            ("Pelvis", Some(1)),      // 2
            ("Spine1", Some(2)),      // 3
            ("Neck", Some(3)),        // 4
            ("Tail1", Some(2)),       // 5
            ("Wolf_Body", Some(0)),   // 6
        ]);
        (source, target)
    }

    #[test]
    fn paths_match_below_differently_named_roots() {
        let (source, target) = wolves();
        let pairs = match_generic(&source, &target, "", "");
        let got = names(&source, &target, &pairs);
        for (t, s) in [
            ("creature_wolf", "creature_wolf_corrupted"),
            ("Wolf_Rig", "WolfCorrupted_Rig"),
            ("Pelvis", "Pelvis"),
            ("Spine1", "Spine1"),
            ("Neck", "Neck"),
            ("Tail1", "Tail1"),
        ] {
            assert!(got.contains(&(t.to_string(), s.to_string())), "{t} <- {s} missing in {got:?}");
        }
        assert!(!got.iter().any(|(t, _)| t == "Wolf_Body"), "the bodies have other names: {got:?}");
        // The configured root gives the same answer.
        assert_eq!(match_generic(&source, &target, "WolfCorrupted_Rig", "Wolf_Rig"), pairs);
    }

    #[test]
    fn generic_clip_is_rekeyed_and_reports_what_did_not_match() {
        let (source, target) = wolves();
        let mut clip = AnimationClip::default();
        let rot = |q: Quat| AnimatableCurve::new(animated_field!(Transform::rotation), AnimatableKeyframeCurve::new([(0.0, Quat::IDENTITY), (1.0, q)]).unwrap());
        clip.add_curve_to_target(source.target_id(2), rot(Quat::from_rotation_y(1.0)));
        clip.add_curve_to_target(source.target_id(6), rot(Quat::from_rotation_x(1.0)));
        let pairs = match_generic(&source, &target, "", "");
        let (out, report) = retarget_generic(&clip, &source, &target, &pairs);
        assert_eq!(report.matched, vec![("Pelvis".to_string(), "Pelvis".to_string())]);
        assert_eq!(report.unmatched, vec!["TentC_L_1".to_string()]);
        assert_eq!(out.duration(), 1.0);
        let q = out.sample_clamped(animated_field!(Transform::rotation), target.target_id(2), 1.0).unwrap();
        assert!(q.angle_between(Quat::from_rotation_y(1.0)) < 1e-4);
        // The source's own ids are gone: the clip only plays on the target.
        assert!(out.curves_for_target(source.target_id(2)).is_none());
    }

    #[test]
    fn unique_names_match_where_paths_differ() {
        let source = skeleton(&[("A", None), ("Armature", Some(0)), ("Hips", Some(1)), ("Spine", Some(2)), ("Hand_R", Some(3)), ("Dup", Some(2)), ("Dup", Some(3))]);
        let target = skeleton(&[("B", None), ("Rig", Some(0)), ("Hips", Some(1)), ("Spine", Some(2)), ("Chest", Some(3)), ("Hand_R", Some(4)), ("Dup", Some(4))]);
        let got = names(&source, &target, &match_generic(&source, &target, "", ""));
        assert!(got.contains(&("Hand_R".into(), "Hand_R".into())), "{got:?}");
        assert!(got.contains(&("Spine".into(), "Spine".into())), "{got:?}");
        // "Dup" is twice in the source and its path differs: left alone.
        assert!(!got.iter().any(|(t, _)| t == "Dup"), "{got:?}");
        assert!(!got.iter().any(|(t, _)| t == "Chest"), "{got:?}");
    }

    #[test]
    fn clip_references() {
        assert_eq!(parse_clip_ref("Run"), ClipRef::Own("Run"));
        assert_eq!(parse_clip_ref(" models/Fox.glb#Run "), ClipRef::Other { model: "models/Fox.glb", clip: "Run" });
        assert_eq!(
            parse_clip_ref("models/creature_wolf_corrupted.fbx#WolfCorrupted_Rig|run"),
            ClipRef::Other { model: "models/creature_wolf_corrupted.fbx", clip: "WolfCorrupted_Rig|run" }
        );
        // A '#' in a plain clip name, or a reference without a clip, is the own clip.
        assert_eq!(parse_clip_ref("Attack#2"), ClipRef::Own("Attack#2"));
        assert_eq!(parse_clip_ref("models/Fox.glb#"), ClipRef::Own("models/Fox.glb#"));
        assert_eq!(clip_ref("models\\Fox.glb", "Run"), "models/Fox.glb#Run");
        let names = ["WolfCorrupted_Rig|idle", "WolfCorrupted_Rig|run"];
        assert_eq!(find_clip(&names, "run"), Some(1));
        assert_eq!(find_clip(&names, "WolfCorrupted_Rig|run"), Some(1));
        assert_eq!(find_clip(&names, "0"), Some(0));
        assert_eq!(find_clip(&names, "walk"), None);
    }

    fn bone(avatar: &BTreeMap<HumanBone, String>, b: HumanBone) -> Option<&str> {
        avatar.get(&b).map(String::as_str)
    }

    #[test]
    fn auto_avatar_mixamo_like_the_goblins() {
        let sk = skeleton(&[
            ("char_grunt", None),                    // 0
            ("Grunt_Rig", Some(0)),                  // 1
            ("mixamorig:Hips", Some(1)),             // 2
            ("mixamorig:Spine", Some(2)),            // 3
            ("mixamorig:Spine1", Some(3)),           // 4
            ("mixamorig:Spine2", Some(4)),           // 5
            ("mixamorig:Neck", Some(5)),             // 6
            ("mixamorig:Head", Some(6)),             // 7
            ("mixamorig:HeadTop_End", Some(7)),      // 8
            ("Ear_L_1", Some(7)),                    // 9
            ("mixamorig:LeftShoulder", Some(5)),     // 10
            ("mixamorig:LeftArm", Some(10)),         // 11
            ("mixamorig:LeftForeArm", Some(11)),     // 12
            ("mixamorig:LeftHand", Some(12)),        // 13
            ("mixamorig:LeftHandThumb1", Some(13)),  // 14
            ("mixamorig:LeftHandThumb4", Some(14)),  // 15
            ("mixamorig:LeftHandIndex2", Some(13)),  // 16
            ("Socket_Hand_L", Some(13)),             // 17
            ("mixamorig:RightShoulder", Some(5)),    // 18
            ("mixamorig:RightArm", Some(18)),        // 19
            ("mixamorig:RightForeArm", Some(19)),    // 20
            ("mixamorig:RightHand", Some(20)),       // 21
            ("mixamorig:LeftUpLeg", Some(2)),        // 22
            ("mixamorig:LeftLeg", Some(22)),         // 23
            ("mixamorig:LeftFoot", Some(23)),        // 24
            ("mixamorig:LeftToeBase", Some(24)),     // 25
            ("mixamorig:LeftToe_End", Some(25)),     // 26
            ("mixamorig:RightUpLeg", Some(2)),       // 27
            ("mixamorig:RightLeg", Some(27)),        // 28
            ("mixamorig:RightFoot", Some(28)),       // 29
            ("Grunt_Body", Some(0)),                 // 30
        ]);
        let a = auto_avatar(&sk);
        assert_eq!(bone(&a, HumanBone::Hips), Some("mixamorig:Hips"));
        assert_eq!(bone(&a, HumanBone::Spine), Some("mixamorig:Spine"));
        assert_eq!(bone(&a, HumanBone::Chest), Some("mixamorig:Spine1"));
        assert_eq!(bone(&a, HumanBone::UpperChest), Some("mixamorig:Spine2"));
        assert_eq!(bone(&a, HumanBone::Neck), Some("mixamorig:Neck"));
        assert_eq!(bone(&a, HumanBone::Head), Some("mixamorig:Head"));
        assert_eq!(bone(&a, HumanBone::LeftShoulder), Some("mixamorig:LeftShoulder"));
        assert_eq!(bone(&a, HumanBone::LeftUpperArm), Some("mixamorig:LeftArm"));
        assert_eq!(bone(&a, HumanBone::LeftLowerArm), Some("mixamorig:LeftForeArm"));
        assert_eq!(bone(&a, HumanBone::LeftHand), Some("mixamorig:LeftHand"));
        assert_eq!(bone(&a, HumanBone::RightHand), Some("mixamorig:RightHand"));
        assert_eq!(bone(&a, HumanBone::LeftThumbProximal), Some("mixamorig:LeftHandThumb1"));
        assert_eq!(bone(&a, HumanBone::LeftIndexIntermediate), Some("mixamorig:LeftHandIndex2"));
        assert_eq!(bone(&a, HumanBone::LeftUpperLeg), Some("mixamorig:LeftUpLeg"));
        assert_eq!(bone(&a, HumanBone::LeftLowerLeg), Some("mixamorig:LeftLeg"));
        assert_eq!(bone(&a, HumanBone::LeftFoot), Some("mixamorig:LeftFoot"));
        assert_eq!(bone(&a, HumanBone::LeftToes), Some("mixamorig:LeftToeBase"));
        assert_eq!(bone(&a, HumanBone::RightLowerLeg), Some("mixamorig:RightLeg"));
        assert!(!a.values().any(|n| n.contains("End") || n.contains("Socket") || n.contains("Ear") || n.ends_with("Thumb4")), "{a:?}");
        let (_, missing) = resolve_avatar(&sk, &a);
        assert!(missing.is_empty(), "missing {missing:?}");
    }

    #[test]
    fn auto_avatar_unreal_and_blender_names() {
        let ue = skeleton(&[
            ("root", None),             // 0
            ("pelvis", Some(0)),        // 1
            ("spine_01", Some(1)),      // 2
            ("spine_02", Some(2)),      // 3
            ("spine_03", Some(3)),      // 4
            ("neck_01", Some(4)),       // 5
            ("head", Some(5)),          // 6
            ("clavicle_l", Some(4)),    // 7
            ("upperarm_l", Some(7)),    // 8
            ("upperarm_twist_01_l", Some(8)), // 9
            ("lowerarm_l", Some(8)),    // 10
            ("hand_l", Some(10)),       // 11
            ("index_01_l", Some(11)),   // 12
            ("thigh_r", Some(1)),       // 13
            ("calf_r", Some(13)),       // 14
            ("foot_r", Some(14)),       // 15
            ("ball_r", Some(15)),       // 16
        ]);
        let a = auto_avatar(&ue);
        assert_eq!(bone(&a, HumanBone::Hips), Some("pelvis"));
        assert_eq!(bone(&a, HumanBone::Spine), Some("spine_01"));
        assert_eq!(bone(&a, HumanBone::Chest), Some("spine_02"));
        assert_eq!(bone(&a, HumanBone::UpperChest), Some("spine_03"));
        assert_eq!(bone(&a, HumanBone::Neck), Some("neck_01"));
        assert_eq!(bone(&a, HumanBone::LeftShoulder), Some("clavicle_l"));
        assert_eq!(bone(&a, HumanBone::LeftUpperArm), Some("upperarm_l"));
        assert_eq!(bone(&a, HumanBone::LeftLowerArm), Some("lowerarm_l"));
        assert_eq!(bone(&a, HumanBone::LeftIndexProximal), Some("index_01_l"));
        assert_eq!(bone(&a, HumanBone::RightUpperLeg), Some("thigh_r"));
        assert_eq!(bone(&a, HumanBone::RightLowerLeg), Some("calf_r"));
        assert_eq!(bone(&a, HumanBone::RightToes), Some("ball_r"));

        let blender = skeleton(&[
            ("Armature", None),         // 0
            ("hips", Some(0)),          // 1
            ("spine", Some(1)),         // 2
            ("chest", Some(2)),         // 3
            ("neck", Some(3)),          // 4
            ("head", Some(4)),          // 5
            ("shoulder.L", Some(3)),    // 6
            ("upper_arm.L", Some(6)),   // 7
            ("forearm.L", Some(7)),     // 8
            ("hand.L", Some(8)),        // 9
            ("DEF-thigh.R", Some(1)),   // 10
            ("shin.R", Some(10)),       // 11
            ("foot.R", Some(11)),       // 12
            ("toe.R", Some(12)),        // 13
            ("f_index.01.L", Some(9)),  // 14
            ("thumb.03.L", Some(9)),    // 15
        ]);
        let a = auto_avatar(&blender);
        assert_eq!(bone(&a, HumanBone::Hips), Some("hips"));
        assert_eq!(bone(&a, HumanBone::Spine), Some("spine"));
        assert_eq!(bone(&a, HumanBone::Chest), Some("chest"));
        assert_eq!(bone(&a, HumanBone::UpperChest), None);
        assert_eq!(bone(&a, HumanBone::LeftShoulder), Some("shoulder.L"));
        assert_eq!(bone(&a, HumanBone::LeftUpperArm), Some("upper_arm.L"));
        assert_eq!(bone(&a, HumanBone::LeftLowerArm), Some("forearm.L"));
        assert_eq!(bone(&a, HumanBone::LeftHand), Some("hand.L"));
        assert_eq!(bone(&a, HumanBone::RightUpperLeg), Some("DEF-thigh.R"));
        assert_eq!(bone(&a, HumanBone::RightLowerLeg), Some("shin.R"));
        assert_eq!(bone(&a, HumanBone::RightToes), Some("toe.R"));
        assert_eq!(bone(&a, HumanBone::LeftIndexProximal), Some("f_index.01.L"));
        assert_eq!(bone(&a, HumanBone::LeftThumbDistal), Some("thumb.03.L"));
    }

    #[test]
    fn hips_found_from_the_legs_when_not_named() {
        let sk = skeleton(&[("Root", None), ("Body", Some(0)), ("Torso", Some(1)), ("Head", Some(2)), ("Thigh_L", Some(1)), ("Thigh_R", Some(1))]);
        let a = auto_avatar(&sk);
        assert_eq!(bone(&a, HumanBone::Hips), Some("Body"));
        assert_eq!(bone(&a, HumanBone::Spine), Some("Torso"));
    }

    /// The source arm (rest pointing up) turns 90° about Z. The target arm's
    /// rest has other local axes (rotated about X, under a hips turned about
    /// Y): retargeted, the target arm must point where the source arm points
    /// (-X), in model space.
    #[test]
    fn humanoid_rotation_is_rest_relative_in_model_space() {
        let mut source = Skeleton::default();
        let s_top = source.add("S", None, Transform::IDENTITY);
        let s_hips = source.add("hips", Some(s_top), Transform::from_xyz(0.0, 1.0, 0.0));
        let s_arm = source.add("arm", Some(s_hips), Transform::from_xyz(0.0, 0.5, 0.0));
        let mut target = Skeleton::default();
        let t_top = target.add("T", None, Transform::IDENTITY);
        let t_hips = target.add("Hips", Some(t_top), Transform::from_xyz(0.0, 2.0, 0.0).with_rotation(Quat::from_rotation_y(1.0)));
        let t_arm = target.add("Arm", Some(t_hips), Transform::from_xyz(0.0, 1.0, 0.0).with_rotation(Quat::from_rotation_x(0.7)));

        let quarter = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let mut clip = AnimationClip::default();
        clip.add_curve_to_target(
            source.target_id(s_arm),
            AnimatableCurve::new(animated_field!(Transform::rotation), AnimatableKeyframeCurve::new([(0.0, Quat::IDENTITY), (1.0, quarter)]).unwrap()),
        );
        // The hips move 1 to +X: the target's hips are twice as high, so they move 2.
        clip.add_curve_to_target(
            source.target_id(s_hips),
            AnimatableCurve::new(
                animated_field!(Transform::translation),
                AnimatableKeyframeCurve::new([(0.0, Vec3::new(0.0, 1.0, 0.0)), (1.0, Vec3::new(1.0, 1.0, 0.0))]).unwrap(),
            ),
        );
        let source_avatar = BTreeMap::from([(HumanBone::Hips, s_hips), (HumanBone::Spine, s_arm)]);
        let target_avatar = BTreeMap::from([(HumanBone::Hips, t_hips), (HumanBone::Spine, t_arm)]);
        let (out, report) = retarget_humanoid(&clip, &source, &source_avatar, &target, &target_avatar).unwrap();
        assert_eq!(report.matched.len(), 2);
        assert!(report.unmatched.is_empty());
        assert!((out.duration() - 1.0).abs() < 1e-5);

        let sample = |t: f32| {
            let mut locals = target.rest_locals();
            if let Some(r) = out.sample_clamped(animated_field!(Transform::rotation), target.target_id(t_arm), t) {
                locals[t_arm].rotation = r;
            }
            if let Some(r) = out.sample_clamped(animated_field!(Transform::rotation), target.target_id(t_hips), t) {
                locals[t_hips].rotation = r;
            }
            if let Some(p) = out.sample_clamped(animated_field!(Transform::translation), target.target_id(t_hips), t) {
                locals[t_hips].translation = p;
            }
            target.globals(&locals, &target.depth_order())
        };
        let rest = target.globals(&target.rest_locals(), &target.depth_order());
        // The direction that is model-space up at rest, in the arm's own axes.
        let up_local = rest[t_arm].rotation.inverse() * Vec3::Y;
        let start = sample(0.0);
        assert!((start[t_arm].rotation * up_local - Vec3::Y).length() < 1e-3, "frame 0 is the rest pose");
        let end = sample(1.0);
        assert!((end[t_arm].rotation * up_local - Vec3::NEG_X).length() < 1e-3, "the arm points -X like the source's");
        // The hips keep their own rest rotation and move 2 along X.
        assert!(end[t_hips].rotation.angle_between(rest[t_hips].rotation) < 1e-3);
        assert!((end[t_hips].translation - Vec3::new(2.0, 2.0, 0.0)).length() < 1e-3);
    }

    #[test]
    fn rig_settings_round_trip() {
        let mut rig = RigSettings { animation_type: AnimationType::Humanoid, root_node: "Grunt_Rig".into(), ..default() };
        rig.human_bones.insert(HumanBone::Hips, "mixamorig:Hips".into());
        rig.human_bones.insert(HumanBone::LeftHand, "mixamorig:LeftHand".into());
        assert_eq!(RigSettings::from_ron(&rig.to_ron()).unwrap(), rig);
        let copy = RigSettings { avatar: AvatarSource::CopyFromOther("models/char_boss.fbx".into()), ..default() };
        assert_eq!(RigSettings::from_ron(&copy.to_ron()).unwrap(), copy);
        // Missing fields take their defaults.
        assert_eq!(RigSettings::from_ron("(animation_type: Humanoid)").unwrap().animation_type, AnimationType::Humanoid);
        assert_eq!(rig_file_of("models/wolf.fbx"), "models/wolf.fbx.rig.ron");
        assert!(is_rig_file("Wolf.FBX.rig.ron"));
    }

    #[test]
    fn fbx_index_maps_both_ways() {
        let mut index = FbxIndex::default();
        assert!(index.record("models/wolf.fbx", "abc"));
        assert!(!index.record("models/wolf.fbx", "abc"), "unchanged");
        assert_eq!(index.glb_for("models/wolf.fbx").as_deref(), Some("_imported/fbx/abc/model.glb"));
        assert_eq!(index.source_for("_imported/fbx/abc/model.glb").as_deref(), Some("models/wolf.fbx"));
        // Renamed: the old path is forgotten.
        assert!(index.record("creatures/wolf.fbx", "abc"));
        assert_eq!(index.glb_for("models/wolf.fbx"), None);
        assert_eq!(index.source_for("_imported/fbx/abc/model.glb").as_deref(), Some("creatures/wolf.fbx"));
        let text = ron::to_string(&index).unwrap();
        assert_eq!(ron::from_str::<FbxIndex>(&text).unwrap(), index);
        assert_eq!(model_file(None, "models/Fox.glb").unwrap(), "models/Fox.glb");
        assert!(model_file(None, "models/wolf.fbx").is_err());
        assert_eq!(model_source(None, "models/Fox.glb"), "models/Fox.glb");
    }

    #[test]
    fn a_reference_to_the_own_model_plays_the_own_clip() {
        // GLB models: the same file, written either way.
        assert_eq!(own_model_clip("models/Fox.glb#Run", None, "models/Fox.glb"), Some("Run"));
        assert_eq!(own_model_clip("./models\\Fox.glb#Run", None, "models/Fox.glb"), Some("Run"));
        assert_eq!(own_model_clip("models/Fox.glb#Run", None, "models/Wolf.glb"), None, "another model: retargeted");
        assert_eq!(own_model_clip("Run", None, "models/Fox.glb"), None, "a plain name is an own clip already");
        assert_eq!(own_model_clip("models/Fox.glb#Run", None, ""), None);
        // An FBX reference and the object's generated GLB (through the FBX index).
        let dir = std::env::temp_dir().join(format!("retarget_own_clip_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        record_fbx_import(&dir, "models/WolfCorrupted/creature_wolf_corrupted.fbx", "e4e3").unwrap();
        record_fbx_import(&dir, "models/Wolf/creature_wolf.fbx", "dff6").unwrap();
        let corrupted_glb = generated_fbx_glb("e4e3");
        let wolf_glb = generated_fbx_glb("dff6");
        let reference = "models/WolfCorrupted/creature_wolf_corrupted.fbx#WolfCorrupted_Rig|idle";
        assert_eq!(own_model_clip(reference, Some(&dir), &corrupted_glb), Some("WolfCorrupted_Rig|idle"));
        assert_eq!(own_model_clip(reference, Some(&dir), &wolf_glb), None, "the wolf retargets the corrupted wolf's clip");
        assert!(names_model_file(Some(&dir), "models/Wolf/creature_wolf.fbx", "models/Wolf/creature_wolf.fbx"));
        let _ = std::fs::remove_file(dir.join(FBX_INDEX_FILE));
        let _ = std::fs::remove_dir(dir.join(GENERATED_FBX_DIR));
        let _ = std::fs::remove_dir(dir.join("_imported"));
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn name_tokens_split_conventions() {
        assert_eq!(name_tokens("mixamorig:LeftHandIndex1"), ["left", "hand", "index", "1"]);
        assert_eq!(name_tokens("upper_arm.L"), ["upper", "arm", "l"]);
        assert_eq!(name_tokens("DEF-thigh.R"), ["thigh", "r"]);
        assert_eq!(name_tokens("spine_01"), ["spine", "01"]);
        assert_eq!(name_part("Bip01 L UpperArm"), Some((BodyPart::UpperArm, Some(Side::Left))));
        assert_eq!(name_part("mixamorig:HeadTop_End"), None);
        assert_eq!(name_part("FrontUpperLeg_L"), None, "a wolf's leg is no human bone");
    }
}
