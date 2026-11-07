//! [`SpriteAnimation`]: a sprite sheet played as a flipbook.

use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::components::SpriteRenderer;

/// Plays frames of the entity's `SpriteRenderer` sheet one after another
/// while the game plays (a sprite animation clip in Unity terms). It moves
/// only the drawn frame, so the scene is unchanged: after Stop the sprite
/// shows its own `frame` again. Scripts switch clips with
/// `this.set("SpriteAnimation", #{ first: 4, count: 4 })`, which starts the
/// new clip from its first frame.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(SpriteAnimationClock)]
pub struct SpriteAnimation {
    /// Frames per second.
    pub fps: f32,
    /// First frame of the clip (sheet index, row by row from the top left).
    pub first: u32,
    /// Number of frames; 0 = up to the sheet's last frame.
    pub count: u32,
    /// Start over after the last frame (else stay on it).
    pub looping: bool,
}

impl Default for SpriteAnimation {
    fn default() -> Self {
        Self { fps: 10.0, first: 0, count: 0, looping: true }
    }
}

/// Runtime: seconds since the clip started.
#[derive(Component, Default, Clone, Copy, Debug)]
pub struct SpriteAnimationClock(pub f32);

impl SpriteAnimation {
    /// The sheet frame to show `seconds` into the clip, for a sheet of
    /// `total` frames.
    pub fn frame_at(&self, seconds: f32, total: u32) -> u32 {
        let total = total.max(1);
        let first = self.first.min(total - 1);
        let count = match self.count {
            0 => total - first,
            n => n.min(total - first),
        }
        .max(1);
        let step = (seconds.max(0.0) * self.fps.max(0.0)) as u32;
        first + if self.looping { step % count } else { step.min(count - 1) }
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_systems(Update, animate_sprites.run_if(in_state(SimulationState::Playing)))
        .add_systems(OnEnter(SimulationState::Editing), rest_frames);
}

fn animate_sprites(
    time: Res<Time>,
    mut q: Query<(Ref<SpriteAnimation>, &SpriteRenderer, &mut Sprite, &mut SpriteAnimationClock)>,
) {
    for (anim, spec, mut sprite, mut clock) in &mut q {
        // A new clip (or the first frame of Play) starts from its first frame.
        clock.0 = if anim.is_changed() { 0.0 } else { clock.0 + time.delta_secs() };
        let cells = spec.cells();
        let index = anim.frame_at(clock.0, cells.x * cells.y) as usize;
        if sprite.texture_atlas.as_ref().is_some_and(|a| a.index != index)
            && let Some(atlas) = sprite.texture_atlas.as_mut()
        {
            atlas.index = index;
        }
    }
}

/// After Stop: every animated sprite shows its own frame again.
fn rest_frames(mut q: Query<(&SpriteRenderer, &mut Sprite, &mut SpriteAnimationClock), With<SpriteAnimation>>) {
    for (spec, mut sprite, mut clock) in &mut q {
        clock.0 = 0.0;
        let cells = spec.cells();
        let index = (spec.frame % (cells.x * cells.y)) as usize;
        if sprite.texture_atlas.as_ref().is_some_and(|a| a.index != index)
            && let Some(atlas) = sprite.texture_atlas.as_mut()
        {
            atlas.index = index;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_play_their_frames() {
        // A 4 x 2 sheet (8 frames), the run clip on frames 4..7 at 10 fps.
        let run = SpriteAnimation { fps: 10.0, first: 4, count: 4, looping: true };
        assert_eq!(run.frame_at(0.0, 8), 4);
        assert_eq!(run.frame_at(0.25, 8), 6);
        assert_eq!(run.frame_at(0.45, 8), 4, "loops");
        let once = SpriteAnimation { looping: false, ..run.clone() };
        assert_eq!(once.frame_at(5.0, 8), 7, "stays on the last frame");
        // count 0 = to the sheet's end; out-of-range first is clamped.
        let all = SpriteAnimation { first: 6, count: 0, ..run.clone() };
        assert_eq!(all.frame_at(0.15, 8), 7);
        assert_eq!(SpriteAnimation { first: 99, ..run }.frame_at(0.0, 8), 7);
        assert_eq!(SpriteAnimation::default().frame_at(1.0, 1), 0, "a single image");
    }
}
