//! A terrain's data (Unity's TerrainData): a square grid of heights and, for
//! each grid point, the weights of the four texture layers (the splat map).
//!
//! In memory the values are `f32` (heights 0..1 of the terrain's max height,
//! weights 0..1 summing to 1), so brush strokes with a low opacity still add
//! up. On disk they are quantized: a `.terrain` file (format below).
//!
//! # The `.terrain` file, version 1
//!
//! Little endian, no compression:
//!
//! | offset | size | value |
//! |---|---|---|
//! | 0 | 4 | magic `BTRN` |
//! | 4 | 4 | format version, `u32` = 1 |
//! | 8 | 4 | resolution `n`, `u32`: grid points per side (33, 65, 129, 257, 513 or 1025) |
//! | 12 | 4 | layer channels, `u32` = 4 |
//! | 16 | 2·n·n | heights, `u16`, row by row (row = z, column = x): 0 = the terrain's origin height, 65535 = its max height |
//! | 16 + 2·n·n | 4·n·n | splat weights, 4 × `u8` per grid point (layers 0..3, summing to about 255), same order |
//!
//! Point (x, z) of the grid sits at `(x / (n - 1) * width, z / (n - 1) * length)`
//! in the terrain's own space (its origin is the grid's first corner, like Unity).

/// The file extension of terrain data files (`terrains/Hills.terrain`).
pub const TERRAIN_EXTENSION: &str = "terrain";
/// The first four bytes of a terrain data file.
pub const MAGIC: [u8; 4] = *b"BTRN";
/// The file format this code writes (and the newest it reads).
pub const FORMAT_VERSION: u32 = 1;
/// Texture layers per terrain (one RGBA splat map).
pub const LAYER_COUNT: usize = 4;
/// Heightmap resolutions offered (Unity's: 2^n + 1 points per side).
pub const RESOLUTIONS: [u32; 6] = [33, 65, 129, 257, 513, 1025];
/// The resolution of a new terrain.
pub const DEFAULT_RESOLUTION: u32 = 257;
/// Bytes before the heights.
const HEADER_LEN: usize = 16;
/// The largest resolution a file may have (sanity limit when reading).
const MAX_RESOLUTION: u32 = 4097;

/// Whether a file name is a terrain data file.
pub fn is_terrain_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".terrain")
}

/// A rectangle of grid points, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TexelRect {
    pub x0: u32,
    pub z0: u32,
    pub x1: u32,
    pub z1: u32,
}

impl TexelRect {
    /// Every point of a grid of `resolution` points per side.
    pub fn full(resolution: u32) -> Self {
        let last = resolution.saturating_sub(1);
        TexelRect { x0: 0, z0: 0, x1: last, z1: last }
    }

    /// The smallest rectangle holding both.
    pub fn union(self, o: TexelRect) -> TexelRect {
        TexelRect { x0: self.x0.min(o.x0), z0: self.z0.min(o.z0), x1: self.x1.max(o.x1), z1: self.z1.max(o.z1) }
    }

    /// Grown by `by` points on every side, kept inside the grid.
    pub fn expanded(self, by: u32, resolution: u32) -> TexelRect {
        let last = resolution.saturating_sub(1);
        TexelRect {
            x0: self.x0.saturating_sub(by),
            z0: self.z0.saturating_sub(by),
            x1: (self.x1 + by).min(last),
            z1: (self.z1 + by).min(last),
        }
    }

    pub fn width(&self) -> u32 {
        self.x1 - self.x0 + 1
    }

    pub fn length(&self) -> u32 {
        self.z1 - self.z0 + 1
    }

    /// Number of grid points.
    pub fn count(&self) -> usize {
        self.width() as usize * self.length() as usize
    }

    /// The points, row by row.
    pub fn points(self) -> impl Iterator<Item = (u32, u32)> {
        (self.z0..=self.z1).flat_map(move |z| (self.x0..=self.x1).map(move |x| (x, z)))
    }
}

/// A terrain's heights and splat weights (see the module docs).
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainData {
    resolution: u32,
    /// 0..1 of the terrain's max height, row by row (z), `resolution²` values.
    heights: Vec<f32>,
    /// The four layer weights per point (sum 1), same order.
    splat: Vec<[f32; LAYER_COUNT]>,
}

/// A copy of part of a terrain's data (for undo).
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainRegion {
    pub rect: TexelRect,
    pub heights: Vec<f32>,
    pub splat: Vec<[f32; LAYER_COUNT]>,
}

impl TerrainRegion {
    /// Bytes it holds (for the undo memory display).
    pub fn bytes(&self) -> usize {
        self.heights.len() * 4 + self.splat.len() * 16
    }
}

/// Weights that sum to 1 (all on the first layer when they are all zero).
pub fn normalized_weights(w: [f32; LAYER_COUNT]) -> [f32; LAYER_COUNT] {
    let w = w.map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
    let sum: f32 = w.iter().sum();
    if sum <= 1e-6 {
        return [1.0, 0.0, 0.0, 0.0];
    }
    w.map(|v| v / sum)
}

impl TerrainData {
    /// A flat terrain at `height` (0..1 of the max height), all on layer 0.
    pub fn flat(resolution: u32, height: f32) -> Self {
        let resolution = resolution.clamp(2, MAX_RESOLUTION);
        let n = (resolution * resolution) as usize;
        TerrainData { resolution, heights: vec![height.clamp(0.0, 1.0); n], splat: vec![[1.0, 0.0, 0.0, 0.0]; n] }
    }

    /// Grid points per side.
    pub fn resolution(&self) -> u32 {
        self.resolution
    }

    fn index(&self, x: u32, z: u32) -> usize {
        z as usize * self.resolution as usize + x as usize
    }

    /// The height at a grid point, 0..1 of the max height.
    pub fn height(&self, x: u32, z: u32) -> f32 {
        self.heights[self.index(x.min(self.resolution - 1), z.min(self.resolution - 1))]
    }

    /// Set a grid point's height (clamped to 0..1).
    pub fn set_height(&mut self, x: u32, z: u32, h: f32) {
        let i = self.index(x, z);
        self.heights[i] = if h.is_finite() { h.clamp(0.0, 1.0) } else { 0.0 };
    }

    /// The layer weights at a grid point.
    pub fn weights(&self, x: u32, z: u32) -> [f32; LAYER_COUNT] {
        self.splat[self.index(x.min(self.resolution - 1), z.min(self.resolution - 1))]
    }

    /// Set a grid point's layer weights (normalized to sum 1).
    pub fn set_weights(&mut self, x: u32, z: u32, w: [f32; LAYER_COUNT]) {
        let i = self.index(x, z);
        self.splat[i] = normalized_weights(w);
    }

    /// All heights, row by row.
    pub fn heights(&self) -> &[f32] {
        &self.heights
    }

    /// The lowest and highest height (0..1).
    pub fn height_range(&self) -> (f32, f32) {
        self.heights.iter().fold((f32::MAX, f32::MIN), |(lo, hi), h| (lo.min(*h), hi.max(*h)))
    }

    /// The height between grid points (bilinear), at `u, v` in 0..1 across
    /// the terrain (clamped to its edges); 0..1 of the max height.
    pub fn sample_height(&self, u: f32, v: f32) -> f32 {
        let (x0, z0, tx, tz) = self.cell_at(u, v);
        let h00 = self.height(x0, z0);
        let h10 = self.height(x0 + 1, z0);
        let h01 = self.height(x0, z0 + 1);
        let h11 = self.height(x0 + 1, z0 + 1);
        let a = h00 + (h10 - h00) * tx;
        let b = h01 + (h11 - h01) * tx;
        a + (b - a) * tz
    }

    /// The layer weights between grid points (bilinear, normalized).
    pub fn sample_weights(&self, u: f32, v: f32) -> [f32; LAYER_COUNT] {
        let (x0, z0, tx, tz) = self.cell_at(u, v);
        let w00 = self.weights(x0, z0);
        let w10 = self.weights(x0 + 1, z0);
        let w01 = self.weights(x0, z0 + 1);
        let w11 = self.weights(x0 + 1, z0 + 1);
        let mut out = [0.0; LAYER_COUNT];
        for (k, o) in out.iter_mut().enumerate() {
            let a = w00[k] + (w10[k] - w00[k]) * tx;
            let b = w01[k] + (w11[k] - w01[k]) * tx;
            *o = a + (b - a) * tz;
        }
        normalized_weights(out)
    }

    /// The cell holding `u, v` (its first corner) and where in it (0..1).
    fn cell_at(&self, u: f32, v: f32) -> (u32, u32, f32, f32) {
        let last = (self.resolution - 1) as f32;
        let fx = (if u.is_finite() { u } else { 0.0 }).clamp(0.0, 1.0) * last;
        let fz = (if v.is_finite() { v } else { 0.0 }).clamp(0.0, 1.0) * last;
        let x0 = (fx.floor() as u32).min(self.resolution - 2);
        let z0 = (fz.floor() as u32).min(self.resolution - 2);
        (x0, z0, fx - x0 as f32, fz - z0 as f32)
    }

    /// The same terrain at another resolution (bilinear resampling of the
    /// heights and the weights), like Unity's Heightmap Resolution change.
    pub fn resampled(&self, resolution: u32) -> TerrainData {
        let resolution = resolution.clamp(2, MAX_RESOLUTION);
        if resolution == self.resolution {
            return self.clone();
        }
        let last = (resolution - 1) as f32;
        let mut out = TerrainData::flat(resolution, 0.0);
        for z in 0..resolution {
            for x in 0..resolution {
                let (u, v) = (x as f32 / last, z as f32 / last);
                let i = out.index(x, z);
                out.heights[i] = self.sample_height(u, v);
                out.splat[i] = self.sample_weights(u, v);
            }
        }
        out
    }

    /// A copy of the points in `rect`.
    pub fn region(&self, rect: TexelRect) -> TerrainRegion {
        let mut heights = Vec::with_capacity(rect.count());
        let mut splat = Vec::with_capacity(rect.count());
        for (x, z) in rect.points() {
            let i = self.index(x, z);
            heights.push(self.heights[i]);
            splat.push(self.splat[i]);
        }
        TerrainRegion { rect, heights, splat }
    }

    /// Put a copied region back. False (nothing changed) when it does not
    /// fit this grid.
    pub fn put_region(&mut self, region: &TerrainRegion) -> bool {
        let r = region.rect;
        if r.x1 >= self.resolution || r.z1 >= self.resolution || region.heights.len() != r.count() || region.splat.len() != r.count() {
            return false;
        }
        for (k, (x, z)) in r.points().enumerate() {
            let i = self.index(x, z);
            self.heights[i] = region.heights[k];
            self.splat[i] = region.splat[k];
        }
        true
    }

    /// Layer `layer` was removed: the weights of the layers after it move
    /// down one channel (so they stay with their layers), the last channel
    /// empties, and each point's weights are normalized again.
    pub fn remove_layer_weights(&mut self, layer: usize) {
        if layer >= LAYER_COUNT {
            return;
        }
        for w in &mut self.splat {
            let mut out = [0.0; LAYER_COUNT];
            let mut k = 0;
            for (i, v) in w.iter().enumerate() {
                if i != layer {
                    out[k] = *v;
                    k += 1;
                }
            }
            *w = normalized_weights(out);
        }
    }

    /// The splat map as RGBA8 pixels (layer 0 in red … layer 3 in alpha).
    pub fn splat_rgba8(&self) -> Vec<u8> {
        self.splat.iter().flat_map(|w| w.map(quantize_weight)).collect()
    }

    /// Write the points of `rect` into an RGBA8 copy of the splat map.
    pub fn write_splat_rgba8(&self, rect: TexelRect, pixels: &mut [u8]) {
        for (x, z) in rect.points() {
            let i = self.index(x, z);
            if let Some(px) = pixels.get_mut(i * 4..i * 4 + 4) {
                px.copy_from_slice(&self.splat[i].map(quantize_weight));
            }
        }
    }

    /// The `.terrain` file's bytes (see the module docs).
    pub fn to_bytes(&self) -> Vec<u8> {
        let n = self.heights.len();
        let mut out = Vec::with_capacity(HEADER_LEN + n * 6);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&self.resolution.to_le_bytes());
        out.extend_from_slice(&(LAYER_COUNT as u32).to_le_bytes());
        for h in &self.heights {
            out.extend_from_slice(&quantize_height(*h).to_le_bytes());
        }
        out.extend_from_slice(&self.splat_rgba8());
        out
    }

    /// Read a `.terrain` file's bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<TerrainData, String> {
        if bytes.len() < HEADER_LEN || bytes[0..4] != MAGIC {
            return Err("not a terrain data file (no BTRN header)".into());
        }
        let word = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        let version = word(4);
        if version == 0 || version > FORMAT_VERSION {
            return Err(format!("terrain data format version {version} is not supported (this editor reads 1..={FORMAT_VERSION})"));
        }
        let resolution = word(8);
        if !(2..=MAX_RESOLUTION).contains(&resolution) {
            return Err(format!("bad terrain resolution {resolution}"));
        }
        let channels = word(12) as usize;
        if channels != LAYER_COUNT {
            return Err(format!("terrain data has {channels} layer channels; {LAYER_COUNT} expected"));
        }
        let n = (resolution * resolution) as usize;
        let need = HEADER_LEN + n * 2 + n * channels;
        if bytes.len() < need {
            return Err(format!("terrain data is cut short ({} of {need} bytes)", bytes.len()));
        }
        let heights = (0..n)
            .map(|i| {
                let at = HEADER_LEN + i * 2;
                u16::from_le_bytes([bytes[at], bytes[at + 1]]) as f32 / 65535.0
            })
            .collect();
        let base = HEADER_LEN + n * 2;
        let splat = (0..n)
            .map(|i| {
                let px = &bytes[base + i * 4..base + i * 4 + 4];
                normalized_weights([px[0], px[1], px[2], px[3]].map(|b| b as f32 / 255.0))
            })
            .collect();
        Ok(TerrainData { resolution, heights, splat })
    }
}

fn quantize_height(h: f32) -> u16 {
    (h.clamp(0.0, 1.0) * 65535.0).round() as u16
}

fn quantize_weight(w: f32) -> u8 {
    (w.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> TerrainData {
        let mut d = TerrainData::flat(33, 0.25);
        for z in 0..33 {
            for x in 0..33 {
                d.set_height(x, z, (x as f32 * 0.03 + z as f32 * 0.01) % 1.0);
            }
        }
        d.set_weights(4, 7, [0.0, 1.0, 0.0, 0.0]);
        d.set_weights(5, 7, [0.25, 0.25, 0.5, 0.0]);
        d
    }

    #[test]
    fn a_data_file_round_trips() {
        let d = sample();
        let bytes = d.to_bytes();
        assert_eq!(&bytes[0..4], b"BTRN");
        assert_eq!(bytes.len(), 16 + 33 * 33 * 6);
        let back = TerrainData::from_bytes(&bytes).unwrap();
        assert_eq!(back.resolution(), 33);
        for (a, b) in d.heights().iter().zip(back.heights()) {
            assert!((a - b).abs() <= 0.5 / 65535.0 + 1e-7, "{a} vs {b}");
        }
        let w = back.weights(5, 7);
        assert!((w[0] - 0.25).abs() < 0.01 && (w[2] - 0.5).abs() < 0.01, "{w:?}");
        assert_eq!(back.weights(4, 7), [0.0, 1.0, 0.0, 0.0]);
        // Written again, the bytes are the same (quantizing is stable).
        assert_eq!(back.to_bytes(), bytes);
    }

    #[test]
    fn bad_files_are_refused() {
        assert!(TerrainData::from_bytes(b"nope").is_err());
        let mut bytes = sample().to_bytes();
        bytes[4] = 9; // a future version
        assert!(TerrainData::from_bytes(&bytes).unwrap_err().contains("version 9"));
        let short = &sample().to_bytes()[..100];
        assert!(TerrainData::from_bytes(short).unwrap_err().contains("cut short"));
    }

    #[test]
    fn resampling_keeps_the_shape() {
        let mut d = TerrainData::flat(33, 0.0);
        for z in 0..33 {
            for x in 0..33 {
                d.set_height(x, z, x as f32 / 32.0);
            }
        }
        d.set_weights(32, 32, [0.0, 0.0, 0.0, 1.0]);
        let up = d.resampled(65);
        assert_eq!(up.resolution(), 65);
        // A linear ramp stays the same ramp.
        for x in 0..65 {
            assert!((up.height(x, 10) - x as f32 / 64.0).abs() < 1e-5);
        }
        assert_eq!(up.weights(64, 64), [0.0, 0.0, 0.0, 1.0]);
        let down = up.resampled(17);
        assert!((down.height(8, 3) - 0.5).abs() < 1e-5);
        // Same resolution: the same data.
        assert_eq!(d.resampled(33), d);
    }

    #[test]
    fn regions_copy_and_restore() {
        let mut d = sample();
        let rect = TexelRect { x0: 3, z0: 5, x1: 6, z1: 9 };
        let saved = d.region(rect);
        assert_eq!(saved.heights.len(), 4 * 5);
        for (x, z) in rect.points() {
            d.set_height(x, z, 1.0);
        }
        assert!(d.put_region(&saved));
        assert_eq!(d, sample());
        // A region from a bigger grid does not fit.
        let big = TerrainData::flat(65, 0.0).region(TexelRect { x0: 40, z0: 40, x1: 50, z1: 50 });
        assert!(!d.put_region(&big));
    }

    #[test]
    fn removing_a_layer_keeps_the_others_painted() {
        let mut d = TerrainData::flat(3, 0.0);
        d.set_weights(0, 0, [0.0, 0.0, 1.0, 0.0]);
        d.set_weights(1, 0, [0.5, 0.5, 0.0, 0.0]);
        d.remove_layer_weights(1);
        assert_eq!(d.weights(0, 0), [0.0, 1.0, 0.0, 0.0], "layer 2 is layer 1 now");
        assert_eq!(d.weights(1, 0), [1.0, 0.0, 0.0, 0.0], "renormalized");
        // Everything was on the removed layer: back to layer 0.
        d.set_weights(2, 2, [0.0, 1.0, 0.0, 0.0]);
        d.remove_layer_weights(1);
        assert_eq!(d.weights(2, 2), [1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn bilinear_height_between_points() {
        let mut d = TerrainData::flat(3, 0.0);
        d.set_height(1, 1, 1.0);
        assert!((d.sample_height(0.5, 0.5) - 1.0).abs() < 1e-6);
        assert!((d.sample_height(0.25, 0.5) - 0.5).abs() < 1e-6);
        assert_eq!(d.sample_height(-3.0, 9.0), 0.0);
        assert_eq!(TexelRect::full(3), TexelRect { x0: 0, z0: 0, x1: 2, z1: 2 });
        assert_eq!(TexelRect { x0: 0, z0: 1, x1: 1, z1: 1 }.expanded(1, 3), TexelRect::full(3));
    }
}
