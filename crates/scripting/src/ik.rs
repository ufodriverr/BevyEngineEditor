//! Script functions for IK constraints (Animation Rigging,
//! `editor_runtime::ik`): Unity's `constraint.weight` and its target, on the
//! script's own object (or an object below it) or on another one:
//!
//! ```rhai
//! ik_weight("LookAt", 0.5);                      // a kind: TwoBoneIK, ChainIK, LookAt, FootPlacement
//! this.ik_target("LeftHand", find("Cup"));      // a constraint object's name
//! ik_weight("FootPlacement", if this.grounded { 1.0 } else { 0.0 });
//! find("Robot").ik_weight("ChainIK", 0.0);
//! ```
//!
//! The calls are queued and sent as `IkRequest` messages after the scripts
//! ran ([`apply`]); the IK applies them before it solves this frame.

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use editor_runtime::ik::{IkCommand, IkRequest};
use rhai::Engine;

use crate::{ScriptEntity, Shared, lock};

pub(crate) const DOCS: &[(&str, &str)] = &[
    ("ik_weight", "Set the weight of an IK constraint on this object or an object below it, 0 = off (the animation untouched) to 1 = full; name it by its object's name or its kind (TwoBoneIK, ChainIK, LookAt, FootPlacement), e.g. ik_weight(\"LookAt\", 0.5); on another object: find(\"Robot\").ik_weight(\"ChainIK\", 1.0)."),
    ("ik_target", "Point an IK constraint (by its object's name or its kind) at another object, e.g. this.ik_target(\"LeftHand\", find(\"Cup\"))."),
];

pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[("ik_weight", &["constraint", "weight"]), ("ik_target", &["constraint", "target"])];

/// What the scripts asked of IK constraints this frame: (object id, constraint, command).
#[derive(Default)]
pub(crate) struct IkCtx {
    pub requests: Vec<(u64, String, ScriptIkCommand)>,
}

/// A request as scripts make it (the target an id: it may be an object
/// spawned this frame).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ScriptIkCommand {
    Weight(f32),
    Target(u64),
}

fn me(c: &Shared) -> u64 {
    lock(c).current_entity
}

fn push(c: &Shared, id: u64, constraint: &str, command: ScriptIkCommand) {
    lock(c).ik.requests.push((id, constraint.to_string(), command));
}

pub(crate) fn register(engine: &mut Engine, ctx: &Shared) {
    // Each one twice: on the script's own object, and as a method on any entity.
    let c = ctx.clone();
    engine.register_fn("ik_weight", move |n: &str, w: f64| push(&c, me(&c), n, ScriptIkCommand::Weight(w as f32)));
    let c = ctx.clone();
    engine.register_fn("ik_weight", move |n: &str, w: i64| push(&c, me(&c), n, ScriptIkCommand::Weight(w as f32)));
    let c = ctx.clone();
    engine.register_fn("ik_weight", move |e: &mut ScriptEntity, n: &str, w: f64| push(&c, e.id, n, ScriptIkCommand::Weight(w as f32)));
    let c = ctx.clone();
    engine.register_fn("ik_weight", move |e: &mut ScriptEntity, n: &str, w: i64| push(&c, e.id, n, ScriptIkCommand::Weight(w as f32)));

    let c = ctx.clone();
    engine.register_fn("ik_target", move |n: &str, t: ScriptEntity| push(&c, me(&c), n, ScriptIkCommand::Target(t.id)));
    let c = ctx.clone();
    engine.register_fn("ik_target", move |e: &mut ScriptEntity, n: &str, t: ScriptEntity| push(&c, e.id, n, ScriptIkCommand::Target(t.id)));
}

/// After the scripts ran: their requests, as messages for the IK.
pub(crate) fn apply(world: &mut World, requests: Vec<(u64, String, ScriptIkCommand)>, spawned: &HashMap<u64, Entity>) {
    if requests.is_empty() {
        return;
    }
    let entity = |id: u64| spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id));
    // (Worlds without the runtime plugin, such as unit tests, have no queue.)
    let Some(mut queue) = world.get_resource_mut::<Messages<IkRequest>>() else { return };
    for (id, constraint, command) in requests {
        let Some(object) = entity(id) else { continue };
        let command = match command {
            ScriptIkCommand::Weight(w) => IkCommand::Weight(w),
            ScriptIkCommand::Target(t) => IkCommand::Target(entity(t)),
        };
        queue.write(IkRequest { object, constraint, command });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScriptHost;

    #[test]
    fn scripts_queue_ik_requests() {
        let host = ScriptHost::new();
        lock(&host.ctx).current_entity = 1;
        let mut scope = rhai::Scope::new();
        scope.push("cup", ScriptEntity { id: 2 });
        scope.push("robot", ScriptEntity { id: 3 });
        host.engine
            .run_with_scope(&mut scope, "ik_weight(\"LookAt\", 0.5); ik_target(\"LeftHand\", cup); robot.ik_weight(\"ChainIK\", 1);")
            .unwrap();
        let g = lock(&host.ctx);
        assert_eq!(
            g.ik.requests,
            vec![
                (1, "LookAt".to_string(), ScriptIkCommand::Weight(0.5)),
                (1, "LeftHand".to_string(), ScriptIkCommand::Target(2)),
                (3, "ChainIK".to_string(), ScriptIkCommand::Weight(1.0)),
            ]
        );
    }
}
