//! `#[ui_callback]` as game code uses it: through `engine::prelude`,
//! registered without a plugin, run by name with the control's value.

use engine::prelude::*;
use engine::ui::UiCallbacks;

#[derive(Resource, Default)]
struct Volume(Option<f32>);

#[ui_callback]
fn volume_changed(call: In<UiCallArgs>, mut volume: ResMut<Volume>) {
    volume.0 = call.number();
}

#[test]
fn a_ui_callback_is_registered_listed_and_runs_by_name() {
    let mut app = App::new();
    app.init_resource::<Volume>().init_resource::<UiCallbacks>().add_plugins(engine::scripts::register_scripts);

    let registered = &app.world().resource::<engine::scripts::RegisteredScripts>().0;
    let names: Vec<(&str, engine::scripts::ScriptKind)> = registered.iter().map(|s| (s.name.as_str(), s.kind)).collect();
    assert_eq!(names, [("volume_changed", engine::scripts::ScriptKind::UiCallback)], "the Inspector's picker lists it");

    let id = app.world().resource::<UiCallbacks>().get("volume_changed").expect("registered by name");
    let slider = app.world_mut().spawn_empty().id();
    let args = UiCallArgs { control: slider, target: slider, value: Some(engine::ui::UiValue::Number(0.75)) };
    app.world_mut().run_system_with(id, args).expect("runs");
    assert_eq!(app.world().resource::<Volume>().0, Some(0.75));
}
