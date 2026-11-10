//! UI demo (scenes/ui_demo.scn.ron). Nothing in code wires the controls up:
//! each control's event list in the Inspector (On Value Changed, On End Edit,
//! On Click) names one of the `#[ui_callback]` functions below. The Start
//! button's list also hides the Menu and shows the Back button, with no code.

use bevy::ecs::system::SystemParam;
use engine::prelude::*;
use engine::runtime::Rotator;
use engine::ui::{UiDropdown, UiInputField, UiSlider, UiText};

/// Put it on the Menu: it says what to do when the game starts.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct UiDemo;

#[system(Update)]
fn start_menu(menus: Query<(), Added<UiDemo>>, mut status: Status) {
    if !menus.is_empty() {
        status.show("Pick your settings, then press Start.");
    }
}

#[ui_callback]
fn name_entered(call: In<UiCallArgs>, mut status: Status) {
    match call.text() {
        Some("") | None => status.show("No name yet."),
        Some(name) => status.show(format!("Hello, {name}!")),
    }
}

#[ui_callback]
fn difficulty_changed(call: In<UiCallArgs>, dropdowns: Query<&UiDropdown>, mut status: Status) {
    // The control is the Difficulty dropdown.
    if let (Ok(dropdown), Some(index)) = (dropdowns.get(call.control), call.index()) {
        status.show(format!("Difficulty: {}", option(dropdown, index)));
    }
}

#[ui_callback]
fn volume_changed(call: In<UiCallArgs>, mut status: Status) {
    let volume = call.number().unwrap_or(0.0);
    status.show(format!("Volume: {}%", (volume * 100.0) as i32));
}

/// Unity's Screen.fullScreen: the built game's window; in the editor the
/// Game view is maximized (Stop restores the layout).
#[ui_callback]
fn fullscreen_changed(call: In<UiCallArgs>, mut screen: MessageWriter<FullscreenRequest>, mut status: Status) {
    let on = call.is_on().unwrap_or(false);
    screen.write(FullscreenRequest::new(on));
    status.show(if on { "Fullscreen: on" } else { "Fullscreen: off" });
}

#[ui_callback]
fn start_game(
    _call: In<UiCallArgs>,
    objects: SceneObjects,
    inputs: Query<&UiInputField>,
    dropdowns: Query<&UiDropdown>,
    sliders: Query<&UiSlider>,
    mut rotators: Query<&mut Rotator>,
    mut status: Status,
) {
    let name = objects.find("Player Name").and_then(|e| inputs.get(e).ok()).map_or("", |field| field.text.as_str());
    let Some(difficulty) = objects.find("Difficulty").and_then(|e| dropdowns.get(e).ok()) else { return };
    let volume = objects.find("Volume").and_then(|e| sliders.get(e).ok()).map_or(0.0, |slider| slider.value);
    let who = if name.is_empty() { "Player" } else { name };
    status.show(format!(
        "{who} starts on {} at {}% volume. Back returns to the menu.",
        option(difficulty, difficulty.value),
        (volume * 100.0) as i32
    ));
    // The cube spins faster on harder settings.
    if let Some(cube) = objects.find("Spinner")
        && let Ok(mut rotator) = rotators.get_mut(cube)
    {
        rotator.degrees_per_second = 45.0 * (difficulty.value + 1) as f32;
    }
}

/// The menu's status line (the object "Status"), also written to the Console.
#[derive(SystemParam)]
struct Status<'w, 's> {
    objects: SceneObjects<'w, 's>,
    texts: Query<'w, 's, &'static mut UiText>,
}

impl Status<'_, '_> {
    fn show(&mut self, text: impl Into<String>) {
        let text = text.into();
        info!("{text}");
        if let Some(status) = self.objects.find("Status")
            && let Ok(mut ui) = self.texts.get_mut(status)
        {
            ui.text = text;
        }
    }
}

/// A dropdown's option by index ("?" past the list).
fn option(dropdown: &UiDropdown, index: usize) -> &str {
    dropdown.options.get(index).map_or("?", String::as_str)
}
