//! Keep the editor running when a shader or material breaks a frame.
//!
//! Bevy quits the app on any wgpu error. In an editor, shaders and materials
//! change while it runs, and some changes break a frame or two:
//!
//! - when a shader file changes, Bevy rebuilds the pipelines that use it right
//!   away, before the material has followed the new source (a vertex stage
//!   removed, an entry point renamed), and creating that stale pipeline fails;
//! - when an object switches material type (a custom shader that stops
//!   compiling falls back to the error material), the shadow / prepass phase
//!   can draw it once with the old bind group, and wgpu rejects that frame.
//!
//! Validation errors are therefore logged (at most once a second) and the
//! frame is skipped. If they come every frame for 3 s, drawing pauses for 2 s
//! and then tries again, so a persistent fault can't make the screen flicker.
//! Out-of-memory and internal errors still quit, like Bevy's default handler.

use std::collections::VecDeque;

use bevy::prelude::*;
use bevy::render::error_handler::{ErrorType, RenderError, RenderErrorHandler, RenderErrorPolicy};

/// Errors per window that count as "every frame" (3 s at ~30+ fps).
const BURST: usize = 90;
const WINDOW_SECS: f64 = 3.0;
const PAUSE_SECS: f64 = 2.0;

/// Recent render errors (main world), for rate-limited logging and the pause.
#[derive(Resource, Default)]
pub struct RenderErrorStats {
    recent: VecDeque<f64>,
    paused_until: f64,
    last_warn: f64,
    /// Frames skipped because of a validation error, since start.
    pub skipped: u64,
}

#[derive(Debug, PartialEq)]
enum Decision {
    /// Skip this frame; log it when `warn`.
    Skip { warn: bool },
    /// Errors keep coming: stop drawing for a moment.
    Pause { started: bool },
    Quit,
}

fn decide(ty: &ErrorType, stats: &mut RenderErrorStats, now: f64) -> Decision {
    if !matches!(ty, ErrorType::Validation) {
        return Decision::Quit;
    }
    if now < stats.paused_until {
        return Decision::Pause { started: false };
    }
    while stats.recent.front().is_some_and(|t| now - t > WINDOW_SECS) {
        stats.recent.pop_front();
    }
    stats.recent.push_back(now);
    stats.skipped += 1;
    if stats.recent.len() >= BURST {
        stats.recent.clear();
        stats.paused_until = now + PAUSE_SECS;
        return Decision::Pause { started: true };
    }
    let warn = now - stats.last_warn >= 1.0 || stats.skipped == 1;
    if warn {
        stats.last_warn = now;
    }
    Decision::Skip { warn }
}

/// The first lines of a wgpu error that say what failed.
fn summary(error: &RenderError) -> String {
    error.description.lines().map(str::trim).filter(|l| !l.is_empty()).take(5).collect::<Vec<_>>().join(" | ")
}

/// The editor's [`RenderErrorHandler`].
pub fn handler() -> RenderErrorHandler {
    RenderErrorHandler(|error, main_world, _render_world| {
        let now = main_world.get_resource::<Time<Real>>().map_or(0.0, |t| t.elapsed_secs_f64());
        let mut stats = main_world.get_resource_or_insert_with(RenderErrorStats::default);
        match decide(&error.ty, &mut stats, now) {
            Decision::Skip { warn } => {
                if warn {
                    let skipped = stats.skipped;
                    warn!(
                        "A frame was skipped: a shader or material didn't fit its pipeline for a moment \
                         ({skipped} so far; usually right after a shader edit): {}",
                        summary(error)
                    );
                }
                RenderErrorPolicy::Ignore
            }
            Decision::Pause { started } => {
                if started {
                    error!(
                        "Rendering failed every frame for {WINDOW_SECS} s; drawing pauses for {PAUSE_SECS} s, then tries \
                         again. Fix the shader or material named here: {}",
                        summary(error)
                    );
                }
                RenderErrorPolicy::StopRendering
            }
            Decision::Quit => {
                error!("Quitting the application due to {:?} RenderError", error.ty);
                main_world.insert_resource(crate::playmode::EditorExiting);
                main_world.write_message(AppExit::error());
                RenderErrorPolicy::StopRendering
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_errors_skip_frames_and_pause_when_they_never_stop() {
        let mut s = RenderErrorStats::default();
        assert_eq!(decide(&ErrorType::Validation, &mut s, 1.0), Decision::Skip { warn: true });
        assert_eq!(decide(&ErrorType::Validation, &mut s, 1.1), Decision::Skip { warn: false }, "rate-limited");
        assert_eq!(decide(&ErrorType::Validation, &mut s, 2.2), Decision::Skip { warn: true });
        // Every frame for 3 s: pause, stay paused, then try again.
        let mut paused = None;
        for i in 0..200 {
            let t = 10.0 + i as f64 / 60.0;
            if let Decision::Pause { started: true } = decide(&ErrorType::Validation, &mut s, t) {
                paused = Some(t);
                break;
            }
        }
        let at = paused.expect("a burst pauses drawing");
        assert_eq!(decide(&ErrorType::Validation, &mut s, at + 1.0), Decision::Pause { started: false });
        assert!(matches!(decide(&ErrorType::Validation, &mut s, at + PAUSE_SECS + 0.1), Decision::Skip { .. }), "then tries again");
        assert_eq!(decide(&ErrorType::OutOfMemory, &mut s, 50.0), Decision::Quit);
        assert_eq!(decide(&ErrorType::Internal, &mut s, 50.0), Decision::Quit);
    }
}
