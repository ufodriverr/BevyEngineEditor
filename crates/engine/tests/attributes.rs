//! `#[system]` and `#[observer]` as game code uses them: through
//! `engine::prelude`, registered without a plugin.

use engine::prelude::*;

#[derive(Resource, Default)]
struct Ran(Vec<&'static str>);

#[system(Update)]
fn first(mut ran: ResMut<Ran>) {
    ran.0.push("first");
}

#[system(Update, after = first, run_if = resource_exists::<Ran>)]
fn second(mut ran: ResMut<Ran>) {
    ran.0.push("second");
}

/// Never runs: its condition is false.
#[system(Update, run_if = resource_exists::<Missing>)]
fn skipped(mut ran: ResMut<Ran>) {
    ran.0.push("skipped");
}

#[derive(Resource)]
struct Missing;

#[derive(Event)]
struct Ping;

#[observer]
fn on_ping(_ping: On<Ping>, mut ran: ResMut<Ran>) {
    ran.0.push("ping");
}

#[test]
fn attributes_register_their_functions() {
    let mut app = App::new();
    app.init_resource::<Ran>().add_plugins(engine::scripts::register_scripts);
    app.update();
    app.world_mut().trigger(Ping);
    assert_eq!(app.world().resource::<Ran>().0, ["first", "second", "ping"]);

    let registered = &app.world().resource::<engine::scripts::RegisteredScripts>().0;
    let names: Vec<(&str, engine::scripts::ScriptKind)> = registered.iter().map(|s| (s.name.as_str(), s.kind)).collect();
    use engine::scripts::ScriptKind::{Observer, System};
    assert_eq!(names, [("first", System), ("on_ping", Observer), ("second", System), ("skipped", System)], "by module and name");
    assert!(registered.iter().all(|s| s.file.ends_with("attributes.rs") && s.line > 0 && s.module == "attributes"));
}
