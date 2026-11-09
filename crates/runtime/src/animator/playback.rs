//! One layer's playback while an Animator runs: the states that play (the
//! current one last, the ones it crossfades from before it), each with its
//! normalized time and weight. The gameplay crate's Animator advances it
//! every frame and turns it into clip weights and times on Bevy's
//! `AnimationPlayer`; the rules are here, as plain functions.
//!
//! Time is driven here, not by the player (its clips play at speed 0 and
//! are put at [`clip_seek`] each frame), so every clip of a blend tree
//! stays in sync (one normalized time, like Unity's) and events fire
//! exactly once per loop.

/// One state playing in a layer.
#[derive(Clone, Debug, PartialEq)]
pub struct StatePlay {
    /// Index into the layer's states.
    pub state: usize,
    /// How far its motion has played (0 = start, 1 = end, 2.5 = halfway
    /// through the third loop; Unity's normalizedTime).
    pub time: f32,
    /// Its share of the layer (crossfades move it between 0 and 1).
    pub weight: f32,
    /// How fast `weight` changes, per second (+ fading in, - fading out, 0 steady).
    pub change: f32,
}

/// The states playing in one layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerPlayback {
    /// Oldest first; the last one is the current state.
    pub plays: Vec<StatePlay>,
}

impl LayerPlayback {
    /// Start playing `state` from its start, crossfading over `fade`
    /// seconds from what plays now (0: a cut).
    pub fn enter(&mut self, state: usize, fade: f32) {
        let fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
        if fade <= 0.0 {
            self.plays.clear();
            self.plays.push(StatePlay { state, time: 0.0, weight: 1.0, change: 0.0 });
            return;
        }
        for p in &mut self.plays {
            p.change = -p.weight / fade;
        }
        self.plays.push(StatePlay { state, time: 0.0, weight: 0.0, change: 1.0 / fade });
    }

    /// The current state's play.
    pub fn current(&self) -> Option<&StatePlay> {
        self.plays.last()
    }

    /// Whether a crossfade is going on.
    pub fn crossfading(&self) -> bool {
        self.plays.len() > 1 || self.plays.last().is_some_and(|p| p.change != 0.0)
    }

    /// Move the crossfade weights on by `dt` seconds; states faded out are dropped.
    pub fn step_weights(&mut self, dt: f32) {
        let last = self.plays.len().saturating_sub(1);
        for (i, p) in self.plays.iter_mut().enumerate() {
            p.weight = (p.weight + p.change * dt).clamp(0.0, 1.0);
            if (p.change > 0.0 && p.weight >= 1.0) || (i == last && p.change < 0.0) {
                p.change = 0.0;
            }
        }
        let mut i = 0;
        self.plays.retain(|p| {
            let keep = i == last || p.weight > 0.0;
            i += 1;
            keep
        });
        // The current state alone: it plays fully.
        if let [only] = self.plays.as_mut_slice() {
            only.weight = 1.0;
            only.change = 0.0;
        }
    }
}

/// Where in a clip of `duration` seconds a motion at normalized `time` is:
/// a looping one wraps, one that doesn't holds its last frame.
pub fn clip_seek(time: f32, looped: bool, duration: f32) -> f32 {
    if duration <= 0.0 || !time.is_finite() {
        return 0.0;
    }
    if looped { time.rem_euclid(1.0) * duration } else { time.clamp(0.0, 1.0) * duration }
}

/// How long one loop of a motion takes at speed 1: its clips' lengths
/// (each divided by its time scale), averaged by their weights (Unity's
/// blend tree length). `leaves`: (weight, clip seconds, time scale). None
/// when no clip has weight or length.
pub fn motion_length(leaves: impl IntoIterator<Item = (f32, f32, f32)>) -> Option<f32> {
    let (mut sum, mut total) = (0.0, 0.0);
    for (w, d, scale) in leaves {
        let scale = scale.abs();
        if w <= 0.0 || d <= 0.0 || scale < 1e-4 {
            continue;
        }
        sum += w * d / scale;
        total += w;
    }
    (total > 0.0 && sum > 0.0).then_some(sum / total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfades_move_weight_to_the_new_state() {
        let mut l = LayerPlayback::default();
        l.enter(0, 0.0);
        assert_eq!(l.plays, vec![StatePlay { state: 0, time: 0.0, weight: 1.0, change: 0.0 }]);
        assert!(!l.crossfading());
        l.plays[0].time = 0.6;
        l.enter(1, 0.2);
        assert!(l.crossfading());
        l.step_weights(0.1);
        assert_eq!(l.plays.len(), 2);
        assert!((l.plays[0].weight - 0.5).abs() < 1e-5 && (l.plays[1].weight - 0.5).abs() < 1e-5);
        assert_eq!(l.plays[0].time, 0.6, "time is the caller's");
        l.step_weights(0.15);
        assert_eq!(l.plays.len(), 1, "the old state faded out");
        assert_eq!(l.current().map(|p| (p.state, p.weight, p.change)), Some((1, 1.0, 0.0)));
        assert!(!l.crossfading());
        // A cut drops everything else.
        l.enter(2, 0.3);
        l.enter(0, 0.0);
        assert_eq!(l.plays.len(), 1);
        assert_eq!(l.current().unwrap().state, 0);
    }

    #[test]
    fn an_interrupted_crossfade_fades_both_out() {
        let mut l = LayerPlayback::default();
        l.enter(0, 0.0);
        l.enter(1, 0.4);
        l.step_weights(0.2);
        l.enter(2, 0.2);
        l.step_weights(0.1);
        assert_eq!(l.plays.len(), 3);
        l.step_weights(0.1);
        assert_eq!(l.plays.iter().map(|p| p.state).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn clip_times_follow_the_normalized_time() {
        assert_eq!(clip_seek(0.5, true, 2.0), 1.0);
        assert!((clip_seek(2.25, true, 2.0) - 0.5).abs() < 1e-5);
        assert_eq!(clip_seek(2.25, false, 2.0), 2.0, "holds the last frame");
        assert_eq!(clip_seek(-0.25, true, 2.0), 1.5);
        assert_eq!(clip_seek(0.5, true, 0.0), 0.0);
        // Walk 0.7 s and Run 1.16 s half and half; Run sped up twice.
        assert!((motion_length([(0.5, 0.7, 1.0), (0.5, 1.2, 2.0)]).unwrap() - 0.65).abs() < 1e-5);
        assert_eq!(motion_length([(1.0, 0.7, 1.0), (0.0, 1.2, 1.0)]), Some(0.7));
        assert_eq!(motion_length([(0.0, 0.7, 1.0)]), None);
        assert_eq!(motion_length(std::iter::empty()), None);
    }
}
