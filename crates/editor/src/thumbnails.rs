//! Thumbnails for the Assets panel's grid view.
//!
//! Image files are decoded and downscaled to at most [`THUMB_PX`] on one worker
//! thread, so a folder of 4K textures costs ~64 KB of texture memory per tile
//! and never stalls a frame. Only the tiles that are on screen ask for a
//! thumbnail, only the current folder's thumbnails are kept, and queued jobs
//! for a folder you left are skipped.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy_egui::egui;

/// Longest side of a thumbnail, in pixels.
pub const THUMB_PX: u32 = 128;
/// Most thumbnails kept at once.
const MAX_THUMBS: usize = 512;

type Decoded = Result<(u32, u32, Vec<u8>), String>;

/// What a tile can draw.
pub enum ThumbView {
    Ready(egui::TextureId, egui::Vec2),
    Pending,
    /// Not decodable (unsupported format, broken file) or over the cap: draw the icon.
    Unavailable,
}

enum Thumb {
    Pending,
    Ready { handle: Handle<Image>, tex: egui::TextureId, size: egui::Vec2 },
    Failed,
}

struct Entry {
    modified: Option<SystemTime>,
    thumb: Thumb,
}

struct Worker {
    jobs: Sender<(u64, PathBuf)>,
    done: Mutex<Receiver<(PathBuf, Decoded)>>,
    /// Bumped when the folder changes; the worker skips jobs of older generations.
    generation: Arc<AtomicU64>,
}

impl Worker {
    fn spawn() -> Self {
        let (jobs, job_rx) = mpsc::channel::<(u64, PathBuf)>();
        let (done_tx, done) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let current = generation.clone();
        let spawned = std::thread::Builder::new().name("asset-thumbnails".into()).spawn(move || {
            for (job_generation, path) in job_rx {
                if job_generation != current.load(Ordering::Relaxed) {
                    continue;
                }
                let decoded = decode(&path);
                if done_tx.send((path, decoded)).is_err() {
                    break;
                }
            }
        });
        if let Err(e) = spawned {
            warn!("could not start the thumbnail thread: {e}");
        }
        Self { jobs, done: Mutex::new(done), generation }
    }
}

/// Read and downscale one image file to RGBA8 (sRGB).
pub fn decode(path: &Path) -> Decoded {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let image = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let image = if image.width() > THUMB_PX || image.height() > THUMB_PX { image.thumbnail(THUMB_PX, THUMB_PX) } else { image };
    let rgba = image.to_rgba8();
    Ok((rgba.width(), rgba.height(), rgba.into_raw()))
}

#[derive(Resource, Default)]
pub struct Thumbnails {
    entries: HashMap<PathBuf, Entry>,
    worker: Option<Worker>,
    folder: Option<PathBuf>,
}

impl Thumbnails {
    fn release(&mut self, world: &mut World, path: &Path) {
        if let Some(Entry { thumb: Thumb::Ready { handle, .. }, .. }) = self.entries.remove(path) {
            world.resource_mut::<bevy_egui::EguiUserTextures>().remove_image(handle.id());
        }
    }

    fn begin_frame(&mut self, world: &mut World, folder: &Path) {
        if self.folder.as_deref() != Some(folder) {
            self.folder = Some(folder.to_path_buf());
            let stale: Vec<PathBuf> = self.entries.keys().filter(|p| p.parent() != Some(folder)).cloned().collect();
            for path in stale {
                self.release(world, &path);
            }
            if let Some(w) = &self.worker {
                w.generation.fetch_add(1, Ordering::Relaxed);
            }
        }
        let Some(worker) = &self.worker else { return };
        let finished: Vec<(PathBuf, Decoded)> = worker.done.lock().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for (path, decoded) in finished {
            let Some(entry) = self.entries.get_mut(&path) else { continue };
            if !matches!(entry.thumb, Thumb::Pending) {
                continue;
            }
            entry.thumb = match decoded {
                Ok((w, h, data)) => {
                    let image = Image::new(
                        Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                        TextureDimension::D2,
                        data,
                        TextureFormat::Rgba8UnormSrgb,
                        RenderAssetUsages::default(),
                    );
                    let handle = world.resource_mut::<Assets<Image>>().add(image);
                    let tex = world
                        .resource_mut::<bevy_egui::EguiUserTextures>()
                        .add_image(bevy_egui::EguiTextureHandle::Weak(handle.id()));
                    Thumb::Ready { handle, tex, size: egui::vec2(w as f32, h as f32) }
                }
                Err(_) => Thumb::Failed,
            };
        }
    }

    fn get(&mut self, world: &mut World, path: &Path, modified: Option<SystemTime>) -> ThumbView {
        if let Some(entry) = self.entries.get(path) {
            if entry.modified == modified {
                return match &entry.thumb {
                    Thumb::Ready { tex, size, .. } => ThumbView::Ready(*tex, *size),
                    Thumb::Pending => ThumbView::Pending,
                    Thumb::Failed => ThumbView::Unavailable,
                };
            }
            // Changed on disk: decode it again.
            self.release(world, path);
        }
        if self.entries.len() >= MAX_THUMBS {
            return ThumbView::Unavailable;
        }
        let worker = self.worker.get_or_insert_with(Worker::spawn);
        let generation = worker.generation.load(Ordering::Relaxed);
        let thumb = if worker.jobs.send((generation, path.to_path_buf())).is_ok() { Thumb::Pending } else { Thumb::Failed };
        self.entries.insert(path.to_path_buf(), Entry { modified, thumb });
        ThumbView::Pending
    }
}

/// Once per frame before drawing tiles of `folder`: frees other folders'
/// thumbnails and turns finished decodes into textures.
pub fn begin_frame(world: &mut World, folder: &Path) {
    world.init_resource::<Thumbnails>();
    world.resource_scope(|world, mut t: Mut<Thumbnails>| t.begin_frame(world, folder));
}

/// The thumbnail of an image file, queued for decoding the first time it is asked for.
pub fn thumbnail(world: &mut World, path: &Path, modified: Option<SystemTime>) -> ThumbView {
    world.init_resource::<Thumbnails>();
    world.resource_scope(|world, mut t: Mut<Thumbnails>| t.get(world, path, modified))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_downscales_keeping_aspect() {
        let dir = std::env::temp_dir().join(format!("thumb_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.png");
        image::RgbaImage::from_pixel(512, 256, image::Rgba([200, 30, 30, 255])).save(&big).unwrap();
        let (w, h, data) = decode(&big).unwrap();
        assert_eq!((w, h), (128, 64));
        assert_eq!(data.len(), (w * h * 4) as usize);
        assert_eq!(&data[..4], &[200, 30, 30, 255]);
        // Small images are kept as they are.
        let small = dir.join("small.png");
        image::RgbaImage::from_pixel(16, 8, image::Rgba([0, 0, 0, 255])).save(&small).unwrap();
        assert_eq!(decode(&small).unwrap().0, 16);
        // Broken files are an error, not a panic.
        let broken = dir.join("broken.png");
        std::fs::write(&broken, b"not a png").unwrap();
        assert!(decode(&broken).is_err());
        let _ = std::fs::remove_file(&big);
        let _ = std::fs::remove_file(&small);
        let _ = std::fs::remove_file(&broken);
        let _ = std::fs::remove_dir(&dir);
    }
}
