//! Per-system timings for the Profiler.
//!
//! With Bevy's `trace` feature every system run happens inside a `system`
//! tracing span carrying the system's name. [`SystemTimingLayer`] (installed
//! with the Console's log layer, see `log_capture::capture_layer`) times those
//! spans while timing is switched on; [`collect_system_times`] turns the totals
//! into smoothed per-frame numbers once a frame.
//!
//! Timing is off unless the Profiler tab is open or the `editor.profiler` API
//! asked for it in the last seconds, so it costs nothing the rest of the time.
//! While it is on, an unfocused editor also runs at full speed
//! ([`full_speed_while_profiling`]): its ~20 FPS background cap would
//! otherwise be what the numbers measure.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use bevy::log::tracing::{self, Subscriber, span};
use bevy::log::tracing_subscriber::layer::Context;
use bevy::log::tracing_subscriber::registry::LookupSpan;
use bevy::log::tracing_subscriber::Layer;
use bevy::prelude::*;

static ENABLED: AtomicBool = AtomicBool::new(false);
/// A `system` span was ever created (Bevy was built with `trace`).
static AVAILABLE: AtomicBool = AtomicBool::new(false);

struct SystemStat {
    name: String,
    nanos: AtomicU64,
    runs: AtomicU64,
}

fn stats() -> &'static Mutex<Vec<Arc<SystemStat>>> {
    static STATS: OnceLock<Mutex<Vec<Arc<SystemStat>>>> = OnceLock::new();
    STATS.get_or_init(Default::default)
}

/// Stored in the span's extensions.
struct Timed(Arc<SystemStat>);

thread_local! {
    static STARTS: RefCell<Vec<(span::Id, Instant)>> = const { RefCell::new(Vec::new()) };
}

struct NameVisitor<'a>(&'a mut String);

impl tracing::field::Visit for NameVisitor<'_> {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "name" {
            self.0.push_str(value);
        }
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "name" && self.0.is_empty() {
            use std::fmt::Write;
            let _ = write!(self.0, "{value:?}");
        }
    }
}

pub struct SystemTimingLayer;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for SystemTimingLayer {
    fn on_new_span(&self, attrs: &span::Attributes<'_>, id: &span::Id, ctx: Context<'_, S>) {
        if attrs.metadata().name() != "system" {
            return;
        }
        let mut name = String::new();
        attrs.record(&mut NameVisitor(&mut name));
        let stat = Arc::new(SystemStat { name, nanos: AtomicU64::new(0), runs: AtomicU64::new(0) });
        stats().lock().unwrap_or_else(|e| e.into_inner()).push(stat.clone());
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().insert(Timed(stat));
        }
        AVAILABLE.store(true, Ordering::Relaxed);
    }

    fn on_enter(&self, id: &span::Id, ctx: Context<'_, S>) {
        if !ENABLED.load(Ordering::Relaxed) {
            return;
        }
        if ctx.span(id).is_some_and(|s| s.extensions().get::<Timed>().is_some()) {
            STARTS.with(|s| s.borrow_mut().push((id.clone(), Instant::now())));
        }
    }

    fn on_exit(&self, id: &span::Id, ctx: Context<'_, S>) {
        let start = STARTS.with(|s| {
            let mut s = s.borrow_mut();
            let i = s.iter().rposition(|(sid, _)| sid == id)?;
            Some(s.remove(i).1)
        });
        let Some(start) = start else { return };
        if let Some(span) = ctx.span(id)
            && let Some(t) = span.extensions().get::<Timed>()
        {
            t.0.nanos.fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
            t.0.runs.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[derive(Clone, Debug)]
pub struct SystemRow {
    /// Full system name, e.g. `bevy_transform::systems::propagate_parent_transforms`.
    pub name: String,
    /// Smoothed milliseconds per frame (all runs of the system in that frame).
    pub avg_ms: f32,
    /// Highest per-frame time in the last second.
    pub peak_ms: f32,
    /// Runs in the last frame.
    pub runs: u32,
    /// The system runs a whole schedule; its time includes the systems it runs.
    pub runs_others: bool,
}

/// Systems that run other systems (a schedule, the render world, the fixed
/// timestep loop): their time includes the systems they run.
pub fn runs_other_systems(name: &str) -> bool {
    const RUNNERS: &[&str] = &["renderer::render_system", "camera_driver", "run_egui_context_pass_loop_system"];
    let base = name.split('<').next().unwrap_or(name);
    RUNNERS.iter().any(|r| base.ends_with(r)) || (base.contains("::run_") && base.contains("schedule"))
}

struct Acc {
    row: SystemRow,
    frame_ns: u64,
    frame_runs: u32,
    peak_ms: f32,
}

#[derive(Resource, Default)]
pub struct SystemTimes {
    rows: HashMap<String, Acc>,
    enabled_until: f64,
    peak_reset: f64,
}

impl SystemTimes {
    /// Keep timing on for `seconds` more.
    pub fn keep_alive(&mut self, now: f64, seconds: f64) {
        self.enabled_until = self.enabled_until.max(now + seconds);
    }

    /// The `n` most expensive systems; systems that run other systems come last.
    pub fn top(&self, n: usize) -> Vec<SystemRow> {
        let mut rows: Vec<SystemRow> = self.rows.values().map(|a| &a.row).filter(|r| r.avg_ms > 0.0005).cloned().collect();
        rows.sort_by(|a, b| a.runs_others.cmp(&b.runs_others).then(b.avg_ms.total_cmp(&a.avg_ms)));
        let (mut work, runners): (Vec<SystemRow>, Vec<SystemRow>) = rows.into_iter().partition(|r| !r.runs_others);
        work.truncate(n);
        work.extend(runners.into_iter().take(8));
        work
    }

    pub fn is_on(&self) -> bool {
        ENABLED.load(Ordering::Relaxed)
    }

    /// Whether Bevy emits system spans at all (it needs its `trace` feature).
    pub fn available() -> bool {
        AVAILABLE.load(Ordering::Relaxed)
    }
}

/// Keep timing on for a while (Profiler tab each frame, API calls).
pub fn keep_alive(world: &mut World, seconds: f64) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    world.get_resource_or_insert_with(SystemTimes::default).keep_alive(now, seconds);
}

/// Last: while timing is on, the unfocused window updates as fast as the
/// focused one; the background mode comes back when timing stops.
pub fn full_speed_while_profiling(
    settings: Option<ResMut<bevy::winit::WinitSettings>>,
    mut background: Local<Option<bevy::winit::UpdateMode>>,
) {
    let Some(mut settings) = settings else { return };
    let on = ENABLED.load(Ordering::Relaxed);
    if on && background.is_none() {
        *background = Some(settings.unfocused_mode);
        settings.unfocused_mode = settings.focused_mode;
    } else if !on && let Some(mode) = background.take() {
        settings.unfocused_mode = mode;
    }
}

/// Last: turn the totals of this frame into smoothed per-frame numbers.
pub fn collect_system_times(time: Res<Time<Real>>, mut times: ResMut<SystemTimes>) {
    let now = time.elapsed_secs_f64();
    let on = now < times.enabled_until;
    let was_on = ENABLED.swap(on, Ordering::Relaxed);
    if !on {
        if was_on {
            times.rows.clear();
        }
        return;
    }
    // Totals per name (the same fn can run in several schedules); no
    // allocation once every system has a row.
    let times = &mut *times;
    for acc in times.rows.values_mut() {
        acc.frame_ns = 0;
        acc.frame_runs = 0;
    }
    {
        let all = stats().lock().unwrap_or_else(|e| e.into_inner());
        for s in all.iter() {
            let nanos = s.nanos.swap(0, Ordering::Relaxed);
            let runs = s.runs.swap(0, Ordering::Relaxed);
            if runs == 0 {
                continue;
            }
            let acc = match times.rows.get_mut(s.name.as_str()) {
                Some(acc) => acc,
                None => times.rows.entry(s.name.clone()).or_insert_with(|| Acc {
                    row: SystemRow {
                        name: s.name.clone(),
                        avg_ms: nanos as f32 / 1.0e6,
                        peak_ms: 0.0,
                        runs: 0,
                        runs_others: runs_other_systems(&s.name),
                    },
                    frame_ns: 0,
                    frame_runs: 0,
                    peak_ms: 0.0,
                }),
            };
            acc.frame_ns += nanos;
            acc.frame_runs += runs as u32;
        }
    }
    if !was_on {
        // The first frame after switching on has partial numbers.
        return;
    }
    let reset_peaks = now - times.peak_reset > 1.0;
    if reset_peaks {
        times.peak_reset = now;
    }
    for acc in times.rows.values_mut() {
        let ms = acc.frame_ns as f32 / 1.0e6;
        if reset_peaks {
            acc.peak_ms = 0.0;
        }
        acc.peak_ms = acc.peak_ms.max(ms);
        acc.row.avg_ms = acc.row.avg_ms * 0.9 + ms * 0.1;
        acc.row.peak_ms = acc.peak_ms;
        acc.row.runs = acc.frame_runs;
    }
}

#[cfg(test)]
mod tests {
    use super::runs_other_systems;

    #[test]
    fn schedule_runners() {
        assert!(runs_other_systems("bevy_render::run_render_schedule"));
        assert!(runs_other_systems("bevy_time::fixed::run_fixed_main_schedule"));
        assert!(runs_other_systems("avian3d::schedule::run_physics_schedule"));
        assert!(runs_other_systems("bevy_core_pipeline::schedule::camera_driver"));
        assert!(!runs_other_systems("bevy_transform::systems::propagate_parent_transforms"));
        assert!(!runs_other_systems("bevy_render::render_asset::prepare_assets<bevy_mesh::Mesh>"));
    }
}
