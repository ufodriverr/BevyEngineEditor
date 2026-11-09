//! Texture import settings, like Unity's texture Import Settings: Texture
//! Type, sRGB, alpha, mip maps, wrap / filter / aniso and Max Size.
//!
//! The settings live in Bevy's own per-asset meta file beside the image
//! (`textures/grass.png.meta`), which names [`TextureImportLoader`] as the
//! loader. Bevy reads meta files on every load (`AssetMetaCheck::Always`, set
//! explicitly by the editor and the player), so the editor and a built game
//! load the image the same way; builds copy the `.meta` files with the
//! assets. An image without a meta file loads with Bevy's `ImageLoader` and
//! its defaults, which [`TextureImportSettings::default`] describes.
//!
//! What Bevy's `ImageLoaderSettings` covers (sRGB, the sampler, asset usage)
//! is passed on; the rest is done here on the decoded pixels, for 8-bit
//! images (everything PNG / JPEG decode to except 16-bit PNGs): Alpha Source,
//! Alpha Is Transparency (colour dilated into transparent pixels), Max Size
//! (area-average downscale in linear light) and Generate Mip Maps (box
//! filtered chain, renormalised for normal maps). Bevy has no runtime mip
//! generation and no texture compressor at load time; compression is not
//! offered.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use bevy::asset::io::Reader;
use bevy::asset::meta::{AssetAction, AssetActionMinimal, AssetMeta, AssetMetaMinimal};
use bevy::asset::{AssetLoader, LoadContext, RenderAssetUsages};
use bevy::image::{
    CompressedImageFormats, ImageAddressMode, ImageFilterMode, ImageLoader, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor,
    ImageType,
};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use bevy::render::render_resource::{Extent3d, TextureFormat, TextureUsages};
use serde::{Deserialize, Serialize};

/// Bevy's meta file suffix: `grass.png` → `grass.png.meta`.
pub const META_SUFFIX: &str = ".meta";

/// Max Size choices (Unity's list). The largest is the default: no image a
/// GPU can hold is bigger, so nothing is downscaled.
pub const MAX_SIZES: [u32; 10] = [32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384];
/// Largest anisotropy wgpu accepts.
pub const MAX_ANISO: u16 = 16;

/// Image files these settings apply to (decoded by the `image` crate; KTX2
/// / DDS carry their own format and mip maps).
pub fn supports_import_settings(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    l.ends_with(".png") || l.ends_with(".jpg") || l.ends_with(".jpeg")
}

/// A Bevy meta file (hidden in the editor's Assets panel; moves and deletes
/// with its asset).
pub fn is_meta_file(name: &str) -> bool {
    name.ends_with(META_SUFFIX)
}

/// `textures/grass.png` → `textures/grass.png.meta` beside it.
pub fn meta_path(asset: &Path) -> PathBuf {
    let mut s = asset.as_os_str().to_owned();
    s.push(META_SUFFIX);
    PathBuf::from(s)
}

/// Unity's Texture Type. Only the types Bevy can honour are here; the
/// editor lists Unity's others greyed out.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextureType {
    /// Colour textures (albedo, emissive, UI images).
    #[default]
    Default,
    /// Tangent-space normal map: always linear (no sRGB), mip maps keep unit normals.
    NormalMap,
    /// Sprite (2D and UI): Unity's sprite defaults (alpha is transparency,
    /// clamp, no mip maps). The SpriteRenderer draws any texture type.
    Sprite,
}

impl TextureType {
    pub const ALL: [TextureType; 3] = [TextureType::Default, TextureType::NormalMap, TextureType::Sprite];

    pub fn label(self) -> &'static str {
        match self {
            TextureType::Default => "Default",
            TextureType::NormalMap => "Normal map",
            TextureType::Sprite => "Sprite (2D and UI)",
        }
    }
}

/// Unity's Alpha Source.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AlphaSource {
    /// Fully opaque (alpha 255).
    None,
    /// The file's own alpha.
    #[default]
    InputTextureAlpha,
    /// Alpha from the colour's brightness.
    FromGrayScale,
}

impl AlphaSource {
    pub const ALL: [AlphaSource; 3] = [AlphaSource::None, AlphaSource::InputTextureAlpha, AlphaSource::FromGrayScale];

    pub fn label(self) -> &'static str {
        match self {
            AlphaSource::None => "None",
            AlphaSource::InputTextureAlpha => "Input Texture Alpha",
            AlphaSource::FromGrayScale => "From Gray Scale",
        }
    }
}

/// Unity's Wrap Mode, per axis.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WrapMode {
    Repeat,
    /// Bevy's default sampler clamps.
    #[default]
    Clamp,
    Mirror,
}

impl WrapMode {
    pub const ALL: [WrapMode; 3] = [WrapMode::Repeat, WrapMode::Clamp, WrapMode::Mirror];

    pub fn label(self) -> &'static str {
        match self {
            WrapMode::Repeat => "Repeat",
            WrapMode::Clamp => "Clamp",
            WrapMode::Mirror => "Mirror",
        }
    }

    pub fn address_mode(self) -> ImageAddressMode {
        match self {
            WrapMode::Repeat => ImageAddressMode::Repeat,
            WrapMode::Clamp => ImageAddressMode::ClampToEdge,
            WrapMode::Mirror => ImageAddressMode::MirrorRepeat,
        }
    }

    fn from_address_mode(mode: ImageAddressMode) -> Self {
        match mode {
            ImageAddressMode::Repeat => WrapMode::Repeat,
            ImageAddressMode::MirrorRepeat => WrapMode::Mirror,
            ImageAddressMode::ClampToEdge | ImageAddressMode::ClampToBorder => WrapMode::Clamp,
        }
    }
}

/// Unity's Filter Mode.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FilterMode {
    /// Nearest texel (pixel art).
    Point,
    /// Linear within a mip level, nearest between levels.
    Bilinear,
    /// Linear within and between mip levels (Bevy's default sampler).
    #[default]
    Trilinear,
}

impl FilterMode {
    pub const ALL: [FilterMode; 3] = [FilterMode::Point, FilterMode::Bilinear, FilterMode::Trilinear];

    pub fn label(self) -> &'static str {
        match self {
            FilterMode::Point => "Point (no filter)",
            FilterMode::Bilinear => "Bilinear",
            FilterMode::Trilinear => "Trilinear",
        }
    }
}

/// One image's import settings: the loader settings of its `.meta` file.
/// Missing fields read as the default, which is how Bevy loads an image
/// without a meta file.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct TextureImportSettings {
    pub texture_type: TextureType,
    /// sRGB (Color Texture). Ignored for a normal map (always linear).
    pub srgb: bool,
    pub alpha_source: AlphaSource,
    /// Fill the colour of fully transparent pixels from their nearest
    /// visible neighbour, so filtering and mip maps don't bleed dark edges.
    pub alpha_is_transparency: bool,
    /// Read/Write Enabled: keep the pixels on the CPU after upload (Bevy's
    /// `RenderAssetUsages::MAIN_WORLD`), e.g. for code that reads them.
    pub read_write: bool,
    pub generate_mip_maps: bool,
    pub wrap_u: WrapMode,
    pub wrap_v: WrapMode,
    pub filter_mode: FilterMode,
    /// Aniso Level, 1 (off) to 16. wgpu allows it only with all filters
    /// linear, so it applies with Trilinear only.
    pub aniso_level: u16,
    /// Longest side after import; larger images are downscaled.
    pub max_size: u32,
}

impl Default for TextureImportSettings {
    /// What Bevy does with no meta file: sRGB, Bevy's default sampler
    /// (linear, clamped), no mip maps, pixels kept on the CPU, full size.
    fn default() -> Self {
        Self {
            texture_type: TextureType::Default,
            srgb: true,
            alpha_source: AlphaSource::InputTextureAlpha,
            alpha_is_transparency: false,
            read_write: true,
            generate_mip_maps: false,
            wrap_u: WrapMode::Clamp,
            wrap_v: WrapMode::Clamp,
            filter_mode: FilterMode::Trilinear,
            aniso_level: 1,
            max_size: MAX_SIZES[MAX_SIZES.len() - 1],
        }
    }
}

impl TextureImportSettings {
    /// The texture is sampled as sRGB colour (a normal map never is).
    pub fn effective_srgb(&self) -> bool {
        self.srgb && self.texture_type != TextureType::NormalMap
    }

    /// The anisotropy actually used: 1 unless the filter is Trilinear
    /// (wgpu rejects anisotropy with any nearest filter).
    pub fn effective_aniso(&self) -> u16 {
        if self.filter_mode == FilterMode::Trilinear { self.aniso_level.clamp(1, MAX_ANISO) } else { 1 }
    }

    /// Switch the Texture Type and take its defaults, as Unity's Inspector
    /// does: a normal map is linear, a sprite is clamped with alpha as
    /// transparency and no mip maps.
    pub fn set_texture_type(&mut self, texture_type: TextureType) {
        self.texture_type = texture_type;
        match texture_type {
            TextureType::Default => {
                self.srgb = true;
                self.alpha_is_transparency = false;
                self.generate_mip_maps = true;
            }
            TextureType::NormalMap => {
                self.srgb = false;
                self.alpha_is_transparency = false;
                self.generate_mip_maps = true;
            }
            TextureType::Sprite => {
                self.srgb = true;
                self.alpha_is_transparency = true;
                self.generate_mip_maps = false;
                self.wrap_u = WrapMode::Clamp;
                self.wrap_v = WrapMode::Clamp;
            }
        }
    }

    /// Bevy's sampler for these settings.
    pub fn sampler_descriptor(&self) -> ImageSamplerDescriptor {
        let (mag, min, mip) = match self.filter_mode {
            FilterMode::Point => (ImageFilterMode::Nearest, ImageFilterMode::Nearest, ImageFilterMode::Nearest),
            FilterMode::Bilinear => (ImageFilterMode::Linear, ImageFilterMode::Linear, ImageFilterMode::Nearest),
            FilterMode::Trilinear => (ImageFilterMode::Linear, ImageFilterMode::Linear, ImageFilterMode::Linear),
        };
        ImageSamplerDescriptor {
            address_mode_u: self.wrap_u.address_mode(),
            address_mode_v: self.wrap_v.address_mode(),
            // A 2D texture has no W; set like U.
            address_mode_w: self.wrap_u.address_mode(),
            mag_filter: mag,
            min_filter: min,
            mipmap_filter: mip,
            anisotropy_clamp: self.effective_aniso(),
            ..default()
        }
    }

    /// Where the decoded image lives: Read/Write keeps a CPU copy.
    pub fn asset_usage(&self) -> RenderAssetUsages {
        if self.read_write { RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD } else { RenderAssetUsages::RENDER_WORLD }
    }

    /// Bevy's own loader settings for the part Bevy does itself.
    pub fn image_loader_settings(&self) -> ImageLoaderSettings {
        ImageLoaderSettings {
            is_srgb: self.effective_srgb(),
            sampler: ImageSampler::Descriptor(self.sampler_descriptor()),
            asset_usage: self.asset_usage(),
            ..default()
        }
    }

    /// Settings matching a meta file written for Bevy's `ImageLoader`
    /// (`ImageSampler::Default` is Bevy's default sampler: linear, clamped).
    pub fn from_image_loader_settings(s: &ImageLoaderSettings) -> Self {
        let mut out = Self { srgb: s.is_srgb, read_write: s.asset_usage.contains(RenderAssetUsages::MAIN_WORLD), ..default() };
        if let ImageSampler::Descriptor(d) = &s.sampler {
            out.wrap_u = WrapMode::from_address_mode(d.address_mode_u);
            out.wrap_v = WrapMode::from_address_mode(d.address_mode_v);
            out.filter_mode = match (d.min_filter, d.mipmap_filter) {
                (ImageFilterMode::Nearest, _) => FilterMode::Point,
                (ImageFilterMode::Linear, ImageFilterMode::Nearest) => FilterMode::Bilinear,
                (ImageFilterMode::Linear, ImageFilterMode::Linear) => FilterMode::Trilinear,
            };
            out.aniso_level = d.anisotropy_clamp.clamp(1, MAX_ANISO);
        }
        out
    }

    /// Something has to be done to the pixels (not just the sampler) for
    /// an image of `width` x `height`.
    pub fn needs_pixel_work(&self, width: u32, height: u32) -> bool {
        self.alpha_source != AlphaSource::InputTextureAlpha
            || self.alpha_is_transparency
            || self.generate_mip_maps
            || width.max(height) > self.max_size.max(1)
    }
}

// ---- Meta files ----------------------------------------------------------------

/// The `.meta` file text for `settings` (Bevy's meta format, naming
/// [`TextureImportLoader`]).
pub fn meta_text(settings: &TextureImportSettings) -> String {
    let meta = AssetMeta::<TextureImportLoader, ()>::new(AssetAction::Load {
        loader: TextureImportLoader::type_path().to_string(),
        settings: settings.clone(),
    });
    // Bevy writes "\n" on every OS; so do we.
    ron::ser::to_string_pretty(&meta, ron::ser::PrettyConfig::default().new_line("\n")).unwrap_or_default()
}

/// Settings from a meta file's text: ours, or one written for Bevy's
/// `ImageLoader` (converted). Another loader, `Process` or `Ignore` is an error.
pub fn settings_from_meta(text: &[u8]) -> Result<TextureImportSettings, String> {
    let minimal: AssetMetaMinimal = ron::de::from_bytes(text).map_err(|e| e.to_string())?;
    let loader = match minimal.asset {
        AssetActionMinimal::Load { loader } => loader,
        AssetActionMinimal::Process { processor } => return Err(format!("the meta file asks for the asset processor ({processor})")),
        AssetActionMinimal::Ignore => return Err("the meta file says Ignore".into()),
    };
    if loader == TextureImportLoader::type_path() {
        let meta = AssetMeta::<TextureImportLoader, ()>::deserialize(text).map_err(|e| e.to_string())?;
        if let AssetAction::Load { settings, .. } = meta.asset {
            return Ok(settings);
        }
    } else if loader == ImageLoader::type_path() {
        let meta = AssetMeta::<ImageLoader, ()>::deserialize(text).map_err(|e| e.to_string())?;
        if let AssetAction::Load { settings, .. } = meta.asset {
            return Ok(TextureImportSettings::from_image_loader_settings(&settings));
        }
    }
    Err(format!("the meta file names another loader ({loader})"))
}

/// The settings saved for the image file `image` (absolute path): `None`
/// without a meta file (Bevy's defaults apply).
pub fn read_settings(image: &Path) -> Result<Option<TextureImportSettings>, String> {
    match std::fs::read(meta_path(image)) {
        Ok(bytes) => settings_from_meta(&bytes).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Write the image's meta file. Reload the image afterwards
/// (`AssetServer::reload`) for loaded users to pick it up.
pub fn write_settings(image: &Path, settings: &TextureImportSettings) -> Result<(), String> {
    std::fs::write(meta_path(image), meta_text(settings)).map_err(|e| e.to_string())
}

// ---- The loader -----------------------------------------------------------------

/// Loads an image with [`TextureImportSettings`]. It claims no file
/// extensions: only meta files that name it pick it, so images without
/// one keep Bevy's `ImageLoader`.
#[derive(Default, TypePath)]
pub struct TextureImportLoader;

impl AssetLoader for TextureImportLoader {
    type Asset = Image;
    type Settings = TextureImportSettings;
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, settings: &TextureImportSettings, load_context: &mut LoadContext<'_>) -> Result<Image, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let path = load_context.path().to_string();
        let ext = load_context.path().path().extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        let bevy = settings.image_loader_settings();
        let image = Image::from_buffer(&bytes, ImageType::Extension(&ext), CompressedImageFormats::NONE, bevy.is_srgb, bevy.sampler, bevy.asset_usage)
            .map_err(|e| std::io::Error::other(format!("{path}: {e}")))?;
        Ok(apply_to_image(image, settings, &path))
    }
}

/// The pixel part of the settings on a decoded image: alpha, Max Size and
/// mip maps (8-bit RGBA only; other formats are left as they are, with a
/// warning naming what was skipped).
pub fn apply_to_image(mut image: Image, settings: &TextureImportSettings, path: &str) -> Image {
    let format = image.texture_descriptor.format;
    let (width, height) = (image.width(), image.height());
    if !settings.needs_pixel_work(width, height) {
        return image;
    }
    let srgb = match format {
        TextureFormat::Rgba8UnormSrgb => true,
        TextureFormat::Rgba8Unorm => false,
        other => {
            warn!("{path}: decodes to {other:?}; Alpha Source, Alpha Is Transparency, Max Size and Generate Mip Maps apply to 8-bit images only and were skipped");
            return image;
        }
    };
    let Some(data) = image.data.take() else { return image };
    let (data, w, h) = process_rgba8(data, width, height, settings, settings.max_size, srgb);
    let (data, levels) = if settings.generate_mip_maps {
        mip_chain(data, w, h, srgb, settings.texture_type == TextureType::NormalMap)
    } else {
        (data, 1)
    };
    image.texture_descriptor.size = Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    image.texture_descriptor.mip_level_count = levels;
    if levels > 1 {
        // Bevy re-uploads a reloaded image into the old texture when the
        // descriptor is unchanged and allows COPY_DST, but writes level 0
        // only: without it a reload (Apply) gets a new texture with every
        // level. wgpu adds COPY_DST for the initial upload itself.
        image.texture_descriptor.usage.remove(TextureUsages::COPY_DST);
    }
    image.data = Some(data);
    image
}

/// A reloaded image (Apply in the editor, or a changed file) can change
/// size (Max Size), so sprite sheets cut from the old size are cut again:
/// `sync_sprites` rebuilds the frame grid of sprites marked pending. Bevy's
/// `AssetEvent::Modified` is the trigger.
pub fn refresh_sprite_sheets(
    mut commands: Commands,
    mut events: MessageReader<AssetEvent<Image>>,
    sprites: Query<(Entity, &Sprite), With<crate::components::SpriteRenderer>>,
) {
    let modified: Vec<AssetId<Image>> = events
        .read()
        .filter_map(|e| match e {
            AssetEvent::Modified { id } => Some(*id),
            _ => None,
        })
        .collect();
    if modified.is_empty() {
        return;
    }
    for (entity, sprite) in &sprites {
        if sprite.texture_atlas.is_some() && modified.contains(&sprite.image.id()) {
            commands.entity(entity).insert(crate::sync::SpriteSheetPending);
        }
    }
}

// ---- Pixels (RGBA8, pure) ---------------------------------------------------------

fn srgb_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        })
    })
}

fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

/// Alpha Source on RGBA8 pixels.
pub fn apply_alpha_source(data: &mut [u8], source: AlphaSource) {
    match source {
        AlphaSource::InputTextureAlpha => {}
        AlphaSource::None => data.chunks_exact_mut(4).for_each(|p| p[3] = 255),
        AlphaSource::FromGrayScale => data.chunks_exact_mut(4).for_each(|p| {
            p[3] = ((77 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32 + 128) >> 8) as u8;
        }),
    }
}

/// Alpha Is Transparency: every fully transparent pixel takes the colour
/// of its nearest visible pixel (breadth-first from all visible pixels, 8
/// neighbours), its alpha stays 0. Without any visible pixel nothing changes.
pub fn dilate_transparent(data: &mut [u8], width: u32, height: u32) {
    let (w, h) = (width as usize, height as usize);
    let n = w * h;
    if data.len() < n * 4 {
        return;
    }
    let mut filled: Vec<bool> = (0..n).map(|i| data[i * 4 + 3] != 0).collect();
    let mut queue: VecDeque<u32> = (0..n as u32).filter(|&i| filled[i as usize]).collect();
    if queue.is_empty() || queue.len() == n {
        return;
    }
    while let Some(i) = queue.pop_front() {
        let i = i as usize;
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                continue;
            }
            let j = ny as usize * w + nx as usize;
            if filled[j] {
                continue;
            }
            filled[j] = true;
            data.copy_within(i * 4..i * 4 + 3, j * 4);
            queue.push_back(j as u32);
        }
    }
}

/// The size after Max Size: the longest side at most `max_size`, the
/// aspect kept, each side at least 1.
pub fn imported_size(width: u32, height: u32, max_size: u32) -> (u32, u32) {
    let max_size = max_size.max(1);
    let longest = width.max(height);
    if longest <= max_size {
        return (width, height);
    }
    let scale = max_size as f64 / longest as f64;
    (((width as f64 * scale).round() as u32).max(1), ((height as f64 * scale).round() as u32).max(1))
}

/// Area-average resample of RGBA8 pixels to a smaller (or equal) size;
/// colour is averaged in linear light when `srgb`, alpha as it is.
pub fn downscale(src: &[u8], width: u32, height: u32, new_width: u32, new_height: u32, srgb: bool) -> Vec<u8> {
    let (w, h, nw, nh) = (width as usize, height as usize, new_width.max(1) as usize, new_height.max(1) as usize);
    // For each output column / row: the source texels it covers, with weights summing to 1.
    let spans = |src_len: usize, dst_len: usize| -> Vec<Vec<(usize, f32)>> {
        let scale = src_len as f64 / dst_len as f64;
        (0..dst_len)
            .map(|o| {
                let (a, b) = (o as f64 * scale, (o + 1) as f64 * scale);
                let mut taps = Vec::new();
                let mut s = a.floor() as usize;
                while (s as f64) < b && s < src_len {
                    let cover = b.min(s as f64 + 1.0) - a.max(s as f64);
                    if cover > 0.0 {
                        taps.push((s, (cover / scale) as f32));
                    }
                    s += 1;
                }
                taps
            })
            .collect()
    };
    let (xs, ys) = (spans(w, nw), spans(h, nh));
    let lut = srgb_lut();
    let decode = |c: u8, channel: usize| if srgb && channel < 3 { lut[c as usize] } else { c as f32 / 255.0 };
    let mut out = vec![0u8; nw * nh * 4];
    let mut line = vec![0f32; w * 4];
    let mut acc = vec![0f32; nw * 4];
    for (oy, yspan) in ys.iter().enumerate() {
        acc.fill(0.0);
        for &(sy, wy) in yspan {
            let row = &src[sy * w * 4..(sy + 1) * w * 4];
            for (k, v) in line.iter_mut().enumerate() {
                *v = decode(row[k], k % 4);
            }
            for (ox, xspan) in xs.iter().enumerate() {
                for &(sx, wx) in xspan {
                    for c in 0..4 {
                        acc[ox * 4 + c] += wy * wx * line[sx * 4 + c];
                    }
                }
            }
        }
        let dst = &mut out[oy * nw * 4..(oy + 1) * nw * 4];
        for (k, v) in dst.iter_mut().enumerate() {
            let x = acc[k];
            *v = if srgb && k % 4 < 3 { linear_to_srgb(x) } else { (x.clamp(0.0, 1.0) * 255.0).round() as u8 };
        }
    }
    out
}

/// Alpha source, Alpha Is Transparency and Max Size (`max_side`) on RGBA8
/// pixels. Returns the pixels and their size.
pub fn process_rgba8(
    mut data: Vec<u8>,
    width: u32,
    height: u32,
    settings: &TextureImportSettings,
    max_side: u32,
    srgb: bool,
) -> (Vec<u8>, u32, u32) {
    apply_alpha_source(&mut data, settings.alpha_source);
    if settings.alpha_is_transparency {
        dilate_transparent(&mut data, width, height);
    }
    let (w, h) = imported_size(width, height, max_side);
    if (w, h) != (width, height) {
        data = downscale(&data, width, height, w, h, srgb);
    }
    (data, w, h)
}

/// Mip levels of a full chain down to 1 x 1 (wgpu's count).
pub fn mip_level_count(width: u32, height: u32) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}

/// Every mip level after `level0` (each from the one before, area
/// averaged; normals renormalised), appended in wgpu's order. Returns the
/// data and the level count.
pub fn mip_chain(level0: Vec<u8>, width: u32, height: u32, srgb: bool, normal_map: bool) -> (Vec<u8>, u32) {
    let levels = mip_level_count(width, height);
    let mut data = level0;
    let (mut w, mut h, mut start) = (width, height, 0usize);
    for _ in 1..levels {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut next = downscale(&data[start..start + (w * h * 4) as usize], w, h, nw, nh, srgb);
        if normal_map {
            renormalize(&mut next);
        }
        start = data.len();
        data.extend_from_slice(&next);
        (w, h) = (nw, nh);
    }
    (data, levels)
}

/// Normal-map texels back to unit length after averaging.
fn renormalize(data: &mut [u8]) {
    for p in data.chunks_exact_mut(4) {
        let v = [p[0], p[1], p[2]].map(|c| c as f32 / 255.0 * 2.0 - 1.0);
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if len > 1e-6 {
            for c in 0..3 {
                p[c] = (((v[c] / len) + 1.0) * 0.5 * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// A glTF's external textures with Import Settings
// ---------------------------------------------------------------------------

/// Whether the meta file `text` names [`TextureImportLoader`] (an image
/// with Import Settings).
pub fn names_import_loader(text: &[u8]) -> bool {
    ron::de::from_bytes::<AssetMetaMinimal>(text)
        .is_ok_and(|m| matches!(m.asset, AssetActionMinimal::Load { ref loader } if loader == TextureImportLoader::type_path()))
}

/// A glTF image URI with its `%XX` escapes decoded (as the glTF loader
/// reads it); `None` when an escape is broken.
pub fn decode_uri(uri: &str) -> Option<String> {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = uri.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A `.gltf`'s external textures that have Import Settings, loaded as they
/// are. Bevy's glTF loader asks for every external texture with Bevy's
/// `ImageLoaderSettings` (sRGB, the glTF's sampler), but an image whose
/// `.meta` names [`TextureImportLoader`] has settings of another type, so
/// Bevy logged a settings-type error on every load. As in Unity, the
/// texture's own Import Settings win: when a glTF starts loading
/// (`on_root`, before its textures), this handler loads those textures
/// itself without settings, so the glTF loader's request finds them loading
/// and asks for nothing. Textures without Import Settings are left to the
/// glTF loader (its sRGB and sampler apply, as before).
#[derive(Clone)]
pub struct ImportedGltfTextures {
    /// The project's assets folder (where the `.meta` files are).
    assets_dir: PathBuf,
    /// The textures loaded for the glTF being loaded, held while it loads
    /// (only kept, never read).
    #[allow(dead_code)]
    held: Vec<Handle<Image>>,
}

impl bevy::gltf::extensions::GltfExtensionHandler for ImportedGltfTextures {
    fn dyn_clone(&self) -> Box<dyn bevy::gltf::extensions::ErasedGltfExtensionHandler> {
        Box::new(Self { assets_dir: self.assets_dir.clone(), held: Vec::new() })
    }

    fn on_root(&mut self, load_context: &mut LoadContext<'_>, gltf: &bevy::gltf::gltf::Gltf, _settings: &bevy::gltf::GltfLoaderSettings) {
        let gltf_path = load_context.path().clone();
        for image in &gltf.document.as_json().images {
            let Some(uri) = image.uri.as_deref().filter(|u| !u.starts_with("data:")).and_then(decode_uri) else { continue };
            let Ok(path) = gltf_path.resolve_embed_str(&uri) else { continue };
            let file = self.assets_dir.join(path.path());
            if std::fs::read(meta_path(&file)).is_ok_and(|text| names_import_loader(&text)) {
                self.held.push(load_context.load::<Image>(path));
            }
        }
    }
}

/// Add [`ImportedGltfTextures`] to Bevy's glTF loader (after `GltfPlugin`;
/// nothing without it).
pub fn load_gltf_textures_with_import_settings(app: &mut App, assets_dir: PathBuf) {
    let Some(handlers) = app.world().get_resource::<bevy::gltf::extensions::GltfExtensionHandlers>() else { return };
    // Building the app: nothing else holds the lock.
    match handlers.0.try_write() {
        Some(mut list) => list.push(Box::new(ImportedGltfTextures { assets_dir, held: Vec::new() })),
        None => warn!("the glTF loader's extension list is busy: a .gltf's textures with Import Settings load with its settings"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::render_resource::TextureDimension;

    #[test]
    fn gltf_textures_with_import_settings_are_told_apart() {
        let ours = meta_text(&TextureImportSettings::default());
        assert!(names_import_loader(ours.as_bytes()));
        let bevy = r#"(meta_format_version: "1.0", asset: Load(loader: "bevy_image::image_loader::ImageLoader", settings: ()))"#;
        assert!(!names_import_loader(bevy.as_bytes()), "Bevy's own image meta: the glTF's settings fit it");
        assert!(!names_import_loader(b"not a meta"));
        assert_eq!(decode_uri("Grass%20Tile.png").as_deref(), Some("Grass Tile.png"));
        assert_eq!(decode_uri("plain/a.png").as_deref(), Some("plain/a.png"));
        assert_eq!(decode_uri("broken%2"), None);
    }

    #[test]
    fn meta_round_trip_and_loader_name() {
        assert_eq!(TextureImportLoader::type_path(), "editor_runtime::texture_import::TextureImportLoader");
        let mut s = TextureImportSettings::default();
        s.set_texture_type(TextureType::Sprite);
        s.filter_mode = FilterMode::Point;
        s.max_size = 256;
        s.wrap_v = WrapMode::Mirror;
        let text = meta_text(&s);
        assert!(text.contains("editor_runtime::texture_import::TextureImportLoader"), "{text}");
        assert!(!text.contains('\r'));
        assert_eq!(settings_from_meta(text.as_bytes()).unwrap(), s);
        // Missing fields are Bevy's defaults.
        let short = r#"(meta_format_version: "1.0", asset: Load(loader: "editor_runtime::texture_import::TextureImportLoader", settings: (max_size: 64)))"#;
        assert_eq!(settings_from_meta(short.as_bytes()).unwrap(), TextureImportSettings { max_size: 64, ..default() });
    }

    #[test]
    fn bevy_image_loader_meta_is_converted() {
        // A meta file as Bevy writes it for its ImageLoader.
        let bevy_settings = ImageLoaderSettings {
            is_srgb: false,
            sampler: ImageSampler::Descriptor(ImageSamplerDescriptor {
                address_mode_u: ImageAddressMode::Repeat,
                address_mode_v: ImageAddressMode::MirrorRepeat,
                ..ImageSamplerDescriptor::nearest()
            }),
            asset_usage: RenderAssetUsages::RENDER_WORLD,
            ..default()
        };
        let meta = AssetMeta::<ImageLoader, ()>::new(AssetAction::Load { loader: ImageLoader::type_path().to_string(), settings: bevy_settings });
        let text = ron::ser::to_string_pretty(&meta, ron::ser::PrettyConfig::default()).unwrap();
        assert_eq!(ImageLoader::type_path(), "bevy_image::image_loader::ImageLoader");
        let s = settings_from_meta(text.as_bytes()).unwrap();
        assert!(!s.srgb && !s.read_write);
        assert_eq!((s.wrap_u, s.wrap_v, s.filter_mode), (WrapMode::Repeat, WrapMode::Mirror, FilterMode::Point));
        let other = r#"(meta_format_version: "1.0", asset: Load(loader: "some::Other", settings: ()))"#;
        assert!(settings_from_meta(other.as_bytes()).is_err());
    }

    #[test]
    fn default_is_what_bevy_does_without_a_meta_file() {
        let ours = TextureImportSettings::default().image_loader_settings();
        let bevy = ImageLoaderSettings::default();
        assert_eq!(ours.is_srgb, bevy.is_srgb);
        assert_eq!(ours.asset_usage, bevy.asset_usage);
        // Bevy's ImagePlugin default sampler is ImageSamplerDescriptor::linear().
        let ImageSampler::Descriptor(d) = ours.sampler else { panic!("explicit sampler") };
        let linear = ImageSamplerDescriptor::linear();
        assert_eq!((d.address_mode_u, d.address_mode_v), (linear.address_mode_u, linear.address_mode_v));
        assert_eq!((d.mag_filter, d.min_filter, d.mipmap_filter), (linear.mag_filter, linear.min_filter, linear.mipmap_filter));
        assert_eq!(d.anisotropy_clamp, 1);
        assert!(!TextureImportSettings::default().needs_pixel_work(16384, 16384));
    }

    #[test]
    fn sampler_mapping() {
        let mut s = TextureImportSettings { wrap_u: WrapMode::Repeat, wrap_v: WrapMode::Mirror, filter_mode: FilterMode::Point, aniso_level: 8, ..default() };
        let d = s.sampler_descriptor();
        assert_eq!((d.address_mode_u, d.address_mode_v), (ImageAddressMode::Repeat, ImageAddressMode::MirrorRepeat));
        assert_eq!((d.mag_filter, d.min_filter, d.mipmap_filter), (ImageFilterMode::Nearest, ImageFilterMode::Nearest, ImageFilterMode::Nearest));
        // wgpu: anisotropy needs every filter linear.
        assert_eq!(d.anisotropy_clamp, 1);
        s.filter_mode = FilterMode::Bilinear;
        let d = s.sampler_descriptor();
        assert_eq!((d.min_filter, d.mipmap_filter, d.anisotropy_clamp), (ImageFilterMode::Linear, ImageFilterMode::Nearest, 1));
        s.filter_mode = FilterMode::Trilinear;
        assert_eq!(s.sampler_descriptor().anisotropy_clamp, 8);
        s.aniso_level = 99;
        assert_eq!(s.sampler_descriptor().anisotropy_clamp, MAX_ANISO);
        s.read_write = false;
        assert_eq!(s.image_loader_settings().asset_usage, RenderAssetUsages::RENDER_WORLD);
    }

    #[test]
    fn normal_map_is_always_linear() {
        let mut s = TextureImportSettings::default();
        s.set_texture_type(TextureType::NormalMap);
        assert!(!s.srgb && !s.effective_srgb() && s.generate_mip_maps);
        assert!(!s.image_loader_settings().is_srgb);
        // Even with the flag set by hand.
        s.srgb = true;
        assert!(!s.image_loader_settings().is_srgb);
        s.set_texture_type(TextureType::Default);
        assert!(s.image_loader_settings().is_srgb);
        s.set_texture_type(TextureType::Sprite);
        assert!(s.alpha_is_transparency && !s.generate_mip_maps && s.wrap_u == WrapMode::Clamp && s.wrap_v == WrapMode::Clamp);
    }

    #[test]
    fn alpha_source_and_dilation() {
        let mut px = vec![10, 20, 30, 40, 255, 255, 255, 0];
        apply_alpha_source(&mut px, AlphaSource::None);
        assert_eq!((px[3], px[7]), (255, 255));
        let mut px = vec![255, 255, 255, 7, 0, 0, 0, 7];
        apply_alpha_source(&mut px, AlphaSource::FromGrayScale);
        assert_eq!((px[3], px[7]), (255, 0));
        // 3 x 1: a red visible pixel on the left, two transparent ones.
        let mut px = vec![200, 0, 0, 255, 0, 0, 0, 0, 0, 9, 0, 0];
        dilate_transparent(&mut px, 3, 1);
        assert_eq!(px, vec![200, 0, 0, 255, 200, 0, 0, 0, 200, 0, 0, 0]);
        // Nothing visible: unchanged.
        let mut none = vec![1, 2, 3, 0, 4, 5, 6, 0];
        dilate_transparent(&mut none, 2, 1);
        assert_eq!(none, vec![1, 2, 3, 0, 4, 5, 6, 0]);
    }

    #[test]
    fn max_size_downscales_keeping_aspect() {
        assert_eq!(imported_size(4096, 2048, 1024), (1024, 512));
        assert_eq!(imported_size(300, 200, 512), (300, 200));
        assert_eq!(imported_size(4000, 3, 64), (64, 1));
        // 4 x 2 → 2 x 1 averages each 2 x 2 block (linear values stay exact).
        let src: Vec<u8> = [[0, 0, 0, 255], [100, 100, 100, 255], [200, 200, 200, 255], [40, 40, 40, 255]]
            .iter()
            .cycle()
            .take(8)
            .flatten()
            .copied()
            .collect();
        let out = downscale(&src, 4, 2, 2, 1, false);
        assert_eq!(out, vec![50, 50, 50, 255, 120, 120, 120, 255]);
        // sRGB averages in linear light: black and white make ~188, not 128.
        let bw = vec![0, 0, 0, 255, 255, 255, 255, 255];
        assert_eq!(downscale(&bw, 2, 1, 1, 1, true)[0], 188);
    }

    #[test]
    fn mips_chain_and_image() {
        assert_eq!(mip_level_count(256, 256), 9);
        assert_eq!(mip_level_count(5, 3), 3);
        assert_eq!(mip_level_count(1, 1), 1);
        let (data, levels) = mip_chain(vec![255; 4 * 4 * 4], 4, 4, true, false);
        assert_eq!((levels, data.len()), (3, (16 + 4 + 1) * 4));
        assert!(data.iter().all(|&b| b == 255));
        // Normal maps stay unit length: (+x) and (+y) average to a 45° normal.
        let n = vec![255, 128, 128, 255, 128, 255, 128, 255];
        let (data, _) = mip_chain(n, 2, 1, false, true);
        let v: Vec<f32> = data[8..11].iter().map(|&c| c as f32 / 255.0 * 2.0 - 1.0).collect();
        assert!(((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() - 1.0).abs() < 0.02, "{v:?}");

        let image = Image::new(
            Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
            TextureDimension::D2,
            vec![128; 4 * 4 * 4],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        let s = TextureImportSettings { generate_mip_maps: true, max_size: 2, ..default() };
        let image = apply_to_image(image, &s, "test.png");
        assert_eq!((image.width(), image.height(), image.texture_descriptor.mip_level_count), (2, 2, 2));
        assert_eq!(image.data.as_ref().map(Vec::len), Some((4 + 1) * 4));
        assert!(!image.texture_descriptor.usage.contains(TextureUsages::COPY_DST));
        // Other formats are left alone.
        let wide = Image::new(
            Extent3d { width: 2, height: 2, depth_or_array_layers: 1 },
            TextureDimension::D2,
            vec![0; 2 * 2 * 8],
            TextureFormat::Rgba16Unorm,
            RenderAssetUsages::default(),
        );
        let wide = apply_to_image(wide, &s, "wide.png");
        assert_eq!((wide.width(), wide.texture_descriptor.mip_level_count), (2, 1));
    }

    #[test]
    fn meta_paths() {
        assert_eq!(meta_path(Path::new("textures/a.png")), PathBuf::from("textures/a.png.meta"));
        assert!(is_meta_file("a.png.meta") && !is_meta_file("a.png"));
        assert!(supports_import_settings("A.PNG") && supports_import_settings("b.jpeg") && !supports_import_settings("c.ktx2"));
    }
}
