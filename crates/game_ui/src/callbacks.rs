//! Rust functions the controls' event lists call by name (Unity's
//! UnityEvent picking a method in the Inspector): a function marked
//! `#[ui_callback]` in a project's game code is listed in the Inspector's
//! On Click / On Value Changed / On End Edit function picker, and runs when
//! a list entry names it.
//!
//! ```ignore
//! use engine::prelude::*;
//!
//! #[ui_callback]
//! fn start_game(call: In<UiCallArgs>, mut status: Query<&mut UiText>, names: Query<&Name>) {
//!     // call.control: the button; call.target: the object the entry names.
//! }
//!
//! #[ui_callback]
//! fn volume_changed(call: In<UiCallArgs>, mut mixer: Mixer) {
//!     if let Some(v) = call.number() {
//!         mixer.set("MasterVolume", gain_to_db(v));
//!     }
//! }
//! ```
//!
//! A callback is a Bevy system whose first parameter is `In<UiCallArgs>`;
//! it is registered once at start-up as a one-shot system ([`UiCallbacks`],
//! `World::register_system`) and run with `Commands::run_system_with` when
//! a [`UiCall`] names it, right after the event lists ran
//! ([`crate::GameUiSystems::Events`]). The same list entry still reaches the
//! target's Rhai script, whose function of that name runs too.

use bevy::ecs::system::SystemId;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;

use crate::events::{UiCall, UiValue};

/// What a callback gets: who called and with what value.
#[derive(Clone, Debug, PartialEq)]
pub struct UiCallArgs {
    /// The control whose list it is (the button clicked, the slider moved).
    pub control: Entity,
    /// The object the list entry names (its Object field; the control
    /// itself when that is empty).
    pub target: Entity,
    /// The control's value: a toggle's is_on, a slider's value, an input
    /// field's text, a dropdown's option. None for a click.
    pub value: Option<UiValue>,
}

impl UiCallArgs {
    /// A toggle's is_on.
    pub fn is_on(&self) -> Option<bool> {
        self.value.as_ref().and_then(UiValue::as_bool)
    }

    /// A slider's or scrollbar's value.
    pub fn number(&self) -> Option<f32> {
        self.value.as_ref().and_then(UiValue::as_number)
    }

    /// An input field's text.
    pub fn text(&self) -> Option<&str> {
        self.value.as_ref().and_then(UiValue::as_text)
    }

    /// A dropdown's option index.
    pub fn index(&self) -> Option<usize> {
        self.value.as_ref().and_then(UiValue::as_index)
    }
}

/// A registered callback: a one-shot system taking the call.
pub type UiCallbackId = SystemId<In<UiCallArgs>>;

/// The `#[ui_callback]` functions, by name (filled at start-up).
#[derive(Resource, Default, Debug, Clone)]
pub struct UiCallbacks {
    by_name: HashMap<String, UiCallbackId>,
}

impl UiCallbacks {
    pub fn get(&self, name: &str) -> Option<UiCallbackId> {
        self.by_name.get(name).copied()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    /// The callbacks' names, sorted.
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.by_name.keys().map(String::as_str).collect();
        names.sort_unstable();
        names
    }

    /// Why an entry of `control`'s event list calling `function` on
    /// `target` (object labels, for the message) reaches nothing, naming the
    /// callbacks there are. None: a callback has that name, or the target
    /// has a Rhai script, which gets the call.
    pub fn unknown_call(&self, function: &str, control: &str, target: &str, target_has_script: bool) -> Option<String> {
        if self.contains(function) || target_has_script {
            return None;
        }
        let names = self.names();
        let known = if names.is_empty() { "none (mark a function #[ui_callback])".to_string() } else { names.join(", ") };
        Some(format!(
            "UI event list of {control}: no #[ui_callback] fn {function}, and its object {target} has no Rhai script to call it in; the project's callbacks: {known}"
        ))
    }
}

/// Registers `#[ui_callback]` functions (what the attribute expands to).
pub trait UiCallbackAppExt {
    /// Register `callback` under `name` for the event lists. A second
    /// function of the same name is refused with an error (the lists call
    /// the first).
    fn add_ui_callback<M>(&mut self, name: &str, callback: impl IntoSystem<In<UiCallArgs>, (), M> + 'static) -> &mut Self;
}

impl UiCallbackAppExt for App {
    fn add_ui_callback<M>(&mut self, name: &str, callback: impl IntoSystem<In<UiCallArgs>, (), M> + 'static) -> &mut Self {
        let world = self.world_mut();
        if world.get_resource_or_init::<UiCallbacks>().contains(name) {
            error!("#[ui_callback] fn {name}: another function has that name already; the event lists call the first");
            return self;
        }
        // With the guard of every script function: a panic in a callback is an error in the Console.
        let id = world.register_system(editor_runtime::script_guard::guarded_with_input::<In<UiCallArgs>, M, _>(callback));
        world.resource_mut::<UiCallbacks>().by_name.insert(name.to_string(), id);
        self
    }
}

/// Run the callbacks the frame's [`UiCall`]s name (one-shot systems, run
/// when the commands apply: right after this system). Names no callback
/// has are for the Rhai scripts (`game_plugins` reports the ones nobody takes).
pub(crate) fn run_ui_callbacks(mut calls: MessageReader<UiCall>, callbacks: Res<UiCallbacks>, mut commands: Commands) {
    for call in calls.read() {
        if let Some(id) = callbacks.get(&call.function) {
            commands.run_system_with(id, UiCallArgs { control: call.control, target: call.entity, value: call.value.clone() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct Got(Vec<(String, UiCallArgs)>);

    fn start_game(call: In<UiCallArgs>, mut got: ResMut<Got>) {
        got.0.push(("start_game".into(), call.0));
    }

    fn volume_changed(call: In<UiCallArgs>, mut got: ResMut<Got>) {
        got.0.push(("volume_changed".into(), call.0));
    }

    #[test]
    fn a_list_entry_runs_the_callback_it_names_with_the_value() {
        let mut app = App::new();
        app.init_resource::<Got>()
            .init_resource::<UiCallbacks>()
            .add_message::<UiCall>()
            .add_systems(Update, run_ui_callbacks)
            .add_ui_callback("start_game", start_game)
            .add_ui_callback("volume_changed", volume_changed)
            // A second one of the same name is refused.
            .add_ui_callback("start_game", volume_changed);
        let button = app.world_mut().spawn_empty().id();
        let menu = app.world_mut().spawn_empty().id();
        let slider = app.world_mut().spawn_empty().id();
        app.world_mut().write_message(UiCall { entity: menu, control: button, function: "start_game".into(), value: None });
        app.world_mut().write_message(UiCall {
            entity: menu,
            control: slider,
            function: "volume_changed".into(),
            value: Some(UiValue::Number(0.5)),
        });
        app.world_mut().write_message(UiCall { entity: menu, control: button, function: "for_rhai".into(), value: None });
        app.update();
        let got = &app.world().resource::<Got>().0;
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0], ("start_game".to_string(), UiCallArgs { control: button, target: menu, value: None }));
        assert_eq!(got[1].0, "volume_changed");
        assert_eq!(got[1].1.number(), Some(0.5));
        assert_eq!(got[1].1.is_on(), None, "a slider's value is a number");
        assert_eq!(app.world().resource::<UiCallbacks>().names(), ["start_game", "volume_changed"]);
    }

    #[test]
    fn a_name_nothing_takes_names_the_callbacks() {
        let mut callbacks = UiCallbacks::default();
        let mut world = World::new();
        let id = world.register_system(start_game);
        callbacks.by_name.insert("start_game".into(), id);
        assert_eq!(callbacks.unknown_call("start_game", "'Start'", "'Menu'", false), None);
        assert_eq!(callbacks.unknown_call("on_rhai", "'Start'", "'Menu'", true), None, "the Rhai script gets it");
        let why = callbacks.unknown_call("strat_game", "'Start'", "'Menu'", false).unwrap();
        assert!(why.starts_with("UI event list of 'Start': no #[ui_callback] fn strat_game"), "{why}");
        assert!(why.contains("'Menu'") && why.ends_with("callbacks: start_game"), "{why}");
    }
}
