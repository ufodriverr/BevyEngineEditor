//! The clip file (`*.anim.ron`): tracks of keys and events, sampling, and
//! the edits the Animation window and the API make.

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::animator::events::{EventArgument, StateEvent, events_passed};

/// File extension of property clips (without the leading dot).
pub const PROPERTY_CLIP_EXTENSION: &str = "anim.ron";

/// Whether a name is a property clip file (`*.anim.ron`), as an Animator
/// state's Motion or an `Animation` component's clip.
pub fn is_property_clip(name: &str) -> bool {
    name.trim().to_ascii_lowercase().ends_with(".anim.ron")
}

/// What a clip does when its time runs past its length (Unity's WrapMode).
#[derive(Serialize, Deserialize, Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Debug, PartialEq, Clone, Default)]
pub enum WrapMode {
    /// Plays once and stops on its last frame.
    #[default]
    Once,
    /// Starts again from the beginning.
    Loop,
    /// Plays forwards, then backwards, and again.
    PingPong,
    /// Holds its last frame and keeps playing (Unity's ClampForever).
    ClampForever,
}

impl WrapMode {
    pub const ALL: [WrapMode; 4] = [WrapMode::Once, WrapMode::Loop, WrapMode::PingPong, WrapMode::ClampForever];

    pub fn label(self) -> &'static str {
        match self {
            WrapMode::Once => "Once",
            WrapMode::Loop => "Loop",
            WrapMode::PingPong => "Ping Pong",
            WrapMode::ClampForever => "Clamp Forever",
        }
    }

    /// "Once", "Loop", "PingPong", "ClampForever" (as the file and the API write it), any case.
    pub fn parse(name: &str) -> Option<WrapMode> {
        let n: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        WrapMode::ALL.into_iter().find(|m| format!("{m:?}").to_ascii_lowercase() == n)
    }

    /// Whether playback goes on past the length (events fire once per loop).
    pub fn repeats(self) -> bool {
        matches!(self, WrapMode::Loop | WrapMode::PingPong)
    }
}

/// Where in a clip of `length` seconds the play time `t` (seconds since it
/// started, any size) is.
pub fn wrap_time(mode: WrapMode, t: f32, length: f32) -> f32 {
    if length <= 0.0 || !t.is_finite() {
        return 0.0;
    }
    match mode {
        WrapMode::Once | WrapMode::ClampForever => t.clamp(0.0, length),
        WrapMode::Loop => t.rem_euclid(length),
        WrapMode::PingPong => {
            let u = t.rem_euclid(2.0 * length);
            if u > length { 2.0 * length - u } else { u }
        }
    }
}

/// How a key's tangents are set (Unity's key menu: Clamped Auto, Free
/// Smooth, Linear, Constant, Broken).
#[derive(Serialize, Deserialize, Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Debug, PartialEq, Clone, Default)]
pub enum TangentMode {
    /// Smooth, flat at the ends and at peaks and dips; worked out from the
    /// neighbours whenever keys change.
    #[default]
    Auto,
    /// Smooth: one slope on both sides, set by hand.
    Free,
    /// Straight lines to the neighbouring keys.
    Linear,
    /// The value holds until the next key (a step).
    Constant,
    /// In and out slopes set by hand, independently.
    Broken,
}

impl TangentMode {
    pub const ALL: [TangentMode; 5] = [TangentMode::Auto, TangentMode::Free, TangentMode::Linear, TangentMode::Constant, TangentMode::Broken];

    fn is_auto(&self) -> bool {
        *self == TangentMode::Auto
    }

    pub fn parse(name: &str) -> Option<TangentMode> {
        let n = name.trim().to_ascii_lowercase();
        TangentMode::ALL.into_iter().find(|m| format!("{m:?}").to_ascii_lowercase() == n || (n == "clamped_auto" && *m == TangentMode::Auto))
    }
}

/// One key: `value` at `time` (seconds), arriving with slope `in_tangent`
/// and leaving with `out_tangent` (value units per second).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ClipKey {
    pub time: f32,
    pub value: f32,
    pub in_tangent: f32,
    pub out_tangent: f32,
    #[serde(skip_serializing_if = "TangentMode::is_auto")]
    pub mode: TangentMode,
}

impl ClipKey {
    pub fn new(time: f32, value: f32) -> Self {
        Self { time, value, ..default() }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One animated number: a field of a component on the animated object or
/// one of its children.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ClipTrack {
    /// The object, by names relative to the animated root ("" = the root
    /// itself, "Lid" a child, "Lid/Light" a grandchild), like Unity's paths.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// The component's type: its short name ("Transform", "PointLight") or
    /// full type path.
    pub component: String,
    /// The field: a reflect path in the component down to one number
    /// ("translation.y", "intensity"); a rotation's channels are its Euler
    /// angles in degrees ("rotation.y"), a colour's r / g / b / a ("color.r").
    pub field: String,
    /// The value jumps from key to key (bools, whole numbers, enums; set
    /// when the track is made for such a field).
    #[serde(skip_serializing_if = "is_false")]
    pub stepped: bool,
    pub keys: Vec<ClipKey>,
}

impl ClipTrack {
    pub fn new(path: &str, component: &str, field: &str, stepped: bool) -> Self {
        Self { path: path.trim().trim_matches('/').to_string(), component: component.trim().to_string(), field: field.trim().to_string(), stepped, keys: Vec::new() }
    }

    /// "Lid: PointLight.intensity" (the root's tracks without the path).
    pub fn label(&self) -> String {
        if self.path.is_empty() { format!("{}.{}", self.component, self.field) } else { format!("{}: {}.{}", self.path, self.component, self.field) }
    }

    /// Whether it animates this field of this object.
    pub fn is(&self, path: &str, component: &str, field: &str) -> bool {
        self.path == path.trim().trim_matches('/') && self.component.eq_ignore_ascii_case(component.trim()) && self.field == field.trim()
    }

    /// Its value at `t` seconds: a Hermite curve between keys (a step after
    /// a Constant key, or everywhere for a stepped track); the first key's
    /// value before it, the last one's after it. None without keys.
    pub fn sample(&self, t: f32) -> Option<f32> {
        self.sample_as(t, self.stepped)
    }

    /// [`Self::sample`], stepped or not (a bool / enum field is stepped
    /// whatever the track says).
    pub fn sample_as(&self, t: f32, stepped: bool) -> Option<f32> {
        let keys = &self.keys;
        let (first, last) = (keys.first()?, keys.last()?);
        if keys.len() == 1 || !(t > first.time) {
            return Some(first.value);
        }
        if t >= last.time {
            return Some(last.value);
        }
        let i = keys.partition_point(|k| k.time <= t).clamp(1, keys.len() - 1);
        let (a, b) = (&keys[i - 1], &keys[i]);
        if stepped || a.mode == TangentMode::Constant || b.mode == TangentMode::Constant {
            return Some(a.value);
        }
        Some(hermite(a, b, t))
    }

    /// The key at `time` (within `tolerance` seconds).
    pub fn key_at(&self, time: f32, tolerance: f32) -> Option<usize> {
        self.keys.iter().position(|k| (k.time - time).abs() <= tolerance)
    }

    /// Put the keys in time order and work out the tangents of Auto and
    /// Linear keys again.
    pub fn refresh(&mut self) {
        self.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        for i in 0..self.keys.len() {
            self.refresh_key(i);
        }
    }

    fn slope(a: &ClipKey, b: &ClipKey) -> Option<f32> {
        let dt = b.time - a.time;
        (dt.abs() > 1e-6).then(|| (b.value - a.value) / dt)
    }

    fn refresh_key(&mut self, i: usize) {
        let n = self.keys.len();
        let k = self.keys[i];
        let prev = (i > 0).then(|| Self::slope(&self.keys[i - 1], &k)).flatten();
        let next = self.keys.get(i + 1).and_then(|b| Self::slope(&k, b));
        let tangents: Option<(f32, f32)> = match k.mode {
            TangentMode::Auto => {
                // Clamped auto: the slope between the neighbours, flat at the
                // ends and where the curve turns (no overshoot).
                let t = if i == 0 || i + 1 >= n {
                    0.0
                } else {
                    let (a, b) = (self.keys[i - 1], self.keys[i + 1]);
                    let turns = (k.value - a.value) * (b.value - k.value) <= 0.0;
                    match Self::slope(&a, &b) {
                        Some(s) if !turns => s,
                        _ => 0.0,
                    }
                };
                Some((t, t))
            }
            TangentMode::Linear => Some((prev.or(next).unwrap_or(0.0), next.or(prev).unwrap_or(0.0))),
            TangentMode::Constant => Some((0.0, 0.0)),
            TangentMode::Free | TangentMode::Broken => None,
        };
        if let Some((tin, tout)) = tangents {
            let key = &mut self.keys[i];
            key.in_tangent = tin;
            key.out_tangent = tout;
        }
    }
}

/// The Hermite segment between keys `a` and `b` at `t` (Unity's curves).
fn hermite(a: &ClipKey, b: &ClipKey, t: f32) -> f32 {
    let dt = b.time - a.time;
    if dt <= 1e-6 {
        return b.value;
    }
    let s = (t - a.time) / dt;
    let (s2, s3) = (s * s, s * s * s);
    let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
    let h10 = s3 - 2.0 * s2 + s;
    let h01 = -2.0 * s3 + 3.0 * s2;
    let h11 = s3 - s2;
    h00 * a.value + h10 * dt * a.out_tangent + h01 * b.value + h11 * dt * b.in_tangent
}

/// An animation event (Unity's AnimationEvent on a clip): at `time` seconds
/// the object's script gets `fn on_anim_event(function, argument)`, once
/// per loop.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ClipEvent {
    pub time: f32,
    pub function: String,
    #[serde(skip_serializing_if = "is_none_arg")]
    pub argument: EventArgument,
}

fn is_none_arg(a: &EventArgument) -> bool {
    *a == EventArgument::None
}

/// A property clip (Unity's AnimationClip made in the Animation window):
/// tracks that animate fields of an object and its children, and events.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct PropertyClip {
    pub name: String,
    /// Seconds.
    pub length: f32,
    /// Frames per second (Unity's Samples): keys snap to frames, the ruler
    /// counts them.
    pub frame_rate: f32,
    pub wrap_mode: WrapMode,
    pub tracks: Vec<ClipTrack>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<ClipEvent>,
}

impl Default for PropertyClip {
    fn default() -> Self {
        Self { name: String::new(), length: 1.0, frame_rate: 60.0, wrap_mode: WrapMode::Once, tracks: Vec::new(), events: Vec::new() }
    }
}

impl PropertyClip {
    pub fn new(name: &str, length: f32, frame_rate: f32) -> Self {
        Self { name: name.to_string(), length: length.max(1.0 / 60.0), frame_rate: frame_rate.clamp(1.0, 240.0), ..default() }
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::default().struct_names(false);
        ron::ser::to_string_pretty(self, config).unwrap_or_default()
    }

    /// Read a clip file; keys are put in order and Auto / Linear tangents
    /// worked out (a hand-written file only needs times and values).
    pub fn from_ron(text: &str) -> Result<Self, String> {
        let mut c = ron::from_str::<Self>(text).map_err(|e| e.to_string())?;
        c.refresh();
        Ok(c)
    }

    /// Keys in order and tangents worked out on every track; events in order.
    pub fn refresh(&mut self) {
        if !(self.frame_rate > 0.0) {
            self.frame_rate = 60.0;
        }
        if !(self.length > 0.0) {
            self.length = 1.0 / self.frame_rate;
        }
        for t in &mut self.tracks {
            t.refresh();
        }
        self.events.sort_by(|a, b| a.time.total_cmp(&b.time));
    }

    /// Seconds of one frame.
    pub fn frame_time(&self) -> f32 {
        1.0 / self.frame_rate.max(1.0)
    }

    /// `t` on the nearest frame.
    pub fn snap(&self, t: f32) -> f32 {
        let f = self.frame_rate.max(1.0);
        (t * f).round() / f
    }

    pub fn find_track(&self, path: &str, component: &str, field: &str) -> Option<usize> {
        self.tracks.iter().position(|t| t.is(path, component, field))
    }

    /// The track for this field (made when there is none); its index.
    pub fn add_track(&mut self, path: &str, component: &str, field: &str, stepped: bool) -> usize {
        if let Some(i) = self.find_track(path, component, field) {
            return i;
        }
        self.tracks.push(ClipTrack::new(path, component, field, stepped));
        self.tracks.len() - 1
    }

    /// Set the value at `time` (snapped to a frame): the key there changes,
    /// or a new Auto key is made. Returns the key's index.
    pub fn set_key(&mut self, track: usize, time: f32, value: f32) -> Option<usize> {
        let time = self.snap(time.max(0.0));
        let tolerance = self.frame_time() * 0.5;
        let t = self.tracks.get_mut(track)?;
        match t.key_at(time, tolerance) {
            Some(i) => t.keys[i].value = value,
            None => t.keys.push(ClipKey::new(time, value)),
        }
        t.refresh();
        t.key_at(time, tolerance)
    }

    pub fn remove_key(&mut self, track: usize, key: usize) -> bool {
        let Some(t) = self.tracks.get_mut(track) else { return false };
        if key >= t.keys.len() {
            return false;
        }
        t.keys.remove(key);
        t.refresh();
        true
    }

    /// Set a key's tangent mode (and its slopes, for Free / Broken).
    pub fn set_tangent(&mut self, track: usize, key: usize, mode: TangentMode, in_tangent: Option<f32>, out_tangent: Option<f32>) -> bool {
        let Some(k) = self.tracks.get_mut(track).and_then(|t| t.keys.get_mut(key)) else { return false };
        k.mode = mode;
        match mode {
            TangentMode::Free => {
                let s = in_tangent.or(out_tangent).unwrap_or(k.out_tangent);
                k.in_tangent = s;
                k.out_tangent = s;
            }
            TangentMode::Broken => {
                if let Some(v) = in_tangent {
                    k.in_tangent = v;
                }
                if let Some(v) = out_tangent {
                    k.out_tangent = v;
                }
            }
            TangentMode::Auto | TangentMode::Linear | TangentMode::Constant => {}
        }
        self.tracks[track].refresh();
        true
    }

    /// Move keys by `dt` seconds and `dv` value units (snapped to frames,
    /// never before 0). `keys`: (track, key) pairs. A key landing on
    /// another key of its track replaces it.
    pub fn move_keys(&mut self, keys: &[(usize, usize)], dt: f32, dv: f32) {
        let snap = |t: f32| self.snap(t);
        let mut moved: Vec<(usize, f32, ClipKey)> = Vec::new();
        for &(ti, ki) in keys {
            if let Some(k) = self.tracks.get(ti).and_then(|t| t.keys.get(ki)) {
                let mut k = *k;
                let old = k.time;
                k.time = snap((k.time + dt).max(0.0));
                k.value += dv;
                moved.push((ti, old, k));
            }
        }
        // Take the moved keys out (by their old times), then put them back.
        for (ti, old, _) in &moved {
            if let Some(t) = self.tracks.get_mut(*ti) {
                if let Some(i) = t.keys.iter().position(|k| k.time == *old) {
                    t.keys.remove(i);
                }
            }
        }
        let tolerance = self.frame_time() * 0.5;
        for (ti, _, k) in moved {
            if let Some(t) = self.tracks.get_mut(ti) {
                t.keys.retain(|o| (o.time - k.time).abs() > tolerance);
                t.keys.push(k);
            }
        }
        for t in &mut self.tracks {
            t.refresh();
        }
    }

    /// The last key's time over all tracks and events (0 without any).
    pub fn last_key_time(&self) -> f32 {
        let keys = self.tracks.iter().filter_map(|t| t.keys.last()).map(|k| k.time);
        keys.chain(self.events.iter().map(|e| e.time)).fold(0.0, f32::max)
    }

    pub fn add_event(&mut self, time: f32, function: &str, argument: EventArgument) -> usize {
        let time = self.snap(time.max(0.0));
        self.events.push(ClipEvent { time, function: function.to_string(), argument });
        self.events.sort_by(|a, b| a.time.total_cmp(&b.time));
        self.events.iter().rposition(|e| e.time == time && e.function == function).unwrap_or(0)
    }

    /// The events (indices) playback passes going from `from` to `to`
    /// seconds of play time (`from < time <= to`, once per loop for a
    /// repeating wrap mode; see `animator::events::events_passed`).
    pub fn events_between(&self, from: f32, to: f32, mode: WrapMode) -> Vec<usize> {
        if self.events.is_empty() || self.length <= 0.0 {
            return Vec::new();
        }
        let length = self.length;
        let as_state: Vec<StateEvent> =
            self.events.iter().map(|e| StateEvent { time: (e.time / length).clamp(0.0, 1.0), function: e.function.clone(), argument: EventArgument::None }).collect();
        let span = match mode {
            // Ping pong: each way is half a "loop" of the events' timeline.
            WrapMode::PingPong => return ping_pong_events(&as_state, from / length, to / length),
            _ => mode.repeats(),
        };
        events_passed(&as_state, from / length, to / length, span)
    }

    /// The events at time 0 (fired when the clip starts).
    pub fn events_at_start(&self) -> Vec<usize> {
        self.events.iter().enumerate().filter(|(_, e)| e.time <= 0.0).map(|(i, _)| i).collect()
    }
}

/// Events passed on a ping-pong clip between normalized play times: the
/// forward runs pass an event at `e`, the backward runs at `1 - e`.
fn ping_pong_events(events: &[StateEvent], from: f32, to: f32) -> Vec<usize> {
    if !from.is_finite() || !to.is_finite() || to <= from {
        return Vec::new();
    }
    let mut hits: Vec<(f32, usize)> = Vec::new();
    let first = (from / 2.0).floor() as i64 - 1;
    let last = (to / 2.0).floor() as i64;
    for k in first.max(last - 32)..=last {
        let base = k as f32 * 2.0;
        for (i, e) in events.iter().enumerate() {
            for t in [base + e.time, base + 2.0 - e.time] {
                if t > from && t <= to && !hits.iter().any(|(h, j)| *j == i && (*h - t).abs() < 1e-6) {
                    hits.push((t, i));
                }
            }
        }
    }
    hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, i)| i).collect()
}

/// A property clip file, loaded.
#[derive(Asset, TypePath, Clone, Debug, Default)]
pub struct PropertyClipAsset(pub PropertyClip);

#[derive(Default, TypePath)]
pub struct PropertyClipLoader;

impl AssetLoader for PropertyClipLoader {
    type Asset = PropertyClipAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), load_context: &mut LoadContext<'_>) -> Result<PropertyClipAsset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
        let c = PropertyClip::from_ron(text).map_err(|e| std::io::Error::other(format!("{}: {e}", load_context.path())))?;
        Ok(PropertyClipAsset(c))
    }

    fn extensions(&self) -> &[&str] {
        &[PROPERTY_CLIP_EXTENSION]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(keys: &[(f32, f32)]) -> ClipTrack {
        let mut t = ClipTrack::new("", "Transform", "translation.y", false);
        t.keys = keys.iter().map(|&(time, value)| ClipKey::new(time, value)).collect();
        t.refresh();
        t
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn auto_keys_are_smooth_and_flat_at_the_ends() {
        let t = track(&[(0.0, 0.0), (1.0, 1.0)]);
        // Flat ends: an ease in / out from 0 to 1.
        assert!(close(t.sample(0.5).unwrap(), 0.5));
        assert!(t.sample(0.25).unwrap() < 0.25, "eases in");
        assert_eq!(t.sample(-1.0), Some(0.0));
        assert_eq!(t.sample(5.0), Some(1.0));
        // A middle key on a rising line gets the line's slope; a peak stays flat.
        let rising = track(&[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)]);
        assert!(close(rising.keys[1].in_tangent, 1.0) && close(rising.keys[1].out_tangent, 1.0));
        let peak = track(&[(0.0, 0.0), (1.0, 1.0), (2.0, 0.0)]);
        assert_eq!(peak.keys[1].out_tangent, 0.0);
        assert!(peak.sample(1.0).unwrap() <= 1.0 && peak.sample(0.9).unwrap() <= 1.0, "no overshoot at a peak");
        assert_eq!(ClipTrack::default().sample(0.3), None);
    }

    #[test]
    fn tangent_modes_shape_the_curve() {
        let mut t = track(&[(0.0, 0.0), (1.0, 2.0)]);
        // Linear: a straight line.
        t.keys[0].mode = TangentMode::Linear;
        t.keys[1].mode = TangentMode::Linear;
        t.refresh();
        assert!(close(t.sample(0.25).unwrap(), 0.5));
        // Constant: holds the first key's value until the next key.
        t.keys[0].mode = TangentMode::Constant;
        t.refresh();
        assert_eq!(t.sample(0.99), Some(0.0));
        assert_eq!(t.sample(1.0), Some(2.0));
        // Free and Broken keep the slopes set by hand.
        let mut c = PropertyClip::new("c", 1.0, 60.0);
        c.tracks.push(track(&[(0.0, 0.0), (1.0, 0.0)]));
        assert!(c.set_tangent(0, 0, TangentMode::Free, Some(3.0), None));
        assert_eq!((c.tracks[0].keys[0].in_tangent, c.tracks[0].keys[0].out_tangent), (3.0, 3.0));
        assert!(c.tracks[0].sample(0.2).unwrap() > 0.0, "leaves upwards");
        assert!(c.set_tangent(0, 1, TangentMode::Broken, Some(-1.0), Some(4.0)));
        assert_eq!((c.tracks[0].keys[1].in_tangent, c.tracks[0].keys[1].out_tangent), (-1.0, 4.0));
        // An Auto key next to them is worked out again, the hand-set ones are kept.
        c.set_key(0, 0.5, 1.0);
        assert_eq!(c.tracks[0].keys[0].out_tangent, 3.0);
        assert_eq!(c.tracks[0].keys[2].in_tangent, -1.0);
    }

    #[test]
    fn stepped_tracks_jump() {
        let mut t = track(&[(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]);
        t.stepped = true;
        assert_eq!(t.sample(0.49), Some(0.0));
        assert_eq!(t.sample(0.5), Some(1.0));
        assert_eq!(t.sample(0.99), Some(1.0));
        assert_eq!(t.sample(1.2), Some(0.0));
    }

    #[test]
    fn wrap_modes() {
        assert_eq!(wrap_time(WrapMode::Once, 2.5, 2.0), 2.0);
        assert_eq!(wrap_time(WrapMode::ClampForever, -1.0, 2.0), 0.0);
        assert!(close(wrap_time(WrapMode::Loop, 2.5, 2.0), 0.5));
        assert!(close(wrap_time(WrapMode::PingPong, 2.5, 2.0), 1.5));
        assert!(close(wrap_time(WrapMode::PingPong, 4.5, 2.0), 0.5));
        assert_eq!(wrap_time(WrapMode::Loop, 1.0, 0.0), 0.0);
        assert_eq!(WrapMode::parse("ping_pong"), Some(WrapMode::PingPong));
        assert_eq!(WrapMode::parse("ClampForever"), Some(WrapMode::ClampForever));
        assert_eq!(TangentMode::parse("broken"), Some(TangentMode::Broken));
    }

    #[test]
    fn keys_snap_to_frames_and_replace_each_other() {
        let mut c = PropertyClip::new("door", 1.0, 30.0);
        let tr = c.add_track("", "Transform", "rotation.y", false);
        assert_eq!(c.add_track("", "transform", "rotation.y", false), tr, "the same track again");
        c.set_key(tr, 0.0, 0.0);
        let k = c.set_key(tr, 0.51, 90.0).unwrap();
        assert!(close(c.tracks[tr].keys[k].time, 15.0 / 30.0), "snapped to frame 15");
        // The same frame again changes that key.
        c.set_key(tr, 0.5, 80.0);
        assert_eq!(c.tracks[tr].keys.len(), 2);
        assert_eq!(c.tracks[tr].keys[1].value, 80.0);
        // Moving a key onto another one replaces it.
        c.move_keys(&[(tr, 1)], -0.5, 0.0);
        assert_eq!(c.tracks[tr].keys.len(), 1);
        assert_eq!(c.tracks[tr].keys[0].value, 80.0);
        assert!(c.remove_key(tr, 0) && c.tracks[tr].keys.is_empty());
    }

    #[test]
    fn ron_round_trip() {
        let mut c = PropertyClip::new("door_open", 1.0, 30.0);
        c.wrap_mode = WrapMode::ClampForever;
        let r = c.add_track("", "Transform", "rotation.y", false);
        c.set_key(r, 0.0, 0.0);
        c.set_key(r, 1.0, 90.0);
        c.set_tangent(r, 1, TangentMode::Broken, Some(1.5), Some(-2.0));
        let l = c.add_track("Lamp", "PointLight", "intensity", false);
        c.set_key(l, 0.5, 1000.0);
        let b = c.add_track("Lamp", "Visibility", "", true);
        c.set_key(b, 0.0, 1.0);
        c.add_event(0.5, "Creak", EventArgument::Float(0.5));
        let text = c.to_ron();
        assert!(text.contains("Broken") && text.contains("ClampForever") && text.contains("Creak"), "{text}");
        assert!(!text.contains("mode: Auto"), "auto modes are left out: {text}");
        assert_eq!(PropertyClip::from_ron(&text).unwrap(), c);
        // A hand-written file: times and values only, keys in any order.
        let plain = PropertyClip::from_ron(
            r#"(name: "pulse", length: 2.0, tracks: [(component: "PointLight", field: "intensity", keys: [(time: 2.0, value: 0.0), (time: 0.0, value: 0.0), (time: 1.0, value: 5.0)])])"#,
        )
        .unwrap();
        assert_eq!(plain.frame_rate, 60.0);
        assert_eq!(plain.tracks[0].keys.iter().map(|k| k.time).collect::<Vec<_>>(), vec![0.0, 1.0, 2.0]);
        assert_eq!(plain.tracks[0].sample(1.0), Some(5.0));
        assert!(PropertyClip::from_ron("(length: \"x\")").is_err());
        assert!(is_property_clip("animations/Door_Open.ANIM.RON") && !is_property_clip("models/run.anim.glb"));
    }

    #[test]
    fn events_fire_once_per_loop() {
        let mut c = PropertyClip::new("c", 2.0, 30.0);
        c.add_event(1.0, "Half", EventArgument::None);
        c.add_event(0.0, "Start", EventArgument::None);
        assert_eq!(c.events[0].function, "Start", "events in time order");
        assert_eq!(c.events_at_start(), vec![0]);
        // Loop: once per pass of 1.0 s, across the wrap too.
        assert_eq!(c.events_between(0.0, 0.9, WrapMode::Loop), Vec::<usize>::new());
        assert_eq!(c.events_between(0.9, 1.1, WrapMode::Loop), vec![1]);
        assert_eq!(c.events_between(1.1, 1.5, WrapMode::Loop), Vec::<usize>::new());
        assert_eq!(c.events_between(1.9, 3.1, WrapMode::Loop), vec![0, 1]);
        // Once: never again after the end.
        assert_eq!(c.events_between(0.5, 5.0, WrapMode::Once), vec![1]);
        assert!(c.events_between(5.0, 9.0, WrapMode::Once).is_empty());
        // Ping pong: Half on the way there (1.0) and back (3.0).
        assert_eq!(c.events_between(0.5, 3.5, WrapMode::PingPong), vec![1, 1]);
    }
}
