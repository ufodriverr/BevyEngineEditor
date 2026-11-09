//! Avatar Masks (`*.mask.ron`, Unity's Avatar Mask): which bones an
//! Animator layer drives. A mask lists the bone paths it includes (node
//! names from the model's top node down, joined by `/`, e.g.
//! `"root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_Neck_04"`);
//! every other bone is left to the layers below. The editor ticks them in a
//! tree of a model's bones (Inspector), remembered in `model`.
//!
//! ```ron
//! (
//!     model: "models/Fox.glb",
//!     bones: ["root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_Neck_04", ".../b_Head_05"],
//! )
//! ```

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// File extension of Avatar Masks (without the leading dot).
pub const MASK_EXTENSION: &str = "mask.ron";

pub fn is_mask_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".mask.ron")
}

/// An Avatar Mask file's contents.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct AvatarMask {
    /// The model whose bone tree the editor shows (relative to assets/).
    pub model: String,
    /// The bone paths the layer drives (see the module docs).
    pub bones: Vec<String>,
}

/// A bone path the way masks write it: `/`-separated, no leading or trailing `/`.
pub fn normalize_path(path: &str) -> String {
    path.trim().replace('\\', "/").trim_matches('/').to_string()
}

impl AvatarMask {
    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::default().struct_names(false);
        ron::ser::to_string_pretty(self, config).unwrap_or_default()
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str::<Self>(text).map_err(|e| e.to_string())
    }

    /// Whether the layer drives the bone at `path` (its names from the model
    /// object down). The path may have more names above the mask's (the
    /// scene's own root), so a mask path matches the end of it.
    pub fn includes(&self, path: &str) -> bool {
        let path = normalize_path(path);
        self.bones.iter().any(|b| {
            let b = normalize_path(b);
            !b.is_empty() && (path == b || path.ends_with(&format!("/{b}")))
        })
    }

    /// Tick or untick a bone and everything under it (`all`: the model's
    /// bone paths), as the Inspector's tree does.
    pub fn set_subtree(&mut self, root: &str, on: bool, all: &[String]) {
        let root = normalize_path(root);
        let under = |p: &str| p == root || p.starts_with(&format!("{root}/"));
        self.bones.retain(|b| !under(&normalize_path(b)));
        if on {
            let mut add: Vec<String> = all.iter().map(|p| normalize_path(p)).filter(|p| under(p)).collect();
            if add.is_empty() {
                add.push(root);
            }
            self.bones.extend(add);
        }
        self.sort(all);
    }

    /// The bones in the model's order (`all`), unknown ones at the end.
    pub fn sort(&mut self, all: &[String]) {
        let place = |b: &String| all.iter().position(|p| normalize_path(p) == normalize_path(b)).unwrap_or(usize::MAX);
        self.bones.sort_by_key(place);
        self.bones.dedup();
    }
}

/// An Avatar Mask file, loaded.
#[derive(Asset, TypePath, Clone, Debug, Default)]
pub struct AvatarMaskAsset(pub AvatarMask);

#[derive(Default, TypePath)]
pub struct AvatarMaskLoader;

impl AssetLoader for AvatarMaskLoader {
    type Asset = AvatarMaskAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), load_context: &mut LoadContext<'_>) -> Result<AvatarMaskAsset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
        let m = AvatarMask::from_ron(text).map_err(|e| std::io::Error::other(format!("{}: {e}", load_context.path())))?;
        Ok(AvatarMaskAsset(m))
    }

    fn extensions(&self) -> &[&str] {
        &[MASK_EXTENSION]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_Neck_04/b_Head_05";

    fn fox() -> Vec<String> {
        let spine = "root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03";
        vec![
            "root".into(),
            "root/_rootJoint".into(),
            "root/_rootJoint/b_Root_00".into(),
            "root/_rootJoint/b_Root_00/b_Hip_01".into(),
            "root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02".into(),
            spine.into(),
            format!("{spine}/b_Neck_04"),
            HEAD.into(),
            format!("{spine}/b_RightUpperArm_06"),
            "fox".into(),
        ]
    }

    #[test]
    fn masks_filter_bones_by_path() {
        let all = fox();
        let mut m = AvatarMask::default();
        m.set_subtree("root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_Neck_04", true, &all);
        assert_eq!(m.bones.len(), 2, "the neck and the head under it: {:?}", m.bones);
        assert!(m.includes(HEAD));
        assert!(m.includes(&format!("/{HEAD}/")), "slashes around don't matter");
        // A path with the scene's own root above the model's top node.
        assert!(m.includes(&format!("Scene Root/{HEAD}")));
        assert!(!m.includes("root/_rootJoint/b_Root_00/b_Hip_01"));
        assert!(!m.includes("b_Head_05"), "a bare name is not the path");
        assert!(!m.includes(&format!("{HEAD}2")));
        // Unticking the neck unticks its subtree.
        m.set_subtree("root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_Neck_04", false, &all);
        assert!(m.bones.is_empty());
        // Ticking the top ticks everything under it, in the model's order.
        m.set_subtree("root", true, &all);
        assert_eq!(m.bones, all[..9].to_vec());
        assert!(!m.includes("fox"));
        assert!(AvatarMask::default().bones.is_empty() && !AvatarMask::default().includes("root"));
    }

    #[test]
    fn mask_files_round_trip() {
        let m = AvatarMask { model: "models/Fox.glb".into(), bones: vec![HEAD.into()] };
        assert_eq!(AvatarMask::from_ron(&m.to_ron()).unwrap(), m);
        assert_eq!(AvatarMask::from_ron("()").unwrap(), AvatarMask::default());
        assert!(is_mask_file("animators/Head.MASK.ron") && !is_mask_file("a.animator.ron"));
    }
}
