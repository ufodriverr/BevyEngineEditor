//! Keep the editor running when a shader no longer fits its pipeline.
//!
//! Bevy quits the app on any wgpu validation error. Editing a shader while the
//! editor runs can cause one for a frame: when a file changes, Bevy rebuilds the
//! pipelines that use it right away, before the material has followed the new
//! source (a vertex stage removed, an entry point renamed), and creating that
//! stale pipeline fails validation. The material is re-specialized the same
//! frame, so the failed pipeline is never used: those errors are logged and
//! ignored. Every other render error still quits, like Bevy's default handler
//! (ignoring them can repeat every frame and flash the screen).

use bevy::prelude::*;
use bevy::render::error_handler::{ErrorType, RenderError, RenderErrorHandler, RenderErrorPolicy};

/// The editor's [`RenderErrorHandler`].
pub fn handler() -> RenderErrorHandler {
    RenderErrorHandler(|error, main_world, _render_world| {
        if is_stale_pipeline(error) {
            let first = error.description.lines().map(str::trim).filter(|l| !l.is_empty()).take(4).collect::<Vec<_>>().join(" | ");
            warn!("A shader did not fit a pipeline being rebuilt (ignored, the next one follows the file): {first}");
            return RenderErrorPolicy::Ignore;
        }
        error!("Quitting the application due to {:?} RenderError", error.ty);
        main_world.write_message(AppExit::error());
        RenderErrorPolicy::StopRendering
    })
}

/// A validation error from creating a render pipeline (not from drawing).
fn is_stale_pipeline(error: &RenderError) -> bool {
    matches!(error.ty, ErrorType::Validation) && error.description.contains("create_render_pipeline")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(ty: ErrorType, description: &str) -> RenderError {
        RenderError { ty, description: description.into(), source: None }
    }

    #[test]
    fn only_pipeline_creation_is_ignored() {
        let stale = "Validation Error\n\nCaused by:\n  In Device::create_render_pipeline, label = 'opaque_mesh_pipeline'\n    Unable to find entry point 'vertex'";
        assert!(is_stale_pipeline(&err(ErrorType::Validation, stale)));
        assert!(!is_stale_pipeline(&err(ErrorType::Validation, "In a set_pipeline command: RenderPipeline is invalid")));
        assert!(!is_stale_pipeline(&err(ErrorType::OutOfMemory, stale)));
    }
}
