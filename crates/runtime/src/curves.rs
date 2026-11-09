//! Curves and gradients for scene data (Unity's `AnimationCurve`,
//! `ParticleSystem.MinMaxCurve`, `Gradient` and `MinMaxGradient`).
//!
//! - [`AnimCurve`]: keys with a time, a value and in / out tangents,
//!   evaluated as a cubic Hermite spline (Unity's AnimationCurve). Before the
//!   first key it holds the first value, after the last the last one.
//! - [`MinMaxCurve`]: a number that is a constant, random between two
//!   constants, a curve, or random between two curves, with a multiplier for
//!   the curve modes (the Particle System's curve fields).
//! - [`Gradient`]: colour keys and alpha keys, blended or fixed (stepped).
//! - [`MinMaxGradient`]: a colour, random between two colours, a gradient,
//!   random between two gradients, or a random colour of a gradient.
//!
//! All of them are plain scene data (`Reflect`, saved in `.scn.ron` files;
//! also `serde` for other files). Evaluation is cheap: a curve is a short
//! key search and a Hermite polynomial; for many evaluations a frame (a
//! particle per particle) [`GradientLut`] / [`MinMaxGradientLut`] bake a
//! gradient into a table once, so a lookup is a lerp of two table entries.
//! The editor draws these types with a curve and a gradient editor wherever
//! a component uses them.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

// ---- AnimCurve -----------------------------------------------------------------

/// One key of an [`AnimCurve`]: `value` at `time`, with the slopes the curve
/// arrives with (`in_tangent`) and leaves with (`out_tangent`), in value
/// units per time unit.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Keyframe {
    pub time: f32,
    pub value: f32,
    pub in_tangent: f32,
    pub out_tangent: f32,
}

impl Default for Keyframe {
    fn default() -> Self {
        Self { time: 0.0, value: 0.0, in_tangent: 0.0, out_tangent: 0.0 }
    }
}

impl Keyframe {
    /// A key with flat tangents.
    pub const fn new(time: f32, value: f32) -> Self {
        Self { time, value, in_tangent: 0.0, out_tangent: 0.0 }
    }

    pub const fn with_tangents(time: f32, value: f32, in_tangent: f32, out_tangent: f32) -> Self {
        Self { time, value, in_tangent, out_tangent }
    }
}

/// A curve through keys (Unity's AnimationCurve). Keys are kept in time
/// order; between two keys the curve is a cubic Hermite segment shaped by
/// their tangents. Particle curves run over time 0..1 (a particle's life, or
/// the system's duration).
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct AnimCurve {
    pub keys: Vec<Keyframe>,
}

impl Default for AnimCurve {
    /// A straight line from 0 to 1 (what a new curve field shows).
    fn default() -> Self {
        Self::linear(0.0, 0.0, 1.0, 1.0)
    }
}

impl AnimCurve {
    /// `value` everywhere (two flat keys at 0 and 1).
    pub fn constant(value: f32) -> Self {
        Self { keys: vec![Keyframe::new(0.0, value), Keyframe::new(1.0, value)] }
    }

    /// A straight line from (t0, v0) to (t1, v1).
    pub fn linear(t0: f32, v0: f32, t1: f32, v1: f32) -> Self {
        let slope = if (t1 - t0).abs() > 1e-6 { (v1 - v0) / (t1 - t0) } else { 0.0 };
        Self { keys: vec![Keyframe::with_tangents(t0, v0, slope, slope), Keyframe::with_tangents(t1, v1, slope, slope)] }
    }

    /// Straight lines through the points (time, value), in time order.
    pub fn from_points(points: &[(f32, f32)]) -> Self {
        let mut c = Self { keys: points.iter().map(|&(t, v)| Keyframe::new(t, v)).collect() };
        c.sort();
        c.set_linear_tangents();
        c
    }

    /// An S-curve from (0, v0) to (1, v1): flat at both ends (Unity's "Ease In Out").
    pub fn ease_in_out(v0: f32, v1: f32) -> Self {
        Self { keys: vec![Keyframe::new(0.0, v0), Keyframe::new(1.0, v1)] }
    }

    /// The curve's value at `t`. No keys: 0; one key: its value.
    #[inline]
    pub fn evaluate(&self, t: f32) -> f32 {
        let keys = &self.keys;
        match keys.len() {
            0 => return 0.0,
            1 => return keys[0].value,
            _ => {}
        }
        let first = &keys[0];
        let last = &keys[keys.len() - 1];
        if !(t > first.time) {
            return first.value;
        }
        if t >= last.time {
            return last.value;
        }
        // The first key after t (1..len): curves have a handful of keys.
        let i = keys.partition_point(|k| k.time <= t).clamp(1, keys.len() - 1);
        hermite(&keys[i - 1], &keys[i], t)
    }

    /// Put the keys in time order.
    pub fn sort(&mut self) {
        self.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    }

    /// Each key's tangents point straight at its neighbours (Unity's Both Tangents ▸ Linear).
    pub fn set_linear_tangents(&mut self) {
        for i in 0..self.keys.len() {
            self.set_key_linear(i);
        }
    }

    /// Smooth tangents through every key (Unity's Auto / Clamped Auto).
    pub fn set_smooth_tangents(&mut self) {
        for i in 0..self.keys.len() {
            self.set_key_smooth(i);
        }
    }

    /// Flat tangents on every key.
    pub fn set_flat_tangents(&mut self) {
        for k in &mut self.keys {
            k.in_tangent = 0.0;
            k.out_tangent = 0.0;
        }
    }

    /// Key `i`'s tangents point at its neighbours.
    pub fn set_key_linear(&mut self, i: usize) {
        let Some(k) = self.keys.get(i).copied() else { return };
        let slope_to = |o: Option<&Keyframe>| {
            o.filter(|o| (o.time - k.time).abs() > 1e-6).map(|o| (o.value - k.value) / (o.time - k.time))
        };
        let prev = if i > 0 { slope_to(self.keys.get(i - 1)) } else { None };
        let next = slope_to(self.keys.get(i + 1));
        let key = &mut self.keys[i];
        key.in_tangent = prev.or(next).unwrap_or(0.0);
        key.out_tangent = next.or(prev).unwrap_or(0.0);
    }

    /// Key `i`'s tangent follows the line between its neighbours (flat at
    /// the ends and at a peak or a dip, so the curve doesn't overshoot).
    pub fn set_key_smooth(&mut self, i: usize) {
        let n = self.keys.len();
        if i >= n {
            return;
        }
        let tangent = if i == 0 || i + 1 >= n {
            0.0
        } else {
            let (a, k, b) = (self.keys[i - 1], self.keys[i], self.keys[i + 1]);
            let rising = (k.value - a.value) * (b.value - k.value);
            if rising <= 0.0 || (b.time - a.time).abs() < 1e-6 { 0.0 } else { (b.value - a.value) / (b.time - a.time) }
        };
        self.keys[i].in_tangent = tangent;
        self.keys[i].out_tangent = tangent;
    }

    /// Add a key at `time` (smooth tangents); returns its index.
    pub fn add_key(&mut self, time: f32, value: f32) -> usize {
        let i = self.keys.partition_point(|k| k.time <= time);
        self.keys.insert(i, Keyframe::new(time, value));
        self.set_key_smooth(i);
        i
    }

    /// Remove key `i`; a curve keeps at least one key.
    pub fn remove_key(&mut self, i: usize) -> bool {
        if self.keys.len() <= 1 || i >= self.keys.len() {
            return false;
        }
        self.keys.remove(i);
        true
    }

    /// The lowest and highest value the curve reaches over its keys' span
    /// (sampled; for drawing it).
    pub fn value_range(&self) -> (f32, f32) {
        let (Some(first), Some(last)) = (self.keys.first(), self.keys.last()) else { return (0.0, 0.0) };
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for k in &self.keys {
            lo = lo.min(k.value);
            hi = hi.max(k.value);
        }
        const SAMPLES: usize = 48;
        for s in 0..=SAMPLES {
            let t = first.time + (last.time - first.time) * s as f32 / SAMPLES as f32;
            let v = self.evaluate(t);
            lo = lo.min(v);
            hi = hi.max(v);
        }
        (lo, hi)
    }
}

/// The Hermite segment between keys `a` and `b` at `t` (a.time <= t <= b.time).
#[inline]
fn hermite(a: &Keyframe, b: &Keyframe, t: f32) -> f32 {
    let dt = b.time - a.time;
    if dt <= 1e-6 {
        return b.value;
    }
    let s = (t - a.time) / dt;
    let s2 = s * s;
    let s3 = s2 * s;
    let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
    let h10 = s3 - 2.0 * s2 + s;
    let h01 = -2.0 * s3 + 3.0 * s2;
    let h11 = s3 - s2;
    h00 * a.value + h10 * dt * a.out_tangent + h01 * b.value + h11 * dt * b.in_tangent
}

// ---- MinMaxCurve ---------------------------------------------------------------

/// A number that can vary (Unity's MinMaxCurve): a constant, random between
/// two constants, a curve over time 0..1, or random between two curves. The
/// curve modes multiply the curve by `multiplier`.
///
/// [`MinMaxCurve::evaluate`] takes the time (0..1: a particle's age over its
/// lifetime, or the system's time over its duration) and a random number
/// 0..1 that stays the same for one particle, so "random between" picks one
/// value (or one curve in between) per particle.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum MinMaxCurve {
    Constant(f32),
    RandomBetweenTwoConstants { min: f32, max: f32 },
    Curve { multiplier: f32, curve: AnimCurve },
    RandomBetweenTwoCurves { multiplier: f32, min: AnimCurve, max: AnimCurve },
}

impl Default for MinMaxCurve {
    fn default() -> Self {
        MinMaxCurve::Constant(0.0)
    }
}

impl From<f32> for MinMaxCurve {
    fn from(v: f32) -> Self {
        MinMaxCurve::Constant(v)
    }
}

/// The modes of a [`MinMaxCurve`] (for the editor's mode menu and the API).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveMode {
    Constant,
    RandomBetweenTwoConstants,
    Curve,
    RandomBetweenTwoCurves,
}

impl CurveMode {
    pub const ALL: [CurveMode; 4] =
        [CurveMode::Constant, CurveMode::RandomBetweenTwoConstants, CurveMode::Curve, CurveMode::RandomBetweenTwoCurves];

    pub fn label(self) -> &'static str {
        match self {
            CurveMode::Constant => "Constant",
            CurveMode::RandomBetweenTwoConstants => "Random Between Two Constants",
            CurveMode::Curve => "Curve",
            CurveMode::RandomBetweenTwoCurves => "Random Between Two Curves",
        }
    }
}

impl MinMaxCurve {
    pub fn constant(v: f32) -> Self {
        MinMaxCurve::Constant(v)
    }

    pub fn between(min: f32, max: f32) -> Self {
        MinMaxCurve::RandomBetweenTwoConstants { min, max }
    }

    pub fn curve(multiplier: f32, curve: AnimCurve) -> Self {
        MinMaxCurve::Curve { multiplier, curve }
    }

    pub fn between_curves(multiplier: f32, min: AnimCurve, max: AnimCurve) -> Self {
        MinMaxCurve::RandomBetweenTwoCurves { multiplier, min, max }
    }

    /// The value at time `t` (0..1) for a particle whose random number is `r` (0..1).
    #[inline]
    pub fn evaluate(&self, t: f32, r: f32) -> f32 {
        match self {
            MinMaxCurve::Constant(v) => *v,
            MinMaxCurve::RandomBetweenTwoConstants { min, max } => min + (max - min) * r,
            MinMaxCurve::Curve { multiplier, curve } => curve.evaluate(t) * multiplier,
            MinMaxCurve::RandomBetweenTwoCurves { multiplier, min, max } => {
                let a = min.evaluate(t);
                (a + (max.evaluate(t) - a) * r) * multiplier
            }
        }
    }

    pub fn mode(&self) -> CurveMode {
        match self {
            MinMaxCurve::Constant(_) => CurveMode::Constant,
            MinMaxCurve::RandomBetweenTwoConstants { .. } => CurveMode::RandomBetweenTwoConstants,
            MinMaxCurve::Curve { .. } => CurveMode::Curve,
            MinMaxCurve::RandomBetweenTwoCurves { .. } => CurveMode::RandomBetweenTwoCurves,
        }
    }

    /// The same value in another mode, keeping what it can (Unity's mode
    /// menu): a constant becomes a flat curve, a curve's multiplier its
    /// constant, two constants two flat curves.
    pub fn with_mode(&self, mode: CurveMode) -> Self {
        let (lo, hi) = self.bounds();
        match mode {
            CurveMode::Constant => MinMaxCurve::Constant(hi),
            CurveMode::RandomBetweenTwoConstants => MinMaxCurve::RandomBetweenTwoConstants { min: lo, max: hi },
            CurveMode::Curve => match self {
                MinMaxCurve::Curve { .. } => self.clone(),
                MinMaxCurve::RandomBetweenTwoCurves { multiplier, max, .. } => MinMaxCurve::Curve { multiplier: *multiplier, curve: max.clone() },
                _ => MinMaxCurve::Curve { multiplier: if hi == 0.0 { 1.0 } else { hi }, curve: AnimCurve::constant(1.0) },
            },
            CurveMode::RandomBetweenTwoCurves => match self {
                MinMaxCurve::RandomBetweenTwoCurves { .. } => self.clone(),
                MinMaxCurve::Curve { multiplier, curve } => {
                    MinMaxCurve::RandomBetweenTwoCurves { multiplier: *multiplier, min: AnimCurve::constant(0.0), max: curve.clone() }
                }
                _ => {
                    let m = if hi == 0.0 { 1.0 } else { hi };
                    MinMaxCurve::RandomBetweenTwoCurves { multiplier: m, min: AnimCurve::constant(lo / m), max: AnimCurve::constant(1.0) }
                }
            },
        }
    }

    /// The smallest and largest value it can take (curves sampled).
    pub fn bounds(&self) -> (f32, f32) {
        let order = |a: f32, b: f32| if a <= b { (a, b) } else { (b, a) };
        match self {
            MinMaxCurve::Constant(v) => (*v, *v),
            MinMaxCurve::RandomBetweenTwoConstants { min, max } => order(*min, *max),
            MinMaxCurve::Curve { multiplier, curve } => {
                let (lo, hi) = curve.value_range();
                order(lo * multiplier, hi * multiplier)
            }
            MinMaxCurve::RandomBetweenTwoCurves { multiplier, min, max } => {
                let (a, b) = min.value_range();
                let (c, d) = max.value_range();
                order(a.min(c) * multiplier, b.max(d) * multiplier)
            }
        }
    }

    /// The constant value, when it is one.
    pub fn as_constant(&self) -> Option<f32> {
        match self {
            MinMaxCurve::Constant(v) => Some(*v),
            _ => None,
        }
    }

    /// Always zero (a module can skip its work).
    pub fn is_zero(&self) -> bool {
        self.bounds() == (0.0, 0.0)
    }
}

// ---- Gradient ------------------------------------------------------------------

/// A colour key of a [`Gradient`] (its alpha is ignored: alpha has its own keys).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct GradientColorKey {
    pub time: f32,
    pub color: Color,
}

impl Default for GradientColorKey {
    fn default() -> Self {
        Self { time: 0.0, color: Color::WHITE }
    }
}

/// An alpha key of a [`Gradient`].
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct GradientAlphaKey {
    pub time: f32,
    pub alpha: f32,
}

impl Default for GradientAlphaKey {
    fn default() -> Self {
        Self { time: 0.0, alpha: 1.0 }
    }
}

/// How a [`Gradient`] goes from key to key.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum GradientMode {
    /// Colours blend smoothly (linear, in linear colour space).
    #[default]
    Blend,
    /// Each key's colour holds up to it: hard steps.
    Fixed,
}

/// Colour and alpha keys over time 0..1 (Unity's Gradient). Colours blend in
/// linear space. No colour keys: white; no alpha keys: opaque.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Gradient {
    pub mode: GradientMode,
    pub color_keys: Vec<GradientColorKey>,
    pub alpha_keys: Vec<GradientAlphaKey>,
}

impl Default for Gradient {
    /// White, opaque (Unity's new gradient).
    fn default() -> Self {
        Self::new(&[(0.0, Color::WHITE), (1.0, Color::WHITE)], &[(0.0, 1.0), (1.0, 1.0)])
    }
}

impl Gradient {
    /// Colour keys (time, colour) and alpha keys (time, alpha), sorted by time.
    pub fn new(colors: &[(f32, Color)], alphas: &[(f32, f32)]) -> Self {
        let mut g = Self {
            mode: GradientMode::Blend,
            color_keys: colors.iter().map(|&(time, color)| GradientColorKey { time, color }).collect(),
            alpha_keys: alphas.iter().map(|&(time, alpha)| GradientAlphaKey { time, alpha }).collect(),
        };
        g.sort();
        g
    }

    /// From `from` to `to`, colour and alpha (their alphas become the alpha keys).
    pub fn fade(from: Color, to: Color) -> Self {
        Self::new(&[(0.0, from), (1.0, to)], &[(0.0, from.alpha()), (1.0, to.alpha())])
    }

    pub fn sort(&mut self) {
        self.color_keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        self.alpha_keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    }

    /// The linear colour at `t` (0..1). Converts the keys each call: for
    /// many evaluations use a [`GradientLut`].
    pub fn evaluate(&self, t: f32) -> LinearRgba {
        let rgb = key_lerp(&self.color_keys, t, self.mode, |k| k.time, |k| k.color.to_linear(), |a, b, f| a.mix(&b, f))
            .unwrap_or(LinearRgba::WHITE);
        let alpha = key_lerp(&self.alpha_keys, t, self.mode, |k| k.time, |k| k.alpha, |a, b, f| a + (b - a) * f).unwrap_or(1.0);
        LinearRgba::new(rgb.red, rgb.green, rgb.blue, alpha)
    }
}

/// Blend between the keys around `t` (keys in time order).
fn key_lerp<K, V: Copy>(
    keys: &[K],
    t: f32,
    mode: GradientMode,
    time: impl Fn(&K) -> f32,
    value: impl Fn(&K) -> V,
    mix: impl Fn(V, V, f32) -> V,
) -> Option<V> {
    let first = keys.first()?;
    let last = keys.last()?;
    if t <= time(first) {
        return Some(value(first));
    }
    if t >= time(last) {
        return Some(value(last));
    }
    let i = keys.partition_point(|k| time(k) < t).clamp(1, keys.len() - 1);
    let (a, b) = (&keys[i - 1], &keys[i]);
    match mode {
        GradientMode::Fixed => Some(value(b)),
        GradientMode::Blend => {
            let span = time(b) - time(a);
            let f = if span > 1e-6 { ((t - time(a)) / span).clamp(0.0, 1.0) } else { 1.0 };
            Some(mix(value(a), value(b), f))
        }
    }
}

/// Entries of a [`GradientLut`].
pub const GRADIENT_LUT_SIZE: usize = 64;

/// A [`Gradient`] baked into a table of linear colours: sampling is a lerp of
/// two entries (no colour space conversion), for evaluating it per particle.
#[derive(Clone, Debug, PartialEq)]
pub struct GradientLut {
    colors: [LinearRgba; GRADIENT_LUT_SIZE],
    fixed: bool,
}

impl GradientLut {
    pub fn new(g: &Gradient) -> Self {
        let mut colors = [LinearRgba::WHITE; GRADIENT_LUT_SIZE];
        for (i, c) in colors.iter_mut().enumerate() {
            *c = g.evaluate(i as f32 / (GRADIENT_LUT_SIZE - 1) as f32);
        }
        Self { colors, fixed: g.mode == GradientMode::Fixed }
    }

    #[inline]
    pub fn sample(&self, t: f32) -> LinearRgba {
        let x = t.clamp(0.0, 1.0) * (GRADIENT_LUT_SIZE - 1) as f32;
        let i = (x as usize).min(GRADIENT_LUT_SIZE - 2);
        if self.fixed {
            return self.colors[if x - i as f32 > 1e-4 { i + 1 } else { i }];
        }
        let f = x - i as f32;
        let (a, b) = (self.colors[i], self.colors[i + 1]);
        LinearRgba::new(
            a.red + (b.red - a.red) * f,
            a.green + (b.green - a.green) * f,
            a.blue + (b.blue - a.blue) * f,
            a.alpha + (b.alpha - a.alpha) * f,
        )
    }
}

// ---- MinMaxGradient --------------------------------------------------------------

/// A colour that can vary (Unity's MinMaxGradient). `evaluate` takes a time
/// 0..1 and a per-particle random number 0..1, as [`MinMaxCurve`].
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum MinMaxGradient {
    Color(Color),
    RandomBetweenTwoColors { min: Color, max: Color },
    Gradient(Gradient),
    RandomBetweenTwoGradients { min: Gradient, max: Gradient },
    /// A random point of the gradient per particle (Unity's Random Color).
    RandomColor(Gradient),
}

impl Default for MinMaxGradient {
    fn default() -> Self {
        MinMaxGradient::Color(Color::WHITE)
    }
}

/// The modes of a [`MinMaxGradient`] (for the editor's mode menu).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientValueMode {
    Color,
    RandomBetweenTwoColors,
    Gradient,
    RandomBetweenTwoGradients,
    RandomColor,
}

impl GradientValueMode {
    pub const ALL: [GradientValueMode; 5] = [
        GradientValueMode::Color,
        GradientValueMode::RandomBetweenTwoColors,
        GradientValueMode::Gradient,
        GradientValueMode::RandomBetweenTwoGradients,
        GradientValueMode::RandomColor,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GradientValueMode::Color => "Color",
            GradientValueMode::RandomBetweenTwoColors => "Random Between Two Colors",
            GradientValueMode::Gradient => "Gradient",
            GradientValueMode::RandomBetweenTwoGradients => "Random Between Two Gradients",
            GradientValueMode::RandomColor => "Random Color",
        }
    }
}

impl MinMaxGradient {
    pub fn mode(&self) -> GradientValueMode {
        match self {
            MinMaxGradient::Color(_) => GradientValueMode::Color,
            MinMaxGradient::RandomBetweenTwoColors { .. } => GradientValueMode::RandomBetweenTwoColors,
            MinMaxGradient::Gradient(_) => GradientValueMode::Gradient,
            MinMaxGradient::RandomBetweenTwoGradients { .. } => GradientValueMode::RandomBetweenTwoGradients,
            MinMaxGradient::RandomColor(_) => GradientValueMode::RandomColor,
        }
    }

    /// The same colours in another mode, keeping what it can.
    pub fn with_mode(&self, mode: GradientValueMode) -> Self {
        let first = |g: &Gradient| g.color_keys.first().map(|k| k.color.with_alpha(g.alpha_keys.first().map_or(1.0, |a| a.alpha)));
        let last = |g: &Gradient| g.color_keys.last().map(|k| k.color.with_alpha(g.alpha_keys.last().map_or(1.0, |a| a.alpha)));
        let (a, b, g) = match self {
            MinMaxGradient::Color(c) => (*c, *c, Gradient::fade(*c, *c)),
            MinMaxGradient::RandomBetweenTwoColors { min, max } => (*min, *max, Gradient::fade(*min, *max)),
            MinMaxGradient::Gradient(g) | MinMaxGradient::RandomColor(g) => {
                (first(g).unwrap_or(Color::WHITE), last(g).unwrap_or(Color::WHITE), g.clone())
            }
            MinMaxGradient::RandomBetweenTwoGradients { min, max } => {
                (first(min).unwrap_or(Color::WHITE), first(max).unwrap_or(Color::WHITE), max.clone())
            }
        };
        match mode {
            GradientValueMode::Color => MinMaxGradient::Color(a),
            GradientValueMode::RandomBetweenTwoColors => MinMaxGradient::RandomBetweenTwoColors { min: a, max: b },
            GradientValueMode::Gradient => MinMaxGradient::Gradient(g),
            GradientValueMode::RandomBetweenTwoGradients => match self {
                MinMaxGradient::RandomBetweenTwoGradients { .. } => self.clone(),
                _ => MinMaxGradient::RandomBetweenTwoGradients { min: g.clone(), max: g },
            },
            GradientValueMode::RandomColor => MinMaxGradient::RandomColor(g),
        }
    }

    /// The linear colour at time `t` (0..1) for random number `r` (0..1).
    /// Converts colours each call: per particle, use a [`MinMaxGradientLut`].
    pub fn evaluate(&self, t: f32, r: f32) -> LinearRgba {
        match self {
            MinMaxGradient::Color(c) => c.to_linear(),
            MinMaxGradient::RandomBetweenTwoColors { min, max } => min.to_linear().mix(&max.to_linear(), r),
            MinMaxGradient::Gradient(g) => g.evaluate(t),
            MinMaxGradient::RandomBetweenTwoGradients { min, max } => min.evaluate(t).mix(&max.evaluate(t), r),
            MinMaxGradient::RandomColor(g) => g.evaluate(r),
        }
    }
}

/// A [`MinMaxGradient`] ready for evaluating per particle: colours converted
/// to linear once, gradients baked into tables.
#[derive(Clone, Debug, PartialEq)]
pub enum MinMaxGradientLut {
    Color(LinearRgba),
    TwoColors(LinearRgba, LinearRgba),
    Gradient(Box<GradientLut>),
    TwoGradients(Box<GradientLut>, Box<GradientLut>),
    RandomColor(Box<GradientLut>),
}

impl Default for MinMaxGradientLut {
    fn default() -> Self {
        MinMaxGradientLut::Color(LinearRgba::WHITE)
    }
}

impl MinMaxGradientLut {
    pub fn new(g: &MinMaxGradient) -> Self {
        match g {
            MinMaxGradient::Color(c) => MinMaxGradientLut::Color(c.to_linear()),
            MinMaxGradient::RandomBetweenTwoColors { min, max } => MinMaxGradientLut::TwoColors(min.to_linear(), max.to_linear()),
            MinMaxGradient::Gradient(g) => MinMaxGradientLut::Gradient(Box::new(GradientLut::new(g))),
            MinMaxGradient::RandomBetweenTwoGradients { min, max } => {
                MinMaxGradientLut::TwoGradients(Box::new(GradientLut::new(min)), Box::new(GradientLut::new(max)))
            }
            MinMaxGradient::RandomColor(g) => MinMaxGradientLut::RandomColor(Box::new(GradientLut::new(g))),
        }
    }

    #[inline]
    pub fn sample(&self, t: f32, r: f32) -> LinearRgba {
        match self {
            MinMaxGradientLut::Color(c) => *c,
            MinMaxGradientLut::TwoColors(a, b) => lerp_rgba(*a, *b, r),
            MinMaxGradientLut::Gradient(g) => g.sample(t),
            MinMaxGradientLut::TwoGradients(a, b) => lerp_rgba(a.sample(t), b.sample(t), r),
            MinMaxGradientLut::RandomColor(g) => g.sample(r),
        }
    }
}

#[inline]
pub fn lerp_rgba(a: LinearRgba, b: LinearRgba, f: f32) -> LinearRgba {
    LinearRgba::new(
        a.red + (b.red - a.red) * f,
        a.green + (b.green - a.green) * f,
        a.blue + (b.blue - a.blue) * f,
        a.alpha + (b.alpha - a.alpha) * f,
    )
}

/// Component-wise product of two colours (alpha too).
#[inline]
pub fn mul_rgba(a: LinearRgba, b: LinearRgba) -> LinearRgba {
    LinearRgba::new(a.red * b.red, a.green * b.green, a.blue * b.blue, a.alpha * b.alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn a_curve_holds_its_ends_and_follows_hermite_between() {
        let c = AnimCurve::linear(0.0, 0.0, 1.0, 2.0);
        assert!(close(c.evaluate(0.5), 1.0), "linear tangents: a straight line");
        assert!(close(c.evaluate(0.25), 0.5));
        assert_eq!(c.evaluate(-1.0), 0.0, "before the first key");
        assert_eq!(c.evaluate(3.0), 2.0, "after the last key");
        let ease = AnimCurve::ease_in_out(0.0, 1.0);
        assert!(close(ease.evaluate(0.5), 0.5), "flat tangents: symmetric S");
        assert!(ease.evaluate(0.1) < 0.1, "slow start");
        assert!(ease.evaluate(0.9) > 0.9, "slow end");
        assert_eq!(AnimCurve { keys: vec![] }.evaluate(0.3), 0.0, "no keys");
        assert_eq!(AnimCurve { keys: vec![Keyframe::new(0.4, 7.0)] }.evaluate(0.9), 7.0, "one key");
        // Three keys, linear: each segment straight.
        let tri = AnimCurve::from_points(&[(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]);
        assert!(close(tri.evaluate(0.25), 0.5) && close(tri.evaluate(0.75), 0.5) && close(tri.evaluate(0.5), 1.0));
        // A key's own tangent shapes the curve: out tangent 4 rises faster.
        let steep = AnimCurve { keys: vec![Keyframe::with_tangents(0.0, 0.0, 0.0, 4.0), Keyframe::new(1.0, 1.0)] };
        assert!(steep.evaluate(0.1) > 0.25, "{}", steep.evaluate(0.1));
    }

    #[test]
    fn curve_keys_can_be_added_removed_and_smoothed() {
        let mut c = AnimCurve::constant(1.0);
        let i = c.add_key(0.5, 3.0);
        assert_eq!(i, 1);
        assert_eq!(c.keys.len(), 3);
        assert!(close(c.evaluate(0.5), 3.0));
        assert_eq!(c.keys[1].in_tangent, 0.0, "a peak gets flat tangents");
        assert!(c.remove_key(1));
        assert!(c.remove_key(0));
        assert!(!c.remove_key(0), "the last key stays");
        let mut up = AnimCurve::from_points(&[(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)]);
        up.set_smooth_tangents();
        assert!(close(up.keys[1].out_tangent, 1.0), "the middle key follows its neighbours");
        let (lo, hi) = AnimCurve::from_points(&[(0.0, -1.0), (1.0, 2.0)]).value_range();
        assert!(close(lo, -1.0) && close(hi, 2.0));
    }

    #[test]
    fn min_max_curves_pick_by_mode_and_random() {
        assert_eq!(MinMaxCurve::Constant(3.0).evaluate(0.7, 0.9), 3.0);
        let between = MinMaxCurve::between(2.0, 4.0);
        assert_eq!(between.evaluate(0.0, 0.0), 2.0);
        assert_eq!(between.evaluate(0.0, 0.5), 3.0);
        assert_eq!(between.evaluate(1.0, 1.0), 4.0);
        let curve = MinMaxCurve::curve(10.0, AnimCurve::linear(0.0, 0.0, 1.0, 1.0));
        assert!(close(curve.evaluate(0.3, 0.9), 3.0), "the multiplier scales the curve");
        let two = MinMaxCurve::between_curves(2.0, AnimCurve::constant(0.0), AnimCurve::constant(1.0));
        assert!(close(two.evaluate(0.5, 0.25), 0.5));
        assert_eq!(two.bounds(), (0.0, 2.0));
        assert!(MinMaxCurve::Constant(0.0).is_zero());
        // Changing modes keeps the value where it can.
        let c = MinMaxCurve::Constant(5.0).with_mode(CurveMode::Curve);
        assert!(close(c.evaluate(0.5, 0.0), 5.0), "{c:?}");
        let r = MinMaxCurve::between(1.0, 3.0).with_mode(CurveMode::RandomBetweenTwoCurves);
        assert!(close(r.evaluate(0.5, 0.0), 1.0) && close(r.evaluate(0.5, 1.0), 3.0), "{r:?}");
        assert_eq!(MinMaxCurve::between(1.0, 3.0).with_mode(CurveMode::Constant), MinMaxCurve::Constant(3.0));
    }

    #[test]
    fn gradients_blend_colour_and_alpha_keys_separately() {
        let g = Gradient::new(
            &[(0.0, Color::linear_rgb(1.0, 0.0, 0.0)), (1.0, Color::linear_rgb(0.0, 0.0, 1.0))],
            &[(0.0, 1.0), (0.5, 1.0), (1.0, 0.0)],
        );
        let mid = g.evaluate(0.5);
        assert!(close(mid.red, 0.5) && close(mid.blue, 0.5) && close(mid.alpha, 1.0), "{mid:?}");
        assert!(close(g.evaluate(0.75).alpha, 0.5));
        assert!(close(g.evaluate(-1.0).red, 1.0) && close(g.evaluate(2.0).alpha, 0.0), "clamped at the ends");
        let fixed = Gradient { mode: GradientMode::Fixed, ..g.clone() };
        assert!(close(fixed.evaluate(0.4).blue, 1.0), "fixed: the next key's colour holds");
        let empty = Gradient { mode: GradientMode::Blend, color_keys: vec![], alpha_keys: vec![] };
        assert_eq!(empty.evaluate(0.5), LinearRgba::WHITE);
        // The table gives the same colours.
        let lut = GradientLut::new(&g);
        for t in [0.0, 0.1, 0.33, 0.5, 0.8, 1.0] {
            let (a, b) = (lut.sample(t), g.evaluate(t));
            assert!((a.red - b.red).abs() < 0.02 && (a.alpha - b.alpha).abs() < 0.02, "{t}: {a:?} vs {b:?}");
        }
    }

    #[test]
    fn min_max_gradients_pick_by_mode_and_random() {
        let red = Color::linear_rgb(1.0, 0.0, 0.0);
        let blue = Color::linear_rgb(0.0, 0.0, 1.0);
        let two = MinMaxGradient::RandomBetweenTwoColors { min: red, max: blue };
        assert!(close(two.evaluate(0.0, 0.0).red, 1.0) && close(two.evaluate(0.0, 1.0).blue, 1.0));
        let g = MinMaxGradient::Gradient(Gradient::fade(red, blue));
        assert!(close(g.evaluate(0.5, 0.9).red, 0.5));
        let rc = MinMaxGradient::RandomColor(Gradient::fade(red, blue));
        assert!(close(rc.evaluate(0.0, 1.0).blue, 1.0), "the random number picks the point");
        for v in [two, g, rc] {
            let lut = MinMaxGradientLut::new(&v);
            for (t, r) in [(0.0, 0.0), (0.5, 0.5), (1.0, 0.2)] {
                let (a, b) = (lut.sample(t, r), v.evaluate(t, r));
                assert!((a.red - b.red).abs() < 0.02 && (a.blue - b.blue).abs() < 0.02, "{v:?} {t} {r}: {a:?} {b:?}");
            }
        }
        let back = MinMaxGradient::Color(red).with_mode(GradientValueMode::Gradient);
        assert!(close(back.evaluate(0.7, 0.0).red, 1.0));
    }

    #[test]
    fn values_round_trip_through_serde() {
        let c = MinMaxCurve::curve(2.0, AnimCurve::ease_in_out(0.0, 1.0));
        let text = ron::to_string(&c).unwrap();
        assert_eq!(ron::from_str::<MinMaxCurve>(&text).unwrap(), c);
        let g = MinMaxGradient::Gradient(Gradient::fade(Color::WHITE, Color::BLACK.with_alpha(0.0)));
        let text = ron::to_string(&g).unwrap();
        assert_eq!(ron::from_str::<MinMaxGradient>(&text).unwrap(), g);
    }
}
