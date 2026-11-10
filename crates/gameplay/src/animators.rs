//! [`Animators`]: game code's handle on the [`crate::Animator`]s (Unity's
//! `Animator.SetFloat` / `SetBool` / `SetInteger` / `SetTrigger` / `Play` /
//! `CrossFade` / `SetLayerWeight` and the current state), the Rust side of
//! the Rhai `anim_*` functions with the same checks:
//!
//! ```ignore
//! #[system(Update, before = AnimatorSystems::Apply)]
//! fn feed(mut animators: Animators, heroes: Query<(Entity, &CharacterState), With<Hero>>) {
//!     for (hero, state) in &heroes {
//!         animators.set_float(hero, "Speed", state.velocity.length());
//!         animators.set_bool(hero, "Grounded", state.grounded);
//!         if animators.state(hero) == Some("Idle") { /* .. */ }
//!     }
//! }
//! ```
//!
//! Writes are `AnimatorRequest` messages, applied by the Animator in
//! [`AnimatorSystems::Apply`] the same frame when the system runs before
//! that set (else next frame). Reads are the Animator's `AnimatorLive` as of
//! its last run (a set shows there once the Animator applied it).
//!
//! A mistake (no Animator on the object, a parameter it doesn't have or of
//! another type, a layer it doesn't have) is logged as an error naming the
//! object and what it does have, once per mistake, and the call does
//! nothing: like Rhai's error at the call, without a `Result` to handle at
//! every call of every frame. (A wrong name is a bug in the code or the
//! controller file, not something a game recovers from; Unity's
//! `Animator.SetFloat` also returns nothing and logs.) Until the controller
//! has loaded, parameters are not checked: they are kept for its start, as
//! in Rhai.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use editor_runtime::animator::{AnimatorCommand, AnimatorLayerRef, AnimatorLive, AnimatorRequest, AnimatorValue, LayerLive};
use editor_runtime::report::{ReportOnce, object_label};

/// The Animators of the scene, by object: set parameters, play states, read
/// the state. See the module docs.
#[derive(SystemParam)]
pub struct Animators<'w, 's> {
    animators: Query<'w, 's, &'static AnimatorLive>,
    names: Query<'w, 's, &'static Name>,
    requests: MessageWriter<'w, AnimatorRequest>,
    reported: Local<'s, ReportOnce>,
}

impl Animators<'_, '_> {
    /// Set a Float parameter (Unity's `SetFloat`).
    pub fn set_float(&mut self, animator: Entity, parameter: &str, value: f32) {
        self.send(animator, AnimatorCommand::Set { parameter: parameter.to_string(), value: AnimatorValue::Float(value) });
    }

    /// Set an Int parameter (Unity's `SetInteger`).
    pub fn set_int(&mut self, animator: Entity, parameter: &str, value: i32) {
        self.send(animator, AnimatorCommand::Set { parameter: parameter.to_string(), value: AnimatorValue::Int(value) });
    }

    /// Set a Bool parameter (Unity's `SetBool`).
    pub fn set_bool(&mut self, animator: Entity, parameter: &str, value: bool) {
        self.send(animator, AnimatorCommand::Set { parameter: parameter.to_string(), value: AnimatorValue::Bool(value) });
    }

    /// Set a Trigger (Unity's `SetTrigger`): it stays set until a transition
    /// that tests it is taken.
    pub fn trigger(&mut self, animator: Entity, parameter: &str) {
        self.send(animator, AnimatorCommand::Set { parameter: parameter.to_string(), value: AnimatorValue::Trigger(true) });
    }

    /// Clear a Trigger no transition has used yet (Unity's `ResetTrigger`).
    pub fn reset_trigger(&mut self, animator: Entity, parameter: &str) {
        self.send(animator, AnimatorCommand::Set { parameter: parameter.to_string(), value: AnimatorValue::Trigger(false) });
    }

    /// Play a state of the Base Layer now, skipping its transitions (Unity's `Play`).
    pub fn play(&mut self, animator: Entity, state: &str) {
        self.send(animator, AnimatorCommand::Play { state: state.to_string(), fade: 0.0, layer: None });
    }

    /// Crossfade the Base Layer into a state over `seconds` (Unity's `CrossFadeInFixedTime`).
    pub fn crossfade(&mut self, animator: Entity, state: &str, seconds: f32) {
        self.send(animator, AnimatorCommand::Play { state: state.to_string(), fade: seconds, layer: None });
    }

    /// Crossfade a layer (by index, 0 = the Base Layer, or by name) into a
    /// state over `seconds` (0: cut): `crossfade_in(e, "Wave", 0.2, "Upper Body")`.
    pub fn crossfade_in(&mut self, animator: Entity, state: &str, seconds: f32, layer: impl Into<AnimatorLayerRef>) {
        self.send(animator, AnimatorCommand::Play { state: state.to_string(), fade: seconds, layer: Some(layer.into()) });
    }

    /// A layer's weight, 0..1 (Unity's `SetLayerWeight`); the Base Layer's is always 1.
    pub fn set_layer_weight(&mut self, animator: Entity, layer: impl Into<AnimatorLayerRef>, weight: f32) {
        self.send(animator, AnimatorCommand::SetLayerWeight { layer: layer.into(), weight: weight.clamp(0.0, 1.0) });
    }

    /// The object's Animator as it ran last (None: it has none; not reported).
    pub fn live(&self, animator: Entity) -> Option<&AnimatorLive> {
        self.animators.get(animator).ok()
    }

    /// A parameter's value now (a Trigger: whether it is set). None until
    /// the controller has loaded, or when it has no such parameter (reported).
    pub fn get(&self, animator: Entity, parameter: &str) -> Option<AnimatorValue> {
        let live = self.loaded(animator)?;
        let value = live.parameters.get(parameter);
        if value.is_none() {
            self.report(animator, &format!("no parameter '{parameter}'; it has: {}", live.parameters.describe()));
        }
        value
    }

    /// The Base Layer's current state (while crossfading, the one it blends
    /// into). None until the model and controller have loaded.
    pub fn state(&self, animator: Entity) -> Option<&str> {
        self.loaded(animator).map(|l| l.state.as_str())
    }

    /// How far the Base Layer's state has played: 0 at its start, 1 at its
    /// end, 2.5 halfway through its third loop (Unity's normalizedTime).
    pub fn state_time(&self, animator: Entity) -> Option<f32> {
        self.loaded(animator).map(|l| l.state_time)
    }

    /// Whether the Animator is crossfading between two states now.
    pub fn is_crossfading(&self, animator: Entity) -> Option<bool> {
        self.loaded(animator).map(|l| l.crossfading)
    }

    /// The state a layer (index or name) plays now.
    pub fn layer_state(&self, animator: Entity, layer: impl Into<AnimatorLayerRef>) -> Option<&str> {
        self.layer(animator, layer.into()).map(|l| l.state.as_str())
    }

    /// A layer's weight now (Unity's `GetLayerWeight`).
    pub fn layer_weight(&self, animator: Entity, layer: impl Into<AnimatorLayerRef>) -> Option<f32> {
        self.layer(animator, layer.into()).map(|l| l.weight)
    }

    /// How far a layer's state has played (normalized, 1 = one loop).
    pub fn layer_time(&self, animator: Entity, layer: impl Into<AnimatorLayerRef>) -> Option<f32> {
        self.layer(animator, layer.into()).map(|l| l.state_time)
    }

    /// Check a command against the object's Animator, then send it.
    fn send(&mut self, animator: Entity, command: AnimatorCommand) {
        let checked = match self.animators.get(animator) {
            Ok(live) => check(live, &command),
            Err(_) => Err(NO_ANIMATOR.to_string()),
        };
        match checked {
            Ok(()) => {
                self.requests.write(AnimatorRequest { entity: animator, command });
            }
            Err(why) => self.report(animator, &why),
        }
    }

    /// The Animator once it runs (None: still loading, or none: reported).
    fn loaded(&self, animator: Entity) -> Option<&AnimatorLive> {
        match self.animators.get(animator) {
            Ok(live) => live.ready.then_some(live),
            Err(_) => {
                self.report(animator, NO_ANIMATOR);
                None
            }
        }
    }

    fn layer(&self, animator: Entity, layer: AnimatorLayerRef) -> Option<&LayerLive> {
        let live = self.loaded(animator)?;
        match live.find_layer(&layer) {
            Some(k) => live.layers.get(k),
            None => {
                self.report(animator, &format!("no layer {layer}; it has: {}", live.describe_layers()));
                None
            }
        }
    }

    fn report(&self, animator: Entity, why: &str) {
        let object = object_label(animator, self.names.get(animator).ok());
        self.reported.error(animator_error(&object, why));
    }
}

/// Why an object has no Animator to talk to.
const NO_ANIMATOR: &str = "has no Animator (add one: Add Component > Animation > Animator)";

/// "Animator on 'Hero': no parameter .." / "'Rock' has no Animator ..".
fn animator_error(object: &str, why: &str) -> String {
    if why == NO_ANIMATOR { format!("{object} {why}") } else { format!("Animator on {object}: {why}") }
}

/// Whether the Animator takes `command`, with Rhai's rules: a parameter
/// must exist with that type, a layer must exist (and the Base Layer's
/// weight can't change); before the controller has loaded nothing is
/// checked (parameters are kept for its start). A state's name is checked
/// by the Animator when it plays it.
pub(crate) fn check(live: &AnimatorLive, command: &AnimatorCommand) -> Result<(), String> {
    if !live.ready {
        return Ok(());
    }
    match command {
        AnimatorCommand::Set { parameter, value } => live.parameters.check(parameter, *value).map(|_| ()),
        AnimatorCommand::Play { layer: Some(layer), .. } => match live.find_layer(layer) {
            Some(_) => Ok(()),
            None => Err(format!("no layer {layer}; it has: {}", live.describe_layers())),
        },
        AnimatorCommand::Play { layer: None, .. } => Ok(()),
        AnimatorCommand::SetLayerWeight { layer, .. } => match live.find_layer(layer) {
            Some(0) => Err("the Base Layer's weight is always 1".to_string()),
            Some(_) => Ok(()),
            None => Err(format!("no layer {layer}; it has: {}", live.describe_layers())),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use editor_runtime::animator::{AnimatorController, AnimatorParams};

    /// The starter controller's Animator, loaded, in Idle.
    fn ready() -> AnimatorLive {
        let c = AnimatorController::starter();
        AnimatorLive {
            ready: true,
            state: "Idle".into(),
            parameters: AnimatorParams::for_controller(&c, &AnimatorParams::default()),
            layers: vec![LayerLive { name: "Base Layer".into(), weight: 1.0, state: "Idle".into(), ..default() }],
            ..default()
        }
    }

    fn set(parameter: &str, value: AnimatorValue) -> AnimatorCommand {
        AnimatorCommand::Set { parameter: parameter.into(), value }
    }

    #[test]
    fn commands_are_checked_like_rhai_checks_them() {
        let live = ready();
        assert_eq!(check(&live, &set("Speed", AnimatorValue::Float(3.0))), Ok(()));
        let unknown = check(&live, &set("Sped", AnimatorValue::Float(1.0))).unwrap_err();
        assert!(unknown.contains("no parameter 'Sped'") && unknown.contains("Speed (Float)"), "{unknown}");
        let wrong_type = check(&live, &set("Speed", AnimatorValue::Bool(true))).unwrap_err();
        assert!(wrong_type.contains("is a Float"), "{wrong_type}");
        let layer = AnimatorCommand::Play { state: "Wave".into(), fade: 0.0, layer: Some("Upper Body".into()) };
        assert!(check(&live, &layer).unwrap_err().contains("no layer 'Upper Body'; it has: 0 Base Layer"));
        let base_weight = AnimatorCommand::SetLayerWeight { layer: AnimatorLayerRef::Index(0), weight: 0.5 };
        assert!(check(&live, &base_weight).unwrap_err().contains("always 1"));
        // Not loaded yet: kept for the start, unchecked.
        assert_eq!(check(&AnimatorLive::default(), &set("Anything", AnimatorValue::Int(2))), Ok(()));
        // Layers by a plain number or a name.
        assert_eq!(AnimatorLayerRef::from(1), AnimatorLayerRef::Index(1));
        assert_eq!(AnimatorLayerRef::from(-1), AnimatorLayerRef::Index(usize::MAX), "no layer");
        assert_eq!(AnimatorLayerRef::from("Upper Body"), AnimatorLayerRef::Name("Upper Body".into()));
    }

    #[derive(Resource, Default)]
    struct Seen(Vec<Option<String>>);

    #[test]
    fn calls_send_requests_and_report_mistakes_once() {
        let mut world = World::new();
        world.init_resource::<Messages<AnimatorRequest>>();
        world.init_resource::<Seen>();
        let hero = world.spawn((Name::new("Hero"), ready())).id();
        let rock = world.spawn(Name::new("Rock")).id();
        let frame = move |mut animators: Animators, mut seen: ResMut<Seen>| {
            animators.set_float(hero, "Speed", 2.0);
            animators.trigger(hero, "Jump");
            animators.crossfade(hero, "Run", 0.25);
            // Mistakes: sent nowhere, reported once each.
            animators.set_float(hero, "Sped", 1.0);
            animators.set_float(hero, "Sped", 1.0);
            animators.trigger(rock, "Jump");
            seen.0.push(animators.state(hero).map(str::to_string));
            seen.0.push(animators.state(rock).map(str::to_string));
            let reported = animators.reported.reported();
            assert_eq!(reported.len(), 2, "{reported:?}");
            assert!(reported.iter().any(|m| m.starts_with("Animator on 'Hero': no parameter 'Sped'")), "{reported:?}");
            assert!(reported.iter().any(|m| m.starts_with("'Rock' has no Animator")), "{reported:?}");
        };
        world.run_system_once(frame).unwrap();
        let sent: Vec<AnimatorCommand> =
            world.resource::<Messages<AnimatorRequest>>().iter_current_update_messages().map(|r| r.command.clone()).collect();
        assert_eq!(
            sent,
            vec![
                set("Speed", AnimatorValue::Float(2.0)),
                set("Jump", AnimatorValue::Trigger(true)),
                AnimatorCommand::Play { state: "Run".into(), fade: 0.25, layer: None },
            ]
        );
        assert_eq!(world.resource::<Seen>().0, vec![Some("Idle".to_string()), None]);
    }
}
