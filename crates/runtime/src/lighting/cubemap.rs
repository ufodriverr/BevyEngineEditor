//! Cube maps on the CPU: Bevy's face order and orientation, sampling and
//! resizing, conversions (an equirectangular image, six images, a cube file,
//! GPU readback bytes), half floats, Bevy `Image`s and KTX2 files.
//!
//! **Face conventions.** wgpu stores a cube as six layers +X, -X, +Y, -Y,
//! +Z, -Z and Bevy's shaders sample it with the world direction's z negated
//! (cube maps are left-handed; see `environment_map.wgsl` and
//! `skybox.wgsl`). So layer 4 holds what lies toward world **-Z** (where a
//! Bevy camera looks) and layer 5 world +Z. [`FACE_FORWARD`] and
//! [`FACE_UP`] give each layer's world direction and the direction its
//! image's top row faces; a camera placed with
//! `Transform::looking_to(FACE_FORWARD[i], FACE_UP[i])` and a 90° field of
//! view renders exactly layer `i` (tested below), which is how reflection
//! probes capture their surroundings.

use bevy::asset::RenderAssetUsages;
use bevy::image::Image;
use bevy::math::Vec3;
use bevy::render::render_resource::{
    Extent3d, TextureDataOrder, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension,
};

pub const FACE_COUNT: usize = 6;

/// Each cube layer's world direction (see the module docs).
pub const FACE_FORWARD: [Vec3; FACE_COUNT] = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::NEG_Z, Vec3::Z];

/// The world direction each layer's top row faces.
pub const FACE_UP: [Vec3; FACE_COUNT] = [Vec3::Y, Vec3::Y, Vec3::Z, Vec3::NEG_Z, Vec3::Y, Vec3::Y];

/// The world direction of each layer's image going right (forward × up).
pub fn face_right(face: usize) -> Vec3 {
    FACE_FORWARD[face].cross(FACE_UP[face])
}

/// The world direction through point (u, v) of a face (0..1, v down from
/// the top row), not normalized.
pub fn face_point(face: usize, u: f32, v: f32) -> Vec3 {
    FACE_FORWARD[face] + face_right(face) * (2.0 * u - 1.0) + FACE_UP[face] * (1.0 - 2.0 * v)
}

/// The face a world direction falls on and where (u, v in 0..1, v down).
pub fn face_uv(dir: Vec3) -> (usize, f32, f32) {
    let a = dir.abs();
    let face = if a.x >= a.y && a.x >= a.z {
        if dir.x >= 0.0 { 0 } else { 1 }
    } else if a.y >= a.z {
        if dir.y >= 0.0 { 2 } else { 3 }
    } else if dir.z <= 0.0 {
        4
    } else {
        5
    };
    let along = dir.dot(FACE_FORWARD[face]).max(1e-12);
    let t = dir / along;
    let u = (t.dot(face_right(face)) + 1.0) * 0.5;
    let v = (1.0 - t.dot(FACE_UP[face])) * 0.5;
    (face, u.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
}

/// A cube map of linear RGB radiance: six square faces of `size` × `size`
/// texels in Bevy's layer order, each face's rows top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct CubeMap {
    pub size: u32,
    pub texels: Vec<Vec3>,
}

impl CubeMap {
    pub fn new(size: u32) -> Self {
        let size = size.max(1);
        Self { size, texels: vec![Vec3::ZERO; FACE_COUNT * (size * size) as usize] }
    }

    /// Every texel from the radiance toward its centre's direction.
    pub fn from_fn(size: u32, f: impl Fn(Vec3) -> Vec3 + Sync) -> Self {
        let mut cube = Self::new(size);
        let n = cube.size;
        let face_len = (n * n) as usize;
        let f = &f;
        std::thread::scope(|s| {
            for (face, texels) in cube.texels.chunks_mut(face_len).enumerate() {
                s.spawn(move || {
                    for y in 0..n {
                        for x in 0..n {
                            let dir = texel_dir(face, x, y, n);
                            texels[(y * n + x) as usize] = f(dir);
                        }
                    }
                });
            }
        });
        cube
    }

    pub fn index(&self, face: usize, x: u32, y: u32) -> usize {
        face * (self.size * self.size) as usize + (y * self.size + x) as usize
    }

    pub fn get(&self, face: usize, x: u32, y: u32) -> Vec3 {
        self.texels[self.index(face, x, y)]
    }

    pub fn face(&self, face: usize) -> &[Vec3] {
        let len = (self.size * self.size) as usize;
        &self.texels[face * len..(face + 1) * len]
    }

    /// Bilinear sample toward `dir` (within the face it falls on; texels
    /// at a face's edge are clamped).
    pub fn sample(&self, dir: Vec3) -> Vec3 {
        let (face, u, v) = face_uv(dir);
        let n = self.size as f32;
        let x = (u * n - 0.5).clamp(0.0, n - 1.0);
        let y = (v * n - 0.5).clamp(0.0, n - 1.0);
        let (x0, y0) = (x.floor() as u32, y.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(self.size - 1), (y0 + 1).min(self.size - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let top = self.get(face, x0, y0).lerp(self.get(face, x1, y0), fx);
        let bottom = self.get(face, x0, y1).lerp(self.get(face, x1, y1), fx);
        top.lerp(bottom, fy)
    }

    /// Half the size, each texel the average of the four it covers (a
    /// 1-texel map stays as it is).
    pub fn downsampled(&self) -> CubeMap {
        if self.size <= 1 {
            return self.clone();
        }
        let half = self.size / 2;
        let mut out = CubeMap::new(half);
        for face in 0..FACE_COUNT {
            for y in 0..half {
                for x in 0..half {
                    let sum = self.get(face, 2 * x, 2 * y)
                        + self.get(face, 2 * x + 1, 2 * y)
                        + self.get(face, 2 * x, 2 * y + 1)
                        + self.get(face, 2 * x + 1, 2 * y + 1);
                    let i = out.index(face, x, y);
                    out.texels[i] = sum * 0.25;
                }
            }
        }
        out
    }

    /// The map at another size: halved box filters while that lands on it,
    /// else sampled bilinearly toward each new texel.
    pub fn resized(&self, size: u32) -> CubeMap {
        let size = size.max(1);
        let mut cube = self.clone();
        while cube.size > size && cube.size / 2 >= size && cube.size % 2 == 0 {
            cube = cube.downsampled();
        }
        if cube.size == size {
            return cube;
        }
        CubeMap::from_fn(size, |dir| cube.sample(dir))
    }

    /// Every texel times `k` (per channel).
    pub fn scaled(mut self, k: Vec3) -> CubeMap {
        for t in &mut self.texels {
            *t *= k;
        }
        self
    }

    /// The box-filtered chain from this size down to 1 × 1 (this map first).
    pub fn mip_chain(&self) -> Vec<CubeMap> {
        let mut chain = vec![self.clone()];
        while chain.last().is_some_and(|c| c.size > 1) {
            let next = chain.last().map(CubeMap::downsampled).unwrap_or_else(|| CubeMap::new(1));
            chain.push(next);
        }
        chain
    }
}

/// The normalized world direction through the centre of texel (x, y).
pub fn texel_dir(face: usize, x: u32, y: u32, size: u32) -> Vec3 {
    let n = size as f32;
    face_point(face, (x as f32 + 0.5) / n, (y as f32 + 0.5) / n).normalize()
}

/// The solid angle (steradians) texel (x, y) of a `size` face covers.
pub fn texel_solid_angle(x: u32, y: u32, size: u32) -> f32 {
    let n = size as f32;
    let a = 2.0 * (x as f32 + 0.5) / n - 1.0;
    let b = 2.0 * (y as f32 + 0.5) / n - 1.0;
    let texel = 2.0 / n;
    texel * texel / (1.0 + a * a + b * b).powf(1.5)
}

/// How many mip levels a `size` cube has down to 1 × 1.
pub fn mip_count(size: u32) -> u32 {
    32 - size.max(1).leading_zeros()
}

// ---------------------------------------------------------------------------
// Half floats (Rgba16Float textures and KTX2 files)
// ---------------------------------------------------------------------------

/// The largest finite half float.
pub const F16_MAX: f32 = 65504.0;

/// f32 → IEEE half, rounded to nearest even; values past the half range
/// become its largest finite value (a too-bright sun stays finite), NaN
/// stays NaN.
pub fn f32_to_f16(value: f32) -> u16 {
    let x = value.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let exp = ((x >> 23) & 0xff) as i32;
    let mant = x & 0x007f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if mant != 0 { 0x0200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 0x1f {
        return sign | 0x7bff;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = mant | 0x0080_0000;
        let shift = (14 - e) as u32;
        let half = m >> shift;
        let round_bit = 1u32 << (shift - 1);
        let rounded = if m & round_bit != 0 && (m & (round_bit - 1) != 0 || half & 1 != 0) { half + 1 } else { half };
        return sign | rounded as u16;
    }
    let half = mant >> 13;
    let mut out = ((e as u32) << 10) | half;
    if mant & 0x1000 != 0 && (mant & 0x0fff != 0 || half & 1 != 0) {
        out += 1;
    }
    sign | out.min(0x7bff) as u16
}

/// IEEE half → f32.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1f) as u32;
    let mant = (h & 0x03ff) as u32;
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let (mut e, mut m) = (-14i32, mant);
            while m & 0x0400 == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | (((e + 127) as u32) << 23) | ((m & 0x03ff) << 13)
        }
    } else if exp == 0x1f {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | ((exp + 127 - 15) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

/// One texel as Rgba16Float bytes (alpha 1).
fn push_rgba16f(out: &mut Vec<u8>, c: Vec3) {
    for v in [c.x, c.y, c.z, 1.0] {
        let v = if v.is_finite() { v.max(0.0) } else { 0.0 };
        out.extend_from_slice(&f32_to_f16(v).to_le_bytes());
    }
}

/// The levels' texels as Rgba16Float bytes, mip-major (level 0's six
/// faces, then level 1's ...): the order of a KTX2 file's levels and of
/// [`cube_image`]'s data.
pub fn rgba16f_bytes(levels: &[CubeMap]) -> Vec<Vec<u8>> {
    levels
        .iter()
        .map(|level| {
            let mut out = Vec::with_capacity(level.texels.len() * 8);
            for t in &level.texels {
                push_rgba16f(&mut out, *t);
            }
            out
        })
        .collect()
}

/// A cube `Image` (Rgba16Float, cube view) holding these mip levels (level
/// 0 first, each half the size of the one before). Only the GPU keeps the
/// pixels once it is uploaded.
pub fn cube_image(levels: &[CubeMap]) -> Image {
    let size = levels.first().map_or(1, |l| l.size);
    let mut data = Vec::new();
    for bytes in rgba16f_bytes(levels) {
        data.extend(bytes);
    }
    cube_image_from_bytes(size, levels.len().max(1) as u32, data, RenderAssetUsages::RENDER_WORLD)
}

/// A cube `Image` from Rgba16Float bytes, mip-major.
pub fn cube_image_from_bytes(size: u32, levels: u32, data: Vec<u8>, usage: RenderAssetUsages) -> Image {
    let mut image = Image::new_uninit(
        Extent3d { width: size, height: size, depth_or_array_layers: FACE_COUNT as u32 },
        TextureDimension::D2,
        TextureFormat::Rgba16Float,
        usage,
    );
    image.data = Some(data);
    image.data_order = TextureDataOrder::MipMajor;
    image.texture_descriptor.mip_level_count = levels;
    image.texture_view_descriptor = Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::Cube), ..Default::default() });
    image
}

/// A 1 × 1 black cube (an environment map side that gives no light).
pub fn black_cube_image() -> Image {
    cube_image(&[CubeMap::new(1)])
}

// ---------------------------------------------------------------------------
// KTX2 (what Bevy's examples load for EnvironmentMapLight)
// ---------------------------------------------------------------------------

/// VK_FORMAT_R16G16B16A16_SFLOAT.
const VK_FORMAT_RGBA16F: u32 = 97;
const KTX2_MAGIC: [u8; 12] = [0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A];

/// The Data Format Descriptor of linear RGBA16 floats (one basic block).
fn rgba16f_dfd() -> Vec<u8> {
    const SAMPLES: [u8; 4] = [0, 1, 2, 15]; // R, G, B, A channel ids (KHR_DF_CHANNEL_RGBSDA_*)
    let block_size = 8 + 16 + 16 * SAMPLES.len() as u16;
    let mut out = Vec::new();
    out.extend_from_slice(&(4 + block_size as u32).to_le_bytes()); // dfdTotalSize
    out.extend_from_slice(&0u32.to_le_bytes()); // vendorId 0, descriptorType 0 (basic)
    out.extend_from_slice(&2u16.to_le_bytes()); // versionNumber
    out.extend_from_slice(&block_size.to_le_bytes());
    out.extend_from_slice(&[1, 1, 1, 0]); // model RGBSDA, primaries BT709, transfer linear, straight alpha
    out.extend_from_slice(&[0, 0, 0, 0]); // texel block 1 × 1 × 1 × 1
    out.extend_from_slice(&[8, 0, 0, 0, 0, 0, 0, 0]); // bytes per plane
    for (i, channel) in SAMPLES.into_iter().enumerate() {
        out.extend_from_slice(&(16 * i as u16).to_le_bytes()); // bit offset
        out.push(15); // bit length - 1
        out.push(channel | 0xC0); // signed float
        out.extend_from_slice(&[0, 0, 0, 0]); // sample position
        out.extend_from_slice(&0xBF80_0000u32.to_le_bytes()); // lower: -1.0
        out.extend_from_slice(&0x3F80_0000u32.to_le_bytes()); // upper: 1.0
    }
    out
}

/// A KTX2 file holding these cube levels as uncompressed Rgba16Float
/// (level 0 first in `levels`; written smallest first in the file, as the
/// format asks). Bevy's `.ktx2` loader reads it as a cube image with mips.
pub fn ktx2_cube_bytes(levels: &[CubeMap]) -> Vec<u8> {
    let size = levels.first().map_or(1, |l| l.size);
    let data = rgba16f_bytes(levels);
    let level_count = data.len().max(1) as u32;
    let dfd = rgba16f_dfd();
    let index_len = 24 * data.len();
    let dfd_offset = 80 + index_len;
    let mut cursor = dfd_offset + dfd.len();
    // Level data, smallest first, each 8-byte aligned (the texel size).
    let mut placed: Vec<(u64, u64)> = vec![(0, 0); data.len()];
    for (i, bytes) in data.iter().enumerate().rev() {
        cursor = cursor.div_ceil(8) * 8;
        placed[i] = (cursor as u64, bytes.len() as u64);
        cursor += bytes.len();
    }
    let mut out = Vec::with_capacity(cursor);
    out.extend_from_slice(&KTX2_MAGIC);
    for v in [VK_FORMAT_RGBA16F, 2, size, size, 0, 0, FACE_COUNT as u32, level_count, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    // Index: DFD, key/value data (none), supercompression data (none).
    out.extend_from_slice(&(dfd_offset as u32).to_le_bytes());
    out.extend_from_slice(&(dfd.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    for (offset, len) in &placed {
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
    }
    out.extend_from_slice(&dfd);
    for (i, bytes) in data.iter().enumerate().rev() {
        let at = placed[i].0 as usize;
        out.resize(at, 0);
        out.extend_from_slice(bytes);
    }
    out
}

// ---------------------------------------------------------------------------
// Reading images (sky textures, GPU readback)
// ---------------------------------------------------------------------------

/// Decode an 8-bit sRGB channel to linear.
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// One texel of `format` (one of [`readable_texel_size`]'s) to linear RGB.
fn decode_texel(format: TextureFormat, b: &[u8]) -> Vec3 {
    let u8f = |i: usize| b[i] as f32 / 255.0;
    let f16 = |i: usize| f16_to_f32(u16::from_le_bytes([b[i], b[i + 1]]));
    let f32v = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    match format {
        TextureFormat::Rgba8Unorm => Vec3::new(u8f(0), u8f(1), u8f(2)),
        TextureFormat::Rgba8UnormSrgb => Vec3::new(srgb_to_linear(u8f(0)), srgb_to_linear(u8f(1)), srgb_to_linear(u8f(2))),
        TextureFormat::Bgra8Unorm => Vec3::new(u8f(2), u8f(1), u8f(0)),
        TextureFormat::Bgra8UnormSrgb => Vec3::new(srgb_to_linear(u8f(2)), srgb_to_linear(u8f(1)), srgb_to_linear(u8f(0))),
        TextureFormat::Rgba16Float => Vec3::new(f16(0), f16(2), f16(4)),
        TextureFormat::Rgba32Float => Vec3::new(f32v(0), f32v(4), f32v(8)),
        TextureFormat::Rgb9e5Ufloat => {
            let v = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            let scale = 2f32.powi(((v >> 27) & 0x1f) as i32 - 15 - 9);
            Vec3::new((v & 0x1ff) as f32, ((v >> 9) & 0x1ff) as f32, ((v >> 18) & 0x1ff) as f32) * scale
        }
        _ => Vec3::ZERO,
    }
}

/// Bytes per texel of the formats [`image_layer`] reads.
fn readable_texel_size(format: TextureFormat) -> Option<usize> {
    match format {
        TextureFormat::Rgba8Unorm
        | TextureFormat::Rgba8UnormSrgb
        | TextureFormat::Bgra8Unorm
        | TextureFormat::Bgra8UnormSrgb
        | TextureFormat::Rgb9e5Ufloat => Some(4),
        TextureFormat::Rgba16Float => Some(8),
        TextureFormat::Rgba32Float => Some(16),
        _ => None,
    }
}

/// An image's layer `layer` at full size as linear RGB, rows top to
/// bottom: (width, height, texels).
pub fn image_layer(image: &Image, layer: u32) -> Result<(u32, u32, Vec<Vec3>), String> {
    let format = image.texture_descriptor.format;
    let texel = readable_texel_size(format).ok_or_else(|| {
        format!("its pixels are {format:?}, which the editor can't read: use an uncompressed image (.hdr, .png, .jpg, or a .ktx2 in Rgba16Float / Rgba32Float / Rgb9e5)")
    })?;
    let data = image.data.as_ref().ok_or("its pixels aren't kept on the CPU (Read/Write is off in its import settings)")?;
    let (w, h) = (image.width(), image.height());
    let layers = image.texture_descriptor.size.depth_or_array_layers.max(1);
    if layer >= layers {
        return Err(format!("it has {layers} layer(s), not {}", layer + 1));
    }
    let level0 = w as usize * h as usize * texel;
    let offset = match image.data_order {
        TextureDataOrder::MipMajor => layer as usize * level0,
        TextureDataOrder::LayerMajor => {
            let per_layer: usize = (0..image.texture_descriptor.mip_level_count.max(1))
                .map(|m| (w >> m).max(1) as usize * (h >> m).max(1) as usize * texel)
                .sum();
            layer as usize * per_layer
        }
    };
    let bytes = data.get(offset..offset + level0).ok_or("its pixel data is shorter than its size says")?;
    Ok((w, h, bytes.chunks_exact(texel).map(|b| decode_texel(format, b)).collect()))
}

/// A latitude-longitude (equirectangular) image as a sampler: Unity's
/// panoramic mapping, the image's middle column toward +X, its top row
/// straight up; turning right from +X (toward +Z) moves right in the image.
pub struct Equirect {
    pub width: u32,
    pub height: u32,
    pub texels: Vec<Vec3>,
}

impl Equirect {
    /// (u, v) of a direction: u 0..1 left to right, v 0..1 top to bottom.
    pub fn uv(dir: Vec3) -> (f32, f32) {
        let d = dir.normalize_or(Vec3::X);
        let longitude = (-d.z).atan2(d.x);
        let u = 0.5 - longitude / std::f32::consts::TAU;
        let v = d.y.clamp(-1.0, 1.0).acos() / std::f32::consts::PI;
        (u.rem_euclid(1.0), v)
    }

    pub fn sample(&self, dir: Vec3) -> Vec3 {
        let (u, v) = Self::uv(dir);
        let (w, h) = (self.width as f32, self.height as f32);
        let x = u * w - 0.5;
        let y = (v * h - 0.5).clamp(0.0, h - 1.0);
        let x0 = x.floor();
        let fx = x - x0;
        let wrap = |i: f32| (i as i64).rem_euclid(self.width as i64) as u32;
        let (xa, xb) = (wrap(x0), wrap(x0 + 1.0));
        let y0 = y.floor() as u32;
        let y1 = (y0 + 1).min(self.height - 1);
        let fy = y - y0 as f32;
        let at = |x: u32, y: u32| self.texels[(y * self.width + x) as usize];
        at(xa, y0).lerp(at(xb, y0), fx).lerp(at(xa, y1).lerp(at(xb, y1), fx), fy)
    }
}

/// A face image (one layer, rows top to bottom) as a sampler of its own
/// (u, v), for six-sided skies whose images differ in size.
pub fn sample_face_image(w: u32, h: u32, texels: &[Vec3], u: f32, v: f32) -> Vec3 {
    let x = (u * w as f32 - 0.5).clamp(0.0, w as f32 - 1.0);
    let y = (v * h as f32 - 0.5).clamp(0.0, h as f32 - 1.0);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: u32, y: u32| texels[(y * w + x) as usize];
    at(x0, y0).lerp(at(x1, y0), fx).lerp(at(x0, y1).lerp(at(x1, y1), fx), fy)
}

/// WebGPU's row alignment for texture → buffer copies.
pub const COPY_ROW_ALIGNMENT: usize = 256;

/// A read-back `size` × `size` Rgba16Float image without the row padding
/// the GPU copy adds (rows are padded to 256 bytes).
pub fn unpad_rows(data: &[u8], size: u32) -> Option<Vec<u8>> {
    let row = size as usize * 8;
    let padded = row.div_ceil(COPY_ROW_ALIGNMENT) * COPY_ROW_ALIGNMENT;
    if data.len() < padded * (size as usize - 1) + row {
        return None;
    }
    if padded == row {
        return Some(data[..row * size as usize].to_vec());
    }
    let mut out = Vec::with_capacity(row * size as usize);
    for y in 0..size as usize {
        out.extend_from_slice(&data[y * padded..y * padded + row]);
    }
    Some(out)
}

/// Six face images (Rgba16Float bytes, `size` × `size`, layer order) as a
/// cube map.
pub fn cube_from_rgba16f_faces(size: u32, faces: &[Vec<u8>]) -> CubeMap {
    let mut cube = CubeMap::new(size);
    let face_len = (size * size) as usize;
    for (face, bytes) in faces.iter().enumerate().take(FACE_COUNT) {
        for (i, b) in bytes.chunks_exact(8).take(face_len).enumerate() {
            cube.texels[face * face_len + i] = decode_texel(TextureFormat::Rgba16Float, b);
        }
    }
    cube
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::Transform;

    #[test]
    fn half_floats_round_trip() {
        assert_eq!(f32_to_f16(1.0), 0x3C00);
        assert_eq!(f32_to_f16(0.5), 0x3800);
        assert_eq!(f32_to_f16(-2.0), 0xC000);
        assert_eq!(f32_to_f16(65504.0), 0x7BFF);
        assert_eq!(f32_to_f16(1.0e9), 0x7BFF, "too bright stays finite");
        assert_eq!(f32_to_f16(0.0), 0);
        for v in [0.0f32, 1.0, 0.333, 1000.0, 2.5e-5, 6.0e-8, 12345.0, 0.1] {
            let back = f16_to_f32(f32_to_f16(v));
            assert!((back - v).abs() <= v.abs() * 1e-3 + 6.0e-8, "{v} -> {back}");
        }
        assert!(f16_to_f32(f32_to_f16(f32::NAN)).is_nan());
    }

    #[test]
    fn faces_match_bevys_cube_layout_and_camera_rotations() {
        // Each face's camera (90° fov) looking along FACE_FORWARD with
        // FACE_UP shows the face as the cube stores it: its right is the
        // image's +u, its up the image's top.
        for face in 0..FACE_COUNT {
            let cam = Transform::IDENTITY.looking_to(FACE_FORWARD[face], FACE_UP[face]);
            assert!(cam.forward().as_vec3().abs_diff_eq(FACE_FORWARD[face], 1e-5), "face {face} forward");
            assert!(cam.up().as_vec3().abs_diff_eq(FACE_UP[face], 1e-5), "face {face} up");
            assert!(cam.right().as_vec3().abs_diff_eq(face_right(face), 1e-5), "face {face} right");
            // A point of the camera's image (ndc x right, y up) is that face's (u, v).
            for (ndc_x, ndc_y) in [(0.0, 0.0), (0.5, 0.25), (-0.75, 0.6), (0.9, -0.9)] {
                let dir = cam.forward().as_vec3() + cam.right().as_vec3() * ndc_x + cam.up().as_vec3() * ndc_y;
                let (f, u, v) = face_uv(dir);
                assert_eq!(f, face, "{dir}");
                assert!((u - (ndc_x + 1.0) / 2.0).abs() < 1e-5 && (v - (1.0 - ndc_y) / 2.0).abs() < 1e-5, "face {face}: {u} {v}");
            }
        }
        // Bevy's shaders sample with z negated: the layer wgpu calls +Z
        // (index 4) holds world -Z, and the order is +X, -X, +Y, -Y, +Z, -Z.
        let wgpu_axis = |d: Vec3| Vec3::new(d.x, d.y, -d.z);
        let expected = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z];
        for face in 0..FACE_COUNT {
            assert_eq!(wgpu_axis(FACE_FORWARD[face]), expected[face]);
        }
        // wgpu's own (sc, tc) rule for the +Y layer: u follows +x, v follows +z (wgpu space).
        let (f, u, v) = face_uv(wgpu_axis(Vec3::new(0.5, 1.0, 0.5)));
        assert_eq!((f, (u * 100.0).round(), (v * 100.0).round()), (2, 75.0, 75.0));
    }

    #[test]
    fn texel_directions_round_trip_and_solid_angles_cover_the_sphere() {
        let n = 8;
        let mut total = 0.0;
        for face in 0..FACE_COUNT {
            for y in 0..n {
                for x in 0..n {
                    let d = texel_dir(face, x, y, n);
                    let (f, u, v) = face_uv(d);
                    assert_eq!(f, face);
                    assert_eq!(((u * n as f32) as u32, (v * n as f32) as u32), (x, y));
                    total += texel_solid_angle(x, y, n);
                }
            }
        }
        assert!((total - 4.0 * std::f32::consts::PI).abs() < 0.05, "{total}");
    }

    #[test]
    fn sampling_resizing_and_mips() {
        let cube = CubeMap::from_fn(16, |d| Vec3::new(d.x.max(0.0), d.y.max(0.0), 1.0));
        assert!(cube.sample(Vec3::X).x > 0.95 && cube.sample(Vec3::NEG_X).x < 0.05);
        assert!(cube.sample(Vec3::Y).y > 0.95);
        let small = cube.resized(4);
        assert_eq!(small.size, 4);
        assert!((small.sample(Vec3::Z).z - 1.0).abs() < 1e-5);
        let chain = cube.mip_chain();
        assert_eq!(chain.iter().map(|c| c.size).collect::<Vec<_>>(), vec![16, 8, 4, 2, 1]);
        assert_eq!(mip_count(128), 8);
        assert_eq!(mip_count(1), 1);
    }

    #[test]
    fn panorama_center_is_plus_x_and_right_of_it_is_plus_z() {
        let (u, v) = Equirect::uv(Vec3::X);
        assert!((u - 0.5).abs() < 1e-5 && (v - 0.5).abs() < 1e-5);
        assert!((Equirect::uv(Vec3::Z).0 - 0.75).abs() < 1e-5);
        assert!((Equirect::uv(Vec3::NEG_Z).0 - 0.25).abs() < 1e-5);
        assert!(Equirect::uv(Vec3::Y).1 < 1e-3 && Equirect::uv(Vec3::NEG_Y).1 > 0.999);
    }

    #[test]
    fn a_ktx2_cube_loads_in_bevy_with_its_mips() {
        let base = CubeMap::from_fn(4, |d| d.abs() * 3.0);
        let levels = vec![base.clone(), base.downsampled(), base.downsampled().downsampled()];
        let bytes = ktx2_cube_bytes(&levels);
        let image = bevy::image::ktx2_buffer_to_image(&bytes, bevy::image::CompressedImageFormats::NONE, true).expect("Bevy reads it");
        assert_eq!(image.texture_descriptor.format, TextureFormat::Rgba16Float);
        assert_eq!((image.width(), image.height(), image.texture_descriptor.size.depth_or_array_layers), (4, 4, 6));
        assert_eq!(image.texture_descriptor.mip_level_count, 3);
        assert_eq!(image.texture_view_descriptor.as_ref().and_then(|v| v.dimension), Some(TextureViewDimension::Cube));
        // Level 0, face 3, texel (1, 2) reads back.
        let (w, h, face3) = image_layer(&image, 3).unwrap();
        assert_eq!((w, h), (4, 4));
        let want = base.get(3, 1, 2);
        assert!((face3[2 * 4 + 1] - want).abs().max_element() < 1e-2, "{} vs {want}", face3[9]);
        // The in-memory image has the same bytes as the file's levels.
        let img = cube_image(&levels);
        assert_eq!(img.data.as_ref().map(Vec::len), image.data.as_ref().map(Vec::len));
        assert_eq!(img.data, image.data);
    }

    #[test]
    fn readback_rows_lose_their_padding() {
        // 16 texels × 8 bytes = 128 bytes, padded to 256 per row.
        let size = 16u32;
        let mut data = vec![0u8; 256 * 16];
        for y in 0..16 {
            data[y * 256] = y as u8 + 1;
        }
        let out = unpad_rows(&data, size).unwrap();
        assert_eq!(out.len(), 128 * 16);
        assert_eq!(out[128 * 5], 6);
        let face = vec![0u8; 32 * 32 * 8];
        assert_eq!(unpad_rows(&face, 32).map(|v| v.len()), Some(face.len()), "aligned rows stay");
        assert!(unpad_rows(&[0u8; 10], 32).is_none());
    }
}
