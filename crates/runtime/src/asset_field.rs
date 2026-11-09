//! Fields that name an asset file or a scene object.
//!
//! A component marks such a `String` field with a Bevy reflect attribute,
//! next to the field:
//!
//! ```ignore
//! #[reflect(@AssetField::Script)]
//! pub path: String,
//! ```
//!
//! The editor then shows it as an object field, like Unity's: the asset's
//! name and type, drag and drop from the Assets panel (from the Hierarchy for
//! [`AssetField::Object`]), a click shows where it is, a double-click opens
//! it, ⊙ picks one from a list of matching files. The value stays a path
//! relative to the assets folder, so scene files, scripts and the API don't
//! change.

use bevy::reflect::{Reflect, TypeInfo};

/// What a marked field names.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AssetField {
    Script,
    Material,
    /// An object shader (`ShaderMaterial`).
    Shader,
    /// A full-screen effect shader (`PostProcessShader`).
    Effect,
    Model,
    Prefab,
    /// A model or a prefab file (what a `Spawner` makes); a primitive's name
    /// such as "cube" can still be typed in.
    ModelOrPrefab,
    Scene,
    Image,
    Audio,
    Font,
    /// The `Name` of an object in the scene (not a file).
    Object,
    /// A collision layer's name (Project Settings ▸ Physics ▸ Layers).
    Layer,
    /// A physics material file (`*.physics.ron`).
    PhysicsMaterial,
    /// An Animator Controller file (`*.animator.ron`).
    AnimatorController,
    /// The name of a function in the script of the object a sibling field
    /// names (an event row's `target`; see [`InspectorLayout::EventAction`]).
    ScriptFunction,
    /// An animation clip of a model, Unity's AnimationClip field: a
    /// reference `"<model path>#<clip name>"` (`retarget::clip_ref`), or a
    /// plain clip name of the object's own model (older files). The editor
    /// lists every clip in the project, the object's own model's first.
    AnimationClip,
    /// A bone of the object's model, by its path inside the model
    /// ("Armature/Hips/Spine"; see `ik::bones`). The editor lists the
    /// model's bones to pick from.
    Bone,
    /// A data asset file (`*.asset.ron`, see `data_asset`). The field of a
    /// `DataRef<T>`: the editor only offers files holding a `T`.
    DataAsset,
    /// A navigation area's name (Project Settings ▸ Navigation ▸ Areas:
    /// Walkable, Not Walkable, Jump and the project's own).
    NavArea,
    /// A group of an Audio Mixer (`audio_mixer`): `"<mixer file>#<group>"`,
    /// Unity's AudioSource Output. The editor lists every mixer's groups.
    MixerGroup,
    /// A property clip file (`*.anim.ron`, made in the Animation window).
    PropertyClip,
}

/// How the editor's Inspector lays out a struct (a type-level attribute:
/// `#[reflect(@editor_runtime::asset_field::InspectorLayout::EventAction)]`).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorLayout {
    /// One entry of an event list, drawn like Unity's UnityEvent rows: the
    /// `action` and its `function` (or `scene`) on one line, the `target`
    /// object under it. The struct has those four fields: `target`
    /// (AssetField::Object), `action` (an enum; `CallFunction` shows the
    /// function, `LoadScene` the scene), `function`
    /// (AssetField::ScriptFunction), `scene` (AssetField::Scene).
    EventAction,
}

/// What a file in the assets folder is, by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Scene,
    Material,
    PhysicsMaterial,
    /// An Animator Controller (`*.animator.ron`).
    AnimatorController,
    /// A property clip (`*.anim.ron`, the Animation window's).
    PropertyClip,
    /// A data asset: a game type's value (`*.asset.ron`, see `data_asset`).
    DataAsset,
    /// A component's saved values (the editor's Presets).
    Preset,
    /// An Audio Mixer (`*.mixer.ron`).
    AudioMixer,
    Model,
    Image,
    Audio,
    Script,
    Shader,
    Font,
    Data,
    /// A glTF's binary buffer (`.bin`).
    ModelData,
    Other,
}

/// What an asset file is, by its name (the one list of extensions the editor
/// uses: the Assets panel, `editor.list_assets`, object fields).
pub fn file_kind(path: &str) -> FileKind {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".scn.ron") || lower.ends_with(".scn") {
        return FileKind::Scene;
    }
    if lower.ends_with(".material.ron") {
        return FileKind::Material;
    }
    if lower.ends_with(".physics.ron") {
        return FileKind::PhysicsMaterial;
    }
    if lower.ends_with(".preset.ron") {
        return FileKind::Preset;
    }
    if lower.ends_with(".animator.ron") {
        return FileKind::AnimatorController;
    }
    if lower.ends_with(".anim.ron") {
        return FileKind::PropertyClip;
    }
    if lower.ends_with(".asset.ron") {
        return FileKind::DataAsset;
    }
    if lower.ends_with(".mixer.ron") {
        return FileKind::AudioMixer;
    }
    // A Shader Graph is a shader (it loads as one).
    if lower.ends_with(".shadergraph.ron") {
        return FileKind::Shader;
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "glb" | "gltf" | "obj" | "fbx" => FileKind::Model,
        "png" | "jpg" | "jpeg" | "ktx2" | "hdr" | "exr" | "tga" | "bmp" | "webp" | "dds" | "basis" => FileKind::Image,
        "ogg" | "wav" | "mp3" | "flac" => FileKind::Audio,
        "rhai" | "lua" | "js" => FileKind::Script,
        "wgsl" | "glsl" | "vert" | "frag" => FileKind::Shader,
        "ttf" | "otf" => FileKind::Font,
        "ron" | "json" | "toml" | "yaml" | "yml" | "txt" | "csv" => FileKind::Data,
        "bin" => FileKind::ModelData,
        _ => FileKind::Other,
    }
}

impl AssetField {
    /// The type name shown in the field ("None (Script)").
    pub fn label(self) -> &'static str {
        match self {
            AssetField::Script => "Script",
            AssetField::Material => "Material",
            AssetField::Shader => "Shader",
            AssetField::Effect => "Effect",
            AssetField::Model => "Model",
            AssetField::Prefab => "Prefab",
            AssetField::ModelOrPrefab => "Model or Prefab",
            AssetField::Scene => "Scene",
            AssetField::Image => "Texture",
            AssetField::Audio => "Audio Clip",
            AssetField::Font => "Font",
            AssetField::Object => "Object",
            AssetField::Layer => "Layer",
            AssetField::PhysicsMaterial => "Physics Material",
            AssetField::AnimatorController => "Animator Controller",
            AssetField::ScriptFunction => "Function",
            AssetField::AnimationClip => "Animation Clip",
            AssetField::Bone => "Bone",
            AssetField::DataAsset => "Data Asset",
            AssetField::NavArea => "Navigation Area",
            AssetField::MixerGroup => "Audio Mixer Group",
            AssetField::PropertyClip => "Animation Clip",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            AssetField::Script => "📜",
            AssetField::Material => "🎨",
            AssetField::Shader | AssetField::Effect => "✨",
            AssetField::Model | AssetField::ModelOrPrefab => "📦",
            AssetField::Prefab => "🔷",
            AssetField::Scene => "🎬",
            AssetField::Image => "🖼",
            AssetField::Audio => "🔊",
            AssetField::Font => "🗛",
            AssetField::Object => "▣",
            AssetField::Layer => "📑",
            AssetField::PhysicsMaterial => "◎",
            AssetField::AnimatorController => "▶",
            AssetField::ScriptFunction => "ƒ",
            AssetField::AnimationClip => "▶",
            AssetField::Bone => "▣",
            AssetField::DataAsset => "📄",
            AssetField::NavArea => "📑",
            AssetField::MixerGroup => "🔊",
            AssetField::PropertyClip => "▶",
        }
    }

    /// Whether a file (relative to the assets folder) fits the field. Shader
    /// and Effect both take `.wgsl`; the editor tells them apart by content.
    pub fn accepts(self, path: &str) -> bool {
        let kind = file_kind(path);
        match self {
            AssetField::Script => kind == FileKind::Script,
            AssetField::Material => kind == FileKind::Material,
            AssetField::Shader | AssetField::Effect => kind == FileKind::Shader,
            AssetField::Model => kind == FileKind::Model,
            AssetField::Prefab | AssetField::Scene => kind == FileKind::Scene,
            AssetField::ModelOrPrefab => matches!(kind, FileKind::Model | FileKind::Scene),
            AssetField::Image => kind == FileKind::Image,
            AssetField::Audio => kind == FileKind::Audio,
            AssetField::Font => kind == FileKind::Font,
            AssetField::PhysicsMaterial => kind == FileKind::PhysicsMaterial,
            AssetField::AnimatorController => kind == FileKind::AnimatorController,
            AssetField::DataAsset => kind == FileKind::DataAsset,
            // The value names a group in the file ("file#group"); the editor picks it from a list.
            AssetField::MixerGroup => kind == FileKind::AudioMixer,
            AssetField::PropertyClip => kind == FileKind::PropertyClip,
            // A model dropped on a clip field gives its first clip.
            AssetField::AnimationClip => kind == FileKind::Model,
            AssetField::Object | AssetField::Layer | AssetField::ScriptFunction | AssetField::Bone | AssetField::NavArea => false,
        }
    }

    /// The marked fields of a struct type: (field index, name, kind).
    pub fn fields_of(info: &TypeInfo) -> Vec<(usize, &'static str, AssetField)> {
        let TypeInfo::Struct(s) = info else { return Vec::new() };
        s.iter().enumerate().filter_map(|(i, f)| f.get_attribute::<AssetField>().map(|a| (i, f.name(), *a))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::reflect::Typed;

    #[derive(Reflect, Default)]
    struct Door {
        #[reflect(@AssetField::Script)]
        script: String,
        open: bool,
        #[reflect(@AssetField::Object)]
        key_holder: String,
    }

    #[test]
    fn marked_fields_are_found() {
        let fields = AssetField::fields_of(Door::type_info());
        assert_eq!(fields, vec![(0, "script", AssetField::Script), (2, "key_holder", AssetField::Object)]);
    }

    #[test]
    fn files_are_told_apart() {
        assert!(AssetField::Script.accepts("scripts/door.rhai"));
        assert!(!AssetField::Script.accepts("scripts/door.wgsl"));
        assert!(AssetField::Material.accepts("materials/gold.material.ron"));
        assert!(!AssetField::Scene.accepts("materials/gold.material.ron"));
        assert!(AssetField::Prefab.accepts("prefabs/lamp.scn.ron"));
        assert!(AssetField::ModelOrPrefab.accepts("models/crate.glb") && AssetField::ModelOrPrefab.accepts("prefabs/coin.scn.ron"));
        assert!(AssetField::Image.accepts("textures/Brick.PNG"));
        assert!(!AssetField::Object.accepts("anything.rhai"));
        assert_eq!(file_kind("models/robot.bin"), FileKind::ModelData);
        assert!(AssetField::AnimatorController.accepts("animators/hero.animator.ron"));
        assert!(!AssetField::AnimatorController.accepts("materials/gold.material.ron"));
        assert_eq!(file_kind("animators/Hero.ANIMATOR.RON"), FileKind::AnimatorController);
        assert!(AssetField::DataAsset.accepts("data/weapons.asset.ron"));
        assert!(!AssetField::DataAsset.accepts("data/notes.ron"));
        assert_eq!(file_kind("data/notes.ron"), FileKind::Data);
        assert_eq!(file_kind("audio/Main.MIXER.ron"), FileKind::AudioMixer);
        assert!(AssetField::MixerGroup.accepts("audio/main.mixer.ron"));
        assert!(AssetField::PropertyClip.accepts("animations/door_open.anim.ron"));
        assert!(!AssetField::PropertyClip.accepts("models/run.anim.glb"));
    }
}
