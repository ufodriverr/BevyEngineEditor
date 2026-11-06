//! Captures `tracing` log messages into a ring buffer shown in the Console panel
//! and returned by the `editor.logs` remote method.
//!
//! Hook it up through Bevy's `LogPlugin`:
//! ```ignore
//! DefaultPlugins.set(LogPlugin { custom_layer: editor::log_capture::capture_layer, ..default() })
//! ```

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use bevy::app::App;
use bevy::log::tracing::{self, Subscriber};
use bevy::log::tracing_subscriber::{self, Layer};
use bevy::log::BoxedLayer;

pub const MAX_LOG_ENTRIES: usize = 5000;

#[derive(Clone, Debug)]
pub struct LogEntry {
    /// Monotonic sequence number (for "give me everything since N").
    pub seq: u64,
    pub level: tracing::Level,
    pub target: String,
    pub message: String,
    /// Seconds since the editor started.
    pub time: f64,
}

pub struct LogBuffer {
    pub entries: VecDeque<LogEntry>,
    pub next_seq: u64,
    /// Bumped on every change (push or clear), for cheap "did anything change" checks.
    pub version: u64,
    start: std::time::Instant,
}

static BUFFER: OnceLock<Mutex<LogBuffer>> = OnceLock::new();

pub fn buffer() -> &'static Mutex<LogBuffer> {
    BUFFER.get_or_init(|| {
        Mutex::new(LogBuffer { entries: VecDeque::new(), next_seq: 0, version: 0, start: std::time::Instant::now() })
    })
}

/// Push a message from editor code (e.g. script `print`) without going through tracing.
pub fn push(level: tracing::Level, target: &str, message: String) {
    let mut b = buffer().lock().unwrap_or_else(|e| e.into_inner());
    let seq = b.next_seq;
    b.next_seq += 1;
    b.version += 1;
    let time = b.start.elapsed().as_secs_f64();
    b.entries.push_back(LogEntry { seq, level, target: target.to_string(), message, time });
    while b.entries.len() > MAX_LOG_ENTRIES {
        b.entries.pop_front();
    }
}

pub fn clear() {
    let mut b = buffer().lock().unwrap_or_else(|e| e.into_inner());
    b.entries.clear();
    b.version += 1;
}

pub fn version() -> u64 {
    buffer().lock().unwrap_or_else(|e| e.into_inner()).version
}

/// Snapshot of entries with `seq >= since`.
pub fn entries_since(since: u64) -> Vec<LogEntry> {
    let b = buffer().lock().unwrap_or_else(|e| e.into_inner());
    b.entries.iter().filter(|e| e.seq >= since).cloned().collect()
}

struct CaptureLayer;

struct MessageVisitor<'a>(&'a mut String);

impl tracing::field::Visit for MessageVisitor<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write;
        if field.name() == "message" {
            let _ = write!(self.0, "{value:?}");
        } else {
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.0.push_str(value);
        } else {
            self.0.push_str(&format!(" {}={value}", field.name()));
        }
    }
}

impl<S: Subscriber> Layer<S> for CaptureLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: tracing_subscriber::layer::Context<'_, S>) {
        let meta = event.metadata();
        let mut message = String::new();
        event.record(&mut MessageVisitor(&mut message));
        push(*meta.level(), meta.target(), message);
    }
}

/// Use as `LogPlugin::custom_layer`: the Console's log capture plus the
/// Profiler's per-system timing (see `system_profiler`).
pub fn capture_layer(_app: &mut App) -> Option<BoxedLayer> {
    Some(Box::new(CaptureLayer.and_then(crate::system_profiler::SystemTimingLayer)))
}
