//! The preview pane of the texture Inspector (like Unity's): the image with
//! its applied import settings (alpha, Max Size), channel buttons RGB / R /
//! G / B / A, and the size / format line of the image as Bevy loaded it.
//!
//! The file is decoded on one worker thread (like the Assets grid's
//! thumbnails) and kept at most [`PREVIEW_PX`] on its longest side, so a
//! 4K texture costs one 1 MB texture here. Only the inspected image is
//! kept; a new file, a change on disk or newly applied settings decode it
//! again, and a channel button rebuilds the shown texture from the kept
//! pixels.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy_egui::egui;
use editor_runtime::texture_import::{self, TextureImportSettings};

/// Longest side of the preview's pixels.
pub const PREVIEW_PX: u32 = 512;

/// Which channels the preview shows (Unity's RGB / R / G / B / A buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PreviewChannel {
    /// Colour with alpha, over a checkerboard.
    #[default]
    Rgb,
    Red,
    Green,
    Blue,
    Alpha,
}

impl PreviewChannel {
    pub const ALL: [PreviewChannel; 5] = [PreviewChannel::Rgb, PreviewChannel::Red, PreviewChannel::Green, PreviewChannel::Blue, PreviewChannel::Alpha];

    pub fn label(self) -> &'static str {
        match self {
            PreviewChannel::Rgb => "RGB",
            PreviewChannel::Red => "R",
            PreviewChannel::Green => "G",
            PreviewChannel::Blue => "B",
            PreviewChannel::Alpha => "A",
        }
    }

    /// The RGBA byte shown as grey; `None` for RGB.
    fn index(self) -> Option<usize> {
        match self {
            PreviewChannel::Rgb => None,
            PreviewChannel::Red => Some(0),
            PreviewChannel::Green => Some(1),
            PreviewChannel::Blue => Some(2),
            PreviewChannel::Alpha => Some(3),
        }
    }
}

/// The pixels to show for `channel`: RGBA as it is, or one channel as an
/// opaque grey image.
pub fn channel_view(rgba: &[u8], channel: PreviewChannel) -> Vec<u8> {
    match channel.index() {
        None => rgba.to_vec(),
        Some(i) => rgba.chunks_exact(4).flat_map(|p| [p[i], p[i], p[i], 255]).collect(),
    }
}

/// Short name of a texture format for the info line.
pub fn format_label(format: TextureFormat) -> String {
    match format {
        TextureFormat::Rgba8UnormSrgb => "RGBA8 sRGB".into(),
        TextureFormat::Rgba8Unorm => "RGBA8 Linear".into(),
        TextureFormat::R8Unorm => "R8".into(),
        TextureFormat::Rg8Unorm => "RG8".into(),
        TextureFormat::R16Uint => "R16".into(),
        TextureFormat::Rg16Uint => "RG16".into(),
        TextureFormat::Rgba16Unorm => "RGBA16".into(),
        TextureFormat::Rgba16Float => "RGBA16 Float".into(),
        TextureFormat::Rgba32Float => "RGBA32 Float".into(),
        other => format!("{other:?}"),
    }
}

/// GPU memory of a texture with `mips` levels, in bytes (`block` texels
/// per block of `block_bytes`; 1 x 1 for uncompressed formats).
pub fn texture_bytes(width: u32, height: u32, mips: u32, block: (u32, u32), block_bytes: u32) -> u64 {
    let (bw, bh) = (block.0.max(1), block.1.max(1));
    (0..mips.max(1))
        .map(|level| {
            let (w, h) = ((width >> level).max(1), (height >> level).max(1));
            w.div_ceil(bw) as u64 * h.div_ceil(bh) as u64 * block_bytes as u64
        })
        .sum()
}

/// "42.7 KB" / "5.3 MB".
pub fn size_label(bytes: u64) -> String {
    if bytes < 1024 * 1024 { format!("{:.1} KB", bytes as f64 / 1024.0) } else { format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)) }
}

/// What Bevy loaded: the size, format, mip levels and GPU memory.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedInfo {
    pub width: u32,
    pub height: u32,
    pub format: TextureFormat,
    pub mips: u32,
    pub bytes: u64,
}

impl LoadedInfo {
    pub fn of(image: &Image) -> Self {
        let d = &image.texture_descriptor;
        let format = d.format;
        let bytes = texture_bytes(d.size.width, d.size.height, d.mip_level_count, format.block_dimensions(), format.block_copy_size(None).unwrap_or(4));
        Self { width: d.size.width, height: d.size.height, format, mips: d.mip_level_count, bytes }
    }

    /// Unity's line under the preview: "256x256 RGBA8 sRGB, 9 mips, 341.3 KB".
    pub fn line(&self) -> String {
        let mips = if self.mips > 1 { format!(", {} mips", self.mips) } else { String::new() };
        format!("{}x{} {}{mips}, {}", self.width, self.height, format_label(self.format), size_label(self.bytes))
    }
}

/// Decoded preview pixels (RGBA8).
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

type Decoded = Result<Pixels, String>;

/// Read `path` and apply the pixel settings Bevy's load applies (alpha
/// source, alpha is transparency, Max Size), at most [`PREVIEW_PX`].
pub fn decode(path: &Path, settings: &TextureImportSettings) -> Decoded {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let rgba = image::load_from_memory(&bytes).map_err(|e| e.to_string())?.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    let max_side = settings.max_size.min(PREVIEW_PX);
    let (data, width, height) = texture_import::process_rgba8(rgba.into_raw(), w, h, settings, max_side, settings.effective_srgb());
    Ok(Pixels { width, height, data })
}

/// What decides the pixels: the file, its change time and the applied settings.
#[derive(Clone, PartialEq)]
struct Key {
    path: PathBuf,
    modified: Option<SystemTime>,
    settings: TextureImportSettings,
}

struct Worker {
    jobs: Sender<(u64, Key)>,
    done: Mutex<Receiver<(u64, Decoded)>>,
    /// The newest request; the worker skips older queued ones.
    latest: Arc<AtomicU64>,
}

impl Worker {
    fn spawn() -> Self {
        let (jobs, job_rx) = mpsc::channel::<(u64, Key)>();
        let (done_tx, done) = mpsc::channel();
        let latest = Arc::new(AtomicU64::new(0));
        let current = latest.clone();
        let spawned = std::thread::Builder::new().name("texture-preview".into()).spawn(move || {
            for (generation, key) in job_rx {
                if generation != current.load(Ordering::Relaxed) {
                    continue;
                }
                if done_tx.send((generation, decode(&key.path, &key.settings))).is_err() {
                    break;
                }
            }
        });
        if let Err(e) = spawned {
            warn!("could not start the texture preview thread: {e}");
        }
        Self { jobs, done: Mutex::new(done), latest }
    }
}

struct Shown {
    handle: Handle<Image>,
    tex: egui::TextureId,
}

enum State {
    Pending,
    Ready { pixels: Pixels, shown: Option<Shown> },
    Failed(String),
}

struct Entry {
    key: Key,
    generation: u64,
    state: State,
}

/// The preview's decoded image and texture.
#[derive(Resource, Default)]
pub struct TexturePreview {
    worker: Option<Worker>,
    entry: Option<Entry>,
    /// The channel buttons' choice (kept from image to image, as in Unity).
    pub channel: PreviewChannel,
}

/// What the pane can draw.
pub enum PreviewView {
    /// The texture and its pixel size.
    Ready(egui::TextureId, UVec2),
    Pending,
    Failed(String),
}

fn release(world: &mut World, shown: Option<Shown>) {
    if let Some(s) = shown {
        world.resource_mut::<bevy_egui::EguiUserTextures>().remove_image(s.handle.id());
    }
}

fn make_texture(world: &mut World, pixels: &Pixels, channel: PreviewChannel) -> Shown {
    let image = Image::new(
        Extent3d { width: pixels.width, height: pixels.height, depth_or_array_layers: 1 },
        TextureDimension::D2,
        channel_view(&pixels.data, channel),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    let handle = world.resource_mut::<Assets<Image>>().add(image);
    let tex = world.resource_mut::<bevy_egui::EguiUserTextures>().add_image(bevy_egui::EguiTextureHandle::Weak(handle.id()));
    Shown { handle, tex }
}

impl TexturePreview {
    fn view(&mut self, world: &mut World, path: &Path, settings: &TextureImportSettings) -> PreviewView {
        // Finished decodes.
        if let Some(worker) = &self.worker {
            let finished: Vec<(u64, Decoded)> = worker.done.lock().map(|rx| rx.try_iter().collect()).unwrap_or_default();
            for (generation, decoded) in finished {
                let Some(entry) = self.entry.as_mut() else { continue };
                if entry.generation != generation || !matches!(entry.state, State::Pending) {
                    continue;
                }
                entry.state = match decoded {
                    Ok(pixels) => {
                        let shown = make_texture(world, &pixels, self.channel);
                        State::Ready { pixels, shown: Some(shown) }
                    }
                    Err(e) => State::Failed(e),
                };
            }
        }
        // A different file, a change on disk or other settings: decode again.
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let key = Key { path: path.to_path_buf(), modified, settings: settings.clone() };
        if self.entry.as_ref().is_none_or(|e| e.key != key) {
            if let Some(Entry { state: State::Ready { shown, .. }, .. }) = self.entry.take() {
                release(world, shown);
            }
            let worker = self.worker.get_or_insert_with(Worker::spawn);
            let generation = worker.latest.fetch_add(1, Ordering::Relaxed) + 1;
            let state = if worker.jobs.send((generation, key.clone())).is_ok() { State::Pending } else { State::Failed("the preview thread stopped".into()) };
            self.entry = Some(Entry { key, generation, state });
        }
        match self.entry.as_ref().map(|e| &e.state) {
            Some(State::Ready { pixels, shown: Some(s) }) => PreviewView::Ready(s.tex, UVec2::new(pixels.width, pixels.height)),
            Some(State::Failed(e)) => PreviewView::Failed(e.clone()),
            _ => PreviewView::Pending,
        }
    }

    /// Show another channel: the texture is rebuilt from the kept pixels now.
    fn show_channel(&mut self, world: &mut World, channel: PreviewChannel) {
        self.channel = channel;
        if let Some(Entry { state: State::Ready { pixels, shown }, .. }) = self.entry.as_mut() {
            let old = shown.take();
            *shown = Some(make_texture(world, pixels, channel));
            release(world, old);
        }
    }
}

/// The preview of the image at `path` (absolute) with its applied settings.
pub fn view(world: &mut World, path: &Path, settings: &TextureImportSettings) -> PreviewView {
    world.init_resource::<TexturePreview>();
    world.resource_scope(|world, mut p: Mut<TexturePreview>| p.view(world, path, settings))
}

/// A channel button was clicked.
pub fn show_channel(world: &mut World, channel: PreviewChannel) {
    world.init_resource::<TexturePreview>();
    world.resource_scope(|world, mut p: Mut<TexturePreview>| p.show_channel(world, channel));
}

/// The channel the preview shows.
pub fn channel(world: &World) -> PreviewChannel {
    world.get_resource::<TexturePreview>().map(|p| p.channel).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_become_grey() {
        let px = [10, 20, 30, 40, 50, 60, 70, 80];
        assert_eq!(channel_view(&px, PreviewChannel::Rgb), px.to_vec());
        assert_eq!(channel_view(&px, PreviewChannel::Red), vec![10, 10, 10, 255, 50, 50, 50, 255]);
        assert_eq!(channel_view(&px, PreviewChannel::Green), vec![20, 20, 20, 255, 60, 60, 60, 255]);
        assert_eq!(channel_view(&px, PreviewChannel::Blue), vec![30, 30, 30, 255, 70, 70, 70, 255]);
        assert_eq!(channel_view(&px, PreviewChannel::Alpha), vec![40, 40, 40, 255, 80, 80, 80, 255]);
    }

    #[test]
    fn memory_and_info_line() {
        assert_eq!(texture_bytes(256, 256, 1, (1, 1), 4), 262_144);
        // A full chain adds about a third.
        assert_eq!(texture_bytes(256, 256, 9, (1, 1), 4), 349_524);
        // Block-compressed: 4 x 4 blocks of 8 bytes (DXT1), at least one block per level.
        assert_eq!(texture_bytes(256, 256, 1, (4, 4), 8), 32_768);
        assert_eq!(texture_bytes(2, 2, 2, (4, 4), 8), 16);
        assert_eq!(size_label(43_725), "42.7 KB");
        assert_eq!(size_label(5 * 1024 * 1024 + 300 * 1024), "5.3 MB");
        let info = LoadedInfo { width: 256, height: 256, format: TextureFormat::Rgba8UnormSrgb, mips: 1, bytes: 262_144 };
        assert_eq!(info.line(), "256x256 RGBA8 sRGB, 256.0 KB");
        let info = LoadedInfo { mips: 9, bytes: 349_524, format: TextureFormat::Rgba8Unorm, ..info };
        assert_eq!(info.line(), "256x256 RGBA8 Linear, 9 mips, 341.3 KB");
    }

    #[test]
    fn decode_applies_alpha_and_max_size() {
        let dir = std::env::temp_dir().join(format!("texture_preview_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("half.png");
        image::RgbaImage::from_pixel(1024, 256, image::Rgba([200, 30, 30, 0])).save(&file).unwrap();
        let s = TextureImportSettings { alpha_source: texture_import::AlphaSource::None, ..default() };
        let p = decode(&file, &s).unwrap();
        assert_eq!((p.width, p.height), (512, 128));
        assert_eq!(&p.data[..4], &[200, 30, 30, 255]);
        let s = TextureImportSettings { max_size: 64, ..default() };
        let p = decode(&file, &s).unwrap();
        assert_eq!((p.width, p.height, p.data[3]), (64, 16, 0));
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
    }
}
