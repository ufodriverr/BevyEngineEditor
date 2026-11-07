//! Frame profiler: per-phase CPU timings of Bevy's main schedule, frame times,
//! editor UI cost and world statistics. Shown in the Profiler tab.
//!
//! How it works: a tiny marker schedule is inserted after every schedule in
//! [`MainScheduleOrder`] (plus one before the first). Each marker records an
//! `Instant`, so the time between two markers is the time spent in that phase
//! (First, PreUpdate, Update, PostUpdate…). The time between the end of one
//! frame and the start of the next is "waiting": rendering/present back
//! pressure, vsync and window events.

use std::collections::VecDeque;
use std::time::Instant;

use bevy::app::MainScheduleOrder;
use bevy::ecs::schedule::{InternedScheduleLabel, ScheduleLabel};
use bevy::prelude::*;

/// Number of frames kept for graphs.
pub const HISTORY: usize = 300;

#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct ProfilerMark(usize);

/// One measured phase of the frame.
#[derive(Clone, Debug)]
pub struct Phase {
    pub name: String,
    /// Smoothed duration in milliseconds.
    pub avg_ms: f32,
    /// Peak over the last second, in milliseconds.
    pub peak_ms: f32,
    peak_acc: f32,
}

#[derive(Resource)]
pub struct FrameProfiler {
    /// Mark timestamps of the current frame (index 0 = frame start).
    marks: Vec<Option<Instant>>,
    last_frame_end: Option<Instant>,
    pub phases: Vec<Phase>,
    /// "Waiting" between frames (render / vsync / OS events).
    pub waiting: Phase,
    /// Total frame times in ms, newest last.
    pub frame_ms: VecDeque<f32>,
    /// Main-world CPU time per frame in ms (sum of the phases), newest last.
    pub cpu_ms: VecDeque<f32>,
    /// Time spent building the editor UI in the last frames (ms), newest last.
    pub editor_ui_ms: VecDeque<f32>,
    /// The editor UI's cost per part, smoothed (ms): each visible panel by
    /// name, the menu bar, status bar, dialogs, quick search, shortcuts,
    /// queued actions and the rest. A hidden panel costs nothing and fades
    /// out of the list.
    pub editor_ui_parts: Vec<(&'static str, f32)>,
    last_peak_reset: Option<Instant>,
    /// Pause recording (freeze the graphs).
    pub paused: bool,
}

impl FrameProfiler {
    fn new(names: Vec<String>) -> Self {
        let phase = |name: String| Phase { name, avg_ms: 0.0, peak_ms: 0.0, peak_acc: 0.0 };
        Self {
            marks: vec![None; names.len() + 1],
            last_frame_end: None,
            phases: names.into_iter().map(phase).collect(),
            waiting: phase("Waiting (render, vsync, OS)".into()),
            frame_ms: VecDeque::with_capacity(HISTORY),
            cpu_ms: VecDeque::with_capacity(HISTORY),
            editor_ui_ms: VecDeque::with_capacity(HISTORY),
            editor_ui_parts: Vec::new(),
            last_peak_reset: None,
            paused: false,
        }
    }

    /// One frame's editor UI time and its split (`parts`: name, ms).
    pub fn record_editor_ui(&mut self, ms: f32, parts: &[(&'static str, f32)]) {
        if self.paused {
            return;
        }
        push(&mut self.editor_ui_ms, ms);
        const KEEP: f32 = 0.9;
        for (_, avg) in &mut self.editor_ui_parts {
            *avg *= KEEP;
        }
        for (name, ms) in parts {
            match self.editor_ui_parts.iter_mut().find(|(n, _)| n == name) {
                Some((_, avg)) => *avg += (1.0 - KEEP) * ms,
                None => self.editor_ui_parts.push((name, *ms)),
            }
        }
        self.editor_ui_parts.retain(|(_, avg)| *avg > 0.0005);
        self.editor_ui_parts.sort_by(|a, b| b.1.total_cmp(&a.1));
    }

    fn mark(&mut self, index: usize) {
        let now = Instant::now();
        if index == 0 {
            self.finish_frame(now);
        }
        if let Some(slot) = self.marks.get_mut(index) {
            *slot = Some(now);
        }
    }

    /// Called at the start of a frame: turn the previous frame's marks into durations.
    fn finish_frame(&mut self, now: Instant) {
        let reset_peaks = self.last_peak_reset.is_none_or(|t| now.duration_since(t).as_secs_f32() > 1.0);
        if reset_peaks {
            self.last_peak_reset = Some(now);
        }
        let marks = std::mem::replace(&mut self.marks, vec![None; self.phases.len() + 1]);
        let (Some(start), Some(end)) = (marks[0], marks.last().copied().flatten()) else {
            return;
        };
        if self.paused {
            self.last_frame_end = Some(end);
            return;
        }
        let mut cpu = 0.0;
        for (i, phase) in self.phases.iter_mut().enumerate() {
            let ms = match (marks[i], marks[i + 1]) {
                (Some(a), Some(b)) => b.duration_since(a).as_secs_f32() * 1000.0,
                _ => 0.0,
            };
            cpu += ms;
            update_phase(phase, ms, reset_peaks);
        }
        let waiting = self.last_frame_end.map(|e| start.duration_since(e).as_secs_f32() * 1000.0).unwrap_or(0.0);
        update_phase(&mut self.waiting, waiting, reset_peaks);
        self.last_frame_end = Some(end);
        push(&mut self.cpu_ms, cpu);
        push(&mut self.frame_ms, cpu + waiting);
    }

    /// Average and worst frame time over the recorded history (ms).
    pub fn frame_stats(&self) -> (f32, f32, f32) {
        if self.frame_ms.is_empty() {
            return (0.0, 0.0, 0.0);
        }
        let n = self.frame_ms.len() as f32;
        let avg = self.frame_ms.iter().sum::<f32>() / n;
        let max = self.frame_ms.iter().copied().fold(0.0, f32::max);
        // "1% low": average of the worst 1% of frames.
        let mut sorted: Vec<f32> = self.frame_ms.iter().copied().collect();
        sorted.sort_by(|a, b| b.total_cmp(a));
        let k = (sorted.len() / 100).max(1);
        let worst = sorted[..k].iter().sum::<f32>() / k as f32;
        (avg, max, worst)
    }
}

fn update_phase(phase: &mut Phase, ms: f32, reset_peaks: bool) {
    phase.avg_ms = if phase.avg_ms == 0.0 { ms } else { phase.avg_ms * 0.95 + ms * 0.05 };
    if reset_peaks {
        phase.peak_ms = phase.peak_acc.max(ms);
        phase.peak_acc = 0.0;
    } else {
        phase.peak_acc = phase.peak_acc.max(ms);
    }
}

fn push(q: &mut VecDeque<f32>, v: f32) {
    if q.len() == HISTORY {
        q.pop_front();
    }
    q.push_back(v);
}

/// One render pass from Bevy's `RenderDiagnosticsPlugin` (smoothed, ms).
#[derive(Clone, Debug)]
pub struct RenderPassTiming {
    pub pass: String,
    pub cpu_ms: Option<f64>,
    pub gpu_ms: Option<f64>,
}

/// Render passes sorted by GPU time (falls back to CPU time when the GPU has
/// no timestamp queries). Paths look like `render/<pass>/elapsed_gpu`.
/// The game's lights that render shadow maps, and how many maps a frame
/// renders for them: a point light 6 (a cube), a spot light 1, a directional
/// light one per cascade (per camera). Often the biggest render cost of a lit
/// scene; the Profiler tab and `editor.profiler` show it.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct ShadowCasters {
    pub point: usize,
    pub spot: usize,
    pub directional: usize,
    /// Shadow maps per frame (directional cascades counted once).
    pub maps: usize,
}

pub fn shadow_casters(world: &mut World) -> ShadowCasters {
    use editor_runtime::EditorOnly;
    let visible = |v: Option<&InheritedVisibility>| v.is_none_or(|v| v.get());
    let mut s = ShadowCasters::default();
    let mut q = world.query_filtered::<(&PointLight, Option<&InheritedVisibility>), Without<EditorOnly>>();
    s.point = q.iter(world).filter(|(l, v)| l.shadow_maps_enabled && visible(*v)).count();
    let mut q = world.query_filtered::<(&SpotLight, Option<&InheritedVisibility>), Without<EditorOnly>>();
    s.spot = q.iter(world).filter(|(l, v)| l.shadow_maps_enabled && visible(*v)).count();
    let mut cascades = 0;
    let mut q = world.query_filtered::<
        (&DirectionalLight, Option<&bevy::light::CascadeShadowConfig>, Option<&InheritedVisibility>),
        Without<EditorOnly>,
    >();
    for (_, c, _) in q.iter(world).filter(|(l, _, v)| l.shadow_maps_enabled && visible(*v)) {
        s.directional += 1;
        cascades += c.map_or(1, |c| c.bounds.len().max(1));
    }
    s.maps = s.point * 6 + s.spot + cascades;
    s
}

pub fn render_pass_timings(world: &World) -> Vec<RenderPassTiming> {
    let Some(store) = world.get_resource::<bevy::diagnostic::DiagnosticsStore>() else { return Vec::new() };
    let mut map: std::collections::BTreeMap<String, RenderPassTiming> = std::collections::BTreeMap::new();
    for d in store.iter() {
        let path = d.path().as_str();
        let Some(rest) = path.strip_prefix("render/") else { continue };
        let (pass, field) = match rest.rsplit_once('/') {
            Some(x) => x,
            None => continue,
        };
        let value = d.smoothed();
        let entry = map
            .entry(pass.to_string())
            .or_insert_with(|| RenderPassTiming { pass: pass.to_string(), cpu_ms: None, gpu_ms: None });
        match field {
            "elapsed_cpu" => entry.cpu_ms = value,
            "elapsed_gpu" => entry.gpu_ms = value,
            _ => {}
        }
    }
    let mut out: Vec<RenderPassTiming> = map.into_values().filter(|t| t.cpu_ms.is_some() || t.gpu_ms.is_some()).collect();
    out.sort_by(|a, b| {
        let key = |t: &RenderPassTiming| t.gpu_ms.or(t.cpu_ms).unwrap_or(0.0);
        key(b).total_cmp(&key(a))
    });
    out
}

/// Insert the marker schedules. Call from `Plugin::finish`, after every other
/// plugin had the chance to add its own schedules to the main order.
pub fn install(app: &mut App) {
    let labels: Vec<InternedScheduleLabel> = app.world().resource::<MainScheduleOrder>().labels.clone();
    let names: Vec<String> = labels.iter().map(|l| format!("{l:?}")).collect();
    let mut order = Vec::with_capacity(labels.len() * 2 + 1);
    order.push(ProfilerMark(0).intern());
    for (i, label) in labels.iter().enumerate() {
        order.push(*label);
        order.push(ProfilerMark(i + 1).intern());
    }
    for i in 0..=labels.len() {
        app.add_systems(ProfilerMark(i), move |mut p: ResMut<FrameProfiler>| p.mark(i));
    }
    app.world_mut().resource_mut::<MainScheduleOrder>().labels = order;
    app.insert_resource(FrameProfiler::new(names));
}
