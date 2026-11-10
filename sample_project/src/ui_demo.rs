//! UI demo (scenes/ui_demo.scn.ron; `scripts/ui_demo.rhai` in Rust). Nothing
//! in code wires the controls up: each control's event list in the Inspector
//! (On Value Changed, On End Edit, On Click) names the Menu object and a
//! function; the list sends a `UiCall` with that name and the control's value,
//! and `answer_ui_calls` answers the ones for an object with a UiDemo. The
//! Start button's list also hides the Menu and shows the Back button, with no
//! code.

use bevy::window::{MonitorSelection, PrimaryWindow, WindowMode};
use engine::prelude::*;
use engine::runtime::Rotator;
use engine::ui::{UiCall, UiDropdown, UiInputField, UiSlider, UiText, UiValue};

/// Put it on the Menu object the controls' event lists name.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct UiDemo;

/// The menu has said hello (runtime only).
#[derive(Component, Reflect, Default)]
#[reflect(Component, LiveState)]
pub struct UiDemoStarted;

/// The objects it reads and writes, by name.
const STATUS: &str = "Status";
const PLAYER_NAME: &str = "Player Name";
const DIFFICULTY: &str = "Difficulty";
const VOLUME: &str = "Volume";
const SPINNER: &str = "Spinner";
/// The cube spins this many degrees per second per difficulty step.
const SPIN_PER_STEP: f32 = 45.0;

/// Start: see spinner.rs.
#[system(Update)]
fn greet(mut commands: Commands, new: Query<Entity, (With<UiDemo>, Without<UiDemoStarted>)>, mut texts: Query<(&Name, &mut UiText)>) {
    for menu in &new {
        commands.entity(menu).insert(UiDemoStarted);
        status(&mut texts, "Pick your settings, then press Start.".to_string());
    }
}

/// The functions the event lists call.
#[system(Update)]
fn answer_ui_calls(
    mut calls: MessageReader<UiCall>,
    menus: Query<(), With<UiDemo>>,
    mut texts: Query<(&Name, &mut UiText)>,
    inputs: Query<(&Name, &UiInputField)>,
    dropdowns: Query<(&Name, &UiDropdown)>,
    sliders: Query<(&Name, &UiSlider)>,
    mut rotators: Query<(&Name, &mut Rotator)>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    for call in calls.read() {
        if !menus.contains(call.entity) {
            continue;
        }
        let difficulty = named(&dropdowns, DIFFICULTY);
        let text = match (call.function.as_str(), &call.value) {
            ("name_entered", Some(UiValue::Text(name))) if name.is_empty() => "No name yet.".to_string(),
            ("name_entered", Some(UiValue::Text(name))) => format!("Hello, {name}!"),
            ("difficulty_changed", Some(UiValue::Int(index))) => {
                format!("Difficulty: {}", option(difficulty, *index as usize))
            }
            ("volume_changed", Some(UiValue::Number(volume))) => format!("Volume: {}%", (volume * 100.0) as i32),
            ("fullscreen_changed", Some(UiValue::Bool(on))) => {
                // Unity's Screen.fullScreen: the built game's window.
                for mut window in &mut windows {
                    window.mode = if *on { WindowMode::BorderlessFullscreen(MonitorSelection::Current) } else { WindowMode::Windowed };
                }
                format!("Fullscreen: {}", if *on { "on" } else { "off" })
            }
            ("start_game", _) => {
                let name = named(&inputs, PLAYER_NAME).map_or("", |field| field.text.as_str());
                let who = if name.is_empty() { "Player" } else { name };
                let step = difficulty.map_or(0, |d| d.value);
                let volume = named(&sliders, VOLUME).map_or(0.0, |slider| slider.value);
                // The cube spins faster on harder settings.
                if let Some((_, mut rotator)) = rotators.iter_mut().find(|(name, _)| name.as_str() == SPINNER) {
                    rotator.degrees_per_second = SPIN_PER_STEP * (step + 1) as f32;
                }
                format!(
                    "{who} starts on {} at {}% volume. Back returns to the menu.",
                    option(difficulty, step),
                    (volume * 100.0) as i32
                )
            }
            (function, value) => {
                warn!("UiDemo has no function {function} taking {value:?}");
                continue;
            }
        };
        status(&mut texts, text);
    }
}

/// The component of the object with this name (the Rhai `find(name).get(..)`).
fn named<'a, T: Component>(objects: &'a Query<(&Name, &T)>, name: &str) -> Option<&'a T> {
    objects.iter().find(|(n, _)| n.as_str() == name).map(|(_, component)| component)
}

/// A dropdown's option by index, "?" when there is none.
fn option(dropdown: Option<&UiDropdown>, index: usize) -> &str {
    dropdown.and_then(|d| d.options.get(index)).map_or("?", String::as_str)
}

/// The status line, also written to the Console.
fn status(texts: &mut Query<(&Name, &mut UiText)>, text: String) {
    if let Some((_, mut ui)) = texts.iter_mut().find(|(name, _)| name.as_str() == STATUS) {
        ui.text = text.clone();
    }
    info!("{text}");
}
