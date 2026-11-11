// UI demo (scenes/ui_demo.scn.ron). Nothing in code wires the controls up:
// each control's event list in the Inspector (On Value Changed, On End Edit,
// On Click) names the Menu object and one of these functions. The Start
// button's list also hides the Menu and shows the Back button, with no code.

fn start() {
    status("Pick your settings, then press Start.");
}

fn name_entered(text) {
    if text == "" {
        status("No name yet.");
    } else {
        status(`Hello, ${text}!`);
    }
}

fn difficulty_changed(index) {
    let dd = find("Difficulty").get("UiDropdown");
    status(`Difficulty: ${dd.options[index]}`);
}

fn volume_changed(v) {
    status(`Volume: ${(v * 100.0).to_int()}%`);
}

fn fullscreen_changed(on) {
    // Unity's Screen.fullScreen: the built game's window; in the editor the
    // Game view is maximized (Stop restores the layout).
    set_fullscreen(on);
    status(if on { "Fullscreen: on" } else { "Fullscreen: off" });
}

fn start_game() {
    let name = find("Player Name").get("UiInputField").text;
    let dd = find("Difficulty").get("UiDropdown");
    let volume = find("Volume").get("UiSlider").value;
    let who = if name == "" { "Player" } else { name };
    status(`${who} starts on ${dd.options[dd.value]} at ${(volume * 100.0).to_int()}% volume. Back returns to the menu.`);
    // The cube spins faster on harder settings.
    find("Spinner").set("Rotator", #{ degrees_per_second: 45.0 * (dd.value + 1) });
}

fn status(text) {
    find("Status").set("UiText", #{ text: text });
    print(text);
}
