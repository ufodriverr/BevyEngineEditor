//! The game asks for its screen: [`FullscreenRequest`] (Unity's
//! `Screen.fullScreen = ..`). One explicit request both runtimes honour:
//! the built game (the `player` crate) switches its window, the editor
//! maximizes the Game view (the game's screen there; Stop restores the
//! layout). The Rhai `set_fullscreen(on)` sends it too.
//!
//! ```ignore
//! fn toggle_fullscreen(keys: Res<ButtonInput<KeyCode>>, window: Single<&Window>, mut screen: MessageWriter<FullscreenRequest>) {
//!     if keys.just_pressed(KeyCode::F11) {
//!         screen.write(FullscreenRequest::new(window.mode == WindowMode::Windowed));
//!     }
//! }
//! ```
//!
//! Whether the game is fullscreen now: its `Window`'s `mode` (in the editor,
//! while the game's code runs, it reads fullscreen while the Game view is
//! maximized).

use bevy::prelude::*;
use bevy::window::{MonitorSelection, WindowMode};

/// Fullscreen (`on`) or back to a window. Applied once, when it is read
/// (the player: `PostUpdate`; the editor: right after the game's `Update`).
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct FullscreenRequest {
    pub on: bool,
}

impl FullscreenRequest {
    pub fn new(on: bool) -> Self {
        Self { on }
    }

    /// The window mode the built game takes: borderless fullscreen on the
    /// monitor it is on (what Rhai's `set_fullscreen(true)` always did), or a window.
    pub fn window_mode(self) -> WindowMode {
        if self.on { WindowMode::BorderlessFullscreen(MonitorSelection::Current) } else { WindowMode::Windowed }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_the_window_mode() {
        assert_eq!(FullscreenRequest::new(true).window_mode(), WindowMode::BorderlessFullscreen(MonitorSelection::Current));
        assert_eq!(FullscreenRequest::new(false).window_mode(), WindowMode::Windowed);
    }
}
