//! Script functions for what the player keeps: player prefs (Unity's
//! PlayerPrefs) and rebound controls (Unity's interactive rebinding).
//!
//! ```rhai
//! prefs_set("volume", 0.5); let v = prefs_get("volume", 1.0); prefs_save();
//! start_rebind("Jump", 0);                 // the next key or mouse button press
//! if !is_rebinding() { label = binding_name("Jump", 0); }
//! start_rebind("Move", 0, "up");           // one key of WASD
//! reset_bindings();
//! ```
//!
//! Scripts read copies (taken before they run) and queue changes, applied
//! after they ran ([`apply`]); a script sees its own `prefs_set` at once.

use std::collections::BTreeMap;

use bevy::prelude::*;
use editor_runtime::input_actions::{self, BindingPath, InputActions, InputSettings, Part};
use editor_runtime::player_prefs::{PlayerPrefs, PrefValue};
use rhai::{Dynamic, Engine, EvalAltResult};

use crate::{Shared, lock};

pub(crate) const DOCS: &[(&str, &str)] = &[
    ("prefs_set", "Keep a number, text or true / false between runs under a name (Unity's PlayerPrefs), e.g. prefs_set(\"volume\", 0.5)."),
    ("prefs_get", "A kept value, or () when there is none; with a second argument, that default instead, e.g. prefs_get(\"level\", 1)."),
    ("prefs_has", "Whether a value is kept under this name."),
    ("prefs_delete", "Forget a kept value."),
    ("prefs_delete_all", "Forget every kept value."),
    ("prefs_save", "Write the kept values to disk now (they are also written when the game closes)."),
    ("binding_count", "How many bindings an input action has (Project Settings > Input)."),
    ("binding_name", "An input action's binding as a player reads it, e.g. binding_name(\"Jump\", 0) is \"Space\"; with a part (up, down, left, right, negative, positive) one key of a composite."),
    ("start_rebind", "Wait for the player's next key or button press and bind it instead, e.g. start_rebind(\"Jump\", 0), or one key of a composite with start_rebind(\"Move\", 0, \"up\"); Escape cancels. The new bindings are kept in the player prefs."),
    ("is_rebinding", "True while start_rebind waits for a press."),
    ("cancel_rebind", "Stop waiting for a press (the binding stays as it was)."),
    ("reset_binding", "Give one binding of an action back the project's own key, e.g. reset_binding(\"Jump\", 0)."),
    ("reset_bindings", "Give every action back the project's own bindings."),
];

pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[
    ("prefs_set", &["key", "value"]),
    ("prefs_get", &["key"]),
    ("prefs_get", &["key", "default"]),
    ("prefs_has", &["key"]),
    ("prefs_delete", &["key"]),
    ("binding_count", &["action"]),
    ("binding_name", &["action", "index"]),
    ("binding_name", &["action", "index", "part"]),
    ("start_rebind", &["action", "index"]),
    ("start_rebind", &["action", "index", "part"]),
    ("reset_binding", &["action", "index"]),
];

/// A change a script asked for, applied after the scripts ran.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Request {
    PrefSet(String, PrefValue),
    PrefDelete(String),
    PrefDeleteAll,
    PrefSave,
    StartRebind(BindingPath),
    CancelRebind,
    ResetBinding(String, usize),
    ResetBindings,
}

/// The copies scripts read, and their requests.
#[derive(Default)]
pub(crate) struct PlayerCtx {
    pub prefs: BTreeMap<String, PrefValue>,
    /// The actions' bindings (overrides applied) and the rebind in progress.
    pub bindings: InputSettings,
    pub rebinding: Option<BindingPath>,
    pub requests: Vec<Request>,
}

fn to_dynamic(v: &PrefValue) -> Dynamic {
    match v {
        PrefValue::Int(i) => Dynamic::from(*i),
        PrefValue::Float(f) => Dynamic::from(*f),
        PrefValue::Text(s) => Dynamic::from(s.clone()),
        PrefValue::Bool(b) => Dynamic::from(*b),
    }
}

fn path(action: &str, index: i64, part: Option<&str>) -> Result<BindingPath, Box<EvalAltResult>> {
    let index = usize::try_from(index).map_err(|_| format!("binding index {index} is negative"))?;
    let part = match part {
        Some(p) => Some(Part::parse(p).ok_or_else(|| format!("'{p}' is not a part: up, down, left, right, negative or positive"))?),
        None => None,
    };
    Ok(BindingPath { action: action.to_string(), index, part })
}

fn binding_name(bindings: &InputSettings, p: &BindingPath) -> String {
    let Some(b) = bindings.actions.iter().find(|a| a.name == p.action).and_then(|a| a.bindings.get(p.index)) else {
        return String::new();
    };
    match p.part {
        Some(part) => input_actions::part_label(b, part).unwrap_or_default(),
        None => input_actions::binding_label(b),
    }
}

pub(crate) fn register(engine: &mut Engine, ctx: &Shared) {
    // ---- player prefs ----
    fn set(c: &Shared, key: &str, v: PrefValue) {
        let mut g = lock(c);
        g.player.prefs.insert(key.to_string(), v.clone());
        g.player.requests.push(Request::PrefSet(key.to_string(), v));
    }
    let c = ctx.clone();
    engine.register_fn("prefs_set", move |k: &str, v: i64| set(&c, k, PrefValue::Int(v)));
    let c = ctx.clone();
    engine.register_fn("prefs_set", move |k: &str, v: f64| set(&c, k, PrefValue::Float(v)));
    let c = ctx.clone();
    engine.register_fn("prefs_set", move |k: &str, v: &str| set(&c, k, PrefValue::Text(v.to_string())));
    let c = ctx.clone();
    engine.register_fn("prefs_set", move |k: &str, v: bool| set(&c, k, PrefValue::Bool(v)));
    let c = ctx.clone();
    engine.register_fn("prefs_get", move |k: &str| lock(&c).player.prefs.get(k).map_or(Dynamic::UNIT, to_dynamic));
    let c = ctx.clone();
    engine.register_fn("prefs_get", move |k: &str, default: Dynamic| lock(&c).player.prefs.get(k).map_or(default, to_dynamic));
    let c = ctx.clone();
    engine.register_fn("prefs_has", move |k: &str| lock(&c).player.prefs.contains_key(k));
    let c = ctx.clone();
    engine.register_fn("prefs_delete", move |k: &str| {
        let mut g = lock(&c);
        g.player.prefs.remove(k);
        g.player.requests.push(Request::PrefDelete(k.to_string()));
    });
    let c = ctx.clone();
    engine.register_fn("prefs_delete_all", move || {
        let mut g = lock(&c);
        g.player.prefs.clear();
        g.player.requests.push(Request::PrefDeleteAll);
    });
    let c = ctx.clone();
    engine.register_fn("prefs_save", move || lock(&c).player.requests.push(Request::PrefSave));

    // ---- bindings ----
    let c = ctx.clone();
    engine.register_fn("binding_count", move |a: &str| {
        lock(&c).player.bindings.actions.iter().find(|x| x.name == a).map_or(0, |x| x.bindings.len() as i64)
    });
    let c = ctx.clone();
    engine.register_fn("binding_name", move |a: &str, i: i64| -> Result<String, Box<EvalAltResult>> {
        Ok(binding_name(&lock(&c).player.bindings, &path(a, i, None)?))
    });
    let c = ctx.clone();
    engine.register_fn("binding_name", move |a: &str, i: i64, part: &str| -> Result<String, Box<EvalAltResult>> {
        Ok(binding_name(&lock(&c).player.bindings, &path(a, i, Some(part))?))
    });
    fn start(c: &Shared, p: BindingPath) -> Result<(), Box<EvalAltResult>> {
        let mut g = lock(c);
        input_actions::check_rebind(&g.player.bindings, &p)?;
        g.player.rebinding = Some(p.clone());
        g.player.requests.push(Request::StartRebind(p));
        Ok(())
    }
    let c = ctx.clone();
    engine.register_fn("start_rebind", move |a: &str, i: i64| start(&c, path(a, i, None)?));
    let c = ctx.clone();
    engine.register_fn("start_rebind", move |a: &str, i: i64, part: &str| start(&c, path(a, i, Some(part))?));
    let c = ctx.clone();
    engine.register_fn("is_rebinding", move || lock(&c).player.rebinding.is_some());
    let c = ctx.clone();
    engine.register_fn("cancel_rebind", move || {
        let mut g = lock(&c);
        g.player.rebinding = None;
        g.player.requests.push(Request::CancelRebind);
    });
    let c = ctx.clone();
    engine.register_fn("reset_binding", move |a: &str, i: i64| -> Result<(), Box<EvalAltResult>> {
        let p = path(a, i, None)?;
        lock(&c).player.requests.push(Request::ResetBinding(p.action, p.index));
        Ok(())
    });
    let c = ctx.clone();
    engine.register_fn("reset_bindings", move || lock(&c).player.requests.push(Request::ResetBindings));
}

/// Before the scripts run: the bindings and the rebind every frame (a few
/// actions; `InputActions` changes every frame, so it has no change to
/// wait for), the prefs when they changed (or at a Play's first run).
pub(crate) fn snapshot(world: &World, p: &mut PlayerCtx, full: bool) {
    if let Some(actions) = world.get_resource::<InputActions>() {
        p.bindings.clone_from(actions.settings());
        p.rebinding = match actions.rebinding() {
            input_actions::Rebinding::Listening(path) => Some(path.clone()),
            input_actions::Rebinding::Idle => None,
        };
    }
    if let Some(prefs) = world.get_resource_ref::<PlayerPrefs>()
        && (full || prefs.is_changed())
    {
        p.prefs = prefs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
    }
}

/// After the scripts ran: their prefs and binding changes, in order.
pub(crate) fn apply(world: &mut World, requests: Vec<Request>) {
    let mut overrides_changed = false;
    for r in requests {
        match r {
            Request::PrefSet(k, v) => world.get_resource_or_init::<PlayerPrefs>().set(&k, v),
            Request::PrefDelete(k) => world.get_resource_or_init::<PlayerPrefs>().delete(&k),
            Request::PrefDeleteAll => world.get_resource_or_init::<PlayerPrefs>().delete_all(),
            Request::PrefSave => {
                if let Err(e) = world.get_resource_or_init::<PlayerPrefs>().save() {
                    error!(target: "script", "prefs_save: {e}");
                }
            }
            Request::StartRebind(path) => {
                if let Some(mut a) = world.get_resource_mut::<InputActions>()
                    && let Err(e) = a.start_rebind(path)
                {
                    error!(target: "script", "start_rebind: {e}");
                }
            }
            Request::CancelRebind => {
                let done = world.get_resource_mut::<InputActions>().and_then(|mut a| a.cancel_rebind());
                if let Some(m) = done {
                    world.write_message(m);
                }
            }
            Request::ResetBinding(action, index) => {
                if let Some(mut a) = world.get_resource_mut::<InputActions>() {
                    overrides_changed |= a.reset_binding(&action, index);
                }
            }
            Request::ResetBindings => {
                if let Some(mut a) = world.get_resource_mut::<InputActions>() {
                    overrides_changed |= a.reset_all();
                }
            }
        }
    }
    if overrides_changed {
        world.resource_scope::<InputActions, _>(|world, actions| {
            input_actions::store_overrides(&actions, &mut world.get_resource_or_init::<PlayerPrefs>());
        });
    }
}
