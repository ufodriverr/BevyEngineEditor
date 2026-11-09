//! Audio Mixers for scripts (`editor_runtime::audio_mixer`, Unity's
//! AudioMixer.SetFloat / GetFloat / ClearFloat and
//! AudioMixerSnapshot.TransitionTo):
//!
//! ```rhai
//! mixer_set("MusicVolume", -12.0);         // an exposed parameter, in dB (-80 = silent .. 20)
//! let db = mixer_get("MusicVolume");       // its value now
//! mixer_clear("MusicVolume");              // back to what the snapshots say
//! mixer_transition("Paused", 0.5);         // blend to a snapshot over half a second
//! ```
//!
//! Scripts read the parameters' values as of the start of the frame (and
//! their own `mixer_set` at once) and queue requests, applied after they
//! ran ([`apply`]); every loaded mixer that exposes the name (or has the
//! snapshot) takes them.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;
use editor_runtime::audio_mixer::{AudioMixers, MAX_DB, MIN_DB, MixerAction, MixerRequest};
use rhai::{Engine, EvalAltResult};

use crate::{Shared, err, lock};

pub(crate) const DOCS: &[(&str, &str)] = &[
    ("mixer_set", "Set an Audio Mixer's exposed parameter (a group's volume) in dB, -80 (silent) to 20 (Unity's SetFloat), e.g. mixer_set(\"MusicVolume\", -12.0); it holds until mixer_clear."),
    ("mixer_get", "An Audio Mixer exposed parameter's value now, in dB (Unity's GetFloat)."),
    ("mixer_clear", "Let an exposed parameter follow the mixer's snapshots again (Unity's ClearFloat)."),
    ("mixer_transition", "Blend the Audio Mixer to a snapshot over this many seconds (Unity's TransitionTo), e.g. mixer_transition(\"Paused\", 0.5)."),
];

pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[
    ("mixer_set", &["name", "db"]),
    ("mixer_get", &["name"]),
    ("mixer_clear", &["name"]),
    ("mixer_transition", &["snapshot", "seconds"]),
];

/// The mixers as scripts see them this frame, and what they asked.
#[derive(Default)]
pub(crate) struct MixerCtx {
    /// Exposed parameter -> its value now (dB).
    params: BTreeMap<String, f32>,
    snapshots: BTreeSet<String>,
    pub requests: Vec<MixerRequest>,
}

type R<T> = Result<T, Box<EvalAltResult>>;

fn known_param(m: &MixerCtx, name: &str) -> R<()> {
    if m.params.contains_key(name) {
        return Ok(());
    }
    let names: Vec<&str> = m.params.keys().map(String::as_str).collect();
    let has = if names.is_empty() { "none (Audio Mixer window > Exposed Parameters)".to_string() } else { names.join(", ") };
    Err(err(format!("no Audio Mixer exposes a parameter named '{name}'; exposed: {has}")))
}

fn set(c: &Shared, name: &str, db: f64) -> R<()> {
    if db.is_nan() {
        return Err(err(format!("mixer_set(\"{name}\", ..): the value is not a number")));
    }
    let mut g = lock(c);
    known_param(&g.mixer, name)?;
    // Unity's range; -inf (a linear 0 turned into dB) is silent.
    let db = (db as f32).clamp(MIN_DB, MAX_DB);
    g.mixer.params.insert(name.to_string(), db);
    g.mixer.requests.push(MixerRequest { mixer: None, action: MixerAction::SetParam { name: name.to_string(), db } });
    Ok(())
}

fn transition(c: &Shared, snapshot: &str, seconds: f64) -> R<()> {
    let mut g = lock(c);
    if !g.mixer.snapshots.contains(snapshot) {
        let names: Vec<&str> = g.mixer.snapshots.iter().map(String::as_str).collect();
        return Err(err(format!("no Audio Mixer has a snapshot named '{snapshot}'; snapshots: {}", names.join(", "))));
    }
    let seconds = if seconds.is_finite() { seconds.max(0.0) as f32 } else { 0.0 };
    g.mixer.requests.push(MixerRequest { mixer: None, action: MixerAction::TransitionTo { snapshot: snapshot.to_string(), seconds } });
    Ok(())
}

pub(crate) fn register(engine: &mut Engine, ctx: &Shared) {
    let c = ctx.clone();
    engine.register_fn("mixer_set", move |name: &str, db: f64| set(&c, name, db));
    let c = ctx.clone();
    engine.register_fn("mixer_set", move |name: &str, db: i64| set(&c, name, db as f64));
    let c = ctx.clone();
    engine.register_fn("mixer_get", move |name: &str| -> R<f64> {
        let g = lock(&c);
        known_param(&g.mixer, name)?;
        Ok(f64::from(g.mixer.params[name]))
    });
    let c = ctx.clone();
    engine.register_fn("mixer_clear", move |name: &str| -> R<()> {
        let mut g = lock(&c);
        known_param(&g.mixer, name)?;
        g.mixer.requests.push(MixerRequest { mixer: None, action: MixerAction::ClearParam { name: name.to_string() } });
        Ok(())
    });
    let c = ctx.clone();
    engine.register_fn("mixer_transition", move |snapshot: &str, seconds: f64| transition(&c, snapshot, seconds));
    let c = ctx.clone();
    engine.register_fn("mixer_transition", move |snapshot: &str, seconds: i64| transition(&c, snapshot, seconds as f64));
}

/// Before the scripts run: the parameters and snapshots, when the mixers
/// changed (or at a Play's first run).
pub(crate) fn snapshot(world: &World, m: &mut MixerCtx, full: bool) {
    let Some(mixers) = world.get_resource_ref::<AudioMixers>() else { return };
    if full || mixers.is_changed() {
        m.params = mixers.exposed_values();
        m.snapshots = mixers.snapshot_names();
    }
}

/// After the scripts ran: their requests, for the mixers (PostUpdate).
pub(crate) fn apply(world: &mut World, requests: Vec<MixerRequest>) {
    for r in requests {
        world.write_message(r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScriptHost;

    #[test]
    fn scripts_set_parameters_and_start_transitions() {
        let host = ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            g.mixer.params.insert("MusicVolume".into(), 0.0);
            g.mixer.snapshots.insert("Paused".into());
        }
        let eval = |code: &str| host.engine.eval::<rhai::Dynamic>(code).map(|d| d.to_string());
        assert_eq!(eval("mixer_set(\"MusicVolume\", -12.5); mixer_get(\"MusicVolume\")").unwrap(), "-12.5");
        assert_eq!(eval("mixer_set(\"MusicVolume\", -200); mixer_get(\"MusicVolume\")").unwrap(), "-80.0", "clamped");
        eval("mixer_clear(\"MusicVolume\"); mixer_transition(\"Paused\", 0.5); mixer_transition(\"Paused\", 2)").unwrap();
        let out = eval("mixer_set(\"Nope\", 0.0)").unwrap_err().to_string();
        assert!(out.contains("no Audio Mixer exposes a parameter named 'Nope'") && out.contains("MusicVolume"), "{out}");
        assert!(eval("mixer_transition(\"Nope\", 1.0)").unwrap_err().to_string().contains("snapshot"));
        let g = lock(&host.ctx);
        assert_eq!(
            g.mixer.requests,
            vec![
                MixerRequest { mixer: None, action: MixerAction::SetParam { name: "MusicVolume".into(), db: -12.5 } },
                MixerRequest { mixer: None, action: MixerAction::SetParam { name: "MusicVolume".into(), db: -80.0 } },
                MixerRequest { mixer: None, action: MixerAction::ClearParam { name: "MusicVolume".into() } },
                MixerRequest { mixer: None, action: MixerAction::TransitionTo { snapshot: "Paused".into(), seconds: 0.5 } },
                MixerRequest { mixer: None, action: MixerAction::TransitionTo { snapshot: "Paused".into(), seconds: 2.0 } },
            ]
        );
    }
}
