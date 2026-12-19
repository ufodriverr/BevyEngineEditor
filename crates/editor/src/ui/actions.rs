//! Actions shared by menus, shortcuts, panels and the command table: duplicate,
//! delete, frame, select all, new / open / save scene, exit.

use super::*;

pub fn run_and_report(world: &mut World, f: fn(&mut World) -> Result<String, String>) {
    match f(world) {
        Ok(label) => crate::state::set_status(world, label),
        Err(e) => crate::state::set_status(world, e),
    }
}

pub fn duplicate_selection(world: &mut World) {
    let sel = world.resource::<Selection>().entities.clone();
    if sel.is_empty() {
        return;
    }
    match ops::duplicate(world, &sel) {
        Ok(copies) => {
            world.resource_mut::<Selection>().entities = copies;
            crate::history::commit(world, "Duplicate");
        }
        Err(e) => crate::state::set_status(world, e),
    }
}

pub fn delete_selection(world: &mut World) {
    let sel = world.resource::<Selection>().entities.clone();
    if sel.is_empty() {
        return;
    }
    let n = ops::delete_entities(world, &sel);
    crate::history::commit(world, "Delete");
    crate::state::set_status(world, format!("Deleted {n} object(s)"));
}

pub fn frame_selection(world: &mut World) {
    let sel = world.resource::<Selection>().entities.clone();
    ops::frame_entities(world, &sel);
}

pub fn select_all(world: &mut World) {
    let all = if world.resource::<EditorState>().mode.is_standalone() {
        editor_runtime::scene::collect_scene_entities(world)
    } else {
        Vec::new()
    };
    world.resource_mut::<Selection>().entities = all;
}

pub(super) fn suggested_scene_name(world: &World) -> String {
    world.resource::<EditorState>().scene_asset_path().unwrap_or_else(|| "scenes/new_scene.scn.ron".into())
}

pub(super) fn save_scene_or_ask(world: &mut World) {
    if world.resource::<EditorState>().scene_path.is_some() {
        if let Err(e) = crate::project_ops::save_scene(world) {
            crate::state::set_status(world, format!("Save failed: {e}"));
        }
    } else {
        let name = suggested_scene_name(world);
        world.resource_mut::<EditorUiState>().dialog = Dialog::SaveSceneAs { name };
    }
}

pub(super) fn request_new_scene(world: &mut World) {
    // Prefab Mode closes first (it may ask about the prefab's changes).
    if super::prefab_stage::leave_first(world, super::prefab_stage::AfterLeave::NewScene) {
        return;
    }
    if world.resource::<History>().is_dirty() {
        world.resource_mut::<EditorUiState>().dialog =
            Dialog::ConfirmDiscard { then: PendingAfterConfirm::NewScene };
    } else {
        crate::project_ops::new_scene(world);
    }
}

pub fn request_open_scene(world: &mut World, path: PathBuf) {
    if super::prefab_stage::leave_first(world, super::prefab_stage::AfterLeave::OpenScene(path.clone())) {
        return;
    }
    if world.resource::<History>().is_dirty() {
        world.resource_mut::<EditorUiState>().dialog =
            Dialog::ConfirmDiscard { then: PendingAfterConfirm::OpenScene(path) };
    } else if let Err(e) = crate::project_ops::open_scene(world, &path) {
        crate::state::set_status(world, format!("Open failed: {e}"));
    }
}

/// `editor.open_project` (and a new game made with `editor.new_game`): ask
/// about unsaved changes, then restart on `dir`. `Err`: why it can't.
pub fn request_open_project(world: &mut World, dir: PathBuf) -> Result<(), String> {
    if crate::playmode::sim_state(world) != editor_runtime::SimulationState::Editing {
        return Err("Stop Play mode first.".into());
    }
    if !dir.join(editor_runtime::project::PROJECT_FILE).is_file() {
        return Err(format!("{} has no {}: not a project folder.", dir.display(), editor_runtime::project::PROJECT_FILE));
    }
    if super::prefab_stage::leave_first(world, super::prefab_stage::AfterLeave::OpenProject(dir.clone())) {
        return Ok(());
    }
    if world.resource::<History>().is_dirty() {
        world.resource_mut::<EditorUiState>().dialog = Dialog::ConfirmDiscard { then: PendingAfterConfirm::OpenProject(dir) };
        return Ok(());
    }
    crate::project_ops::switch_project(world, &dir).map(|_| ())
}

pub fn request_exit(world: &mut World) {
    if super::prefab_stage::leave_first(world, super::prefab_stage::AfterLeave::Exit) {
        return;
    }
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    if standalone && world.resource::<History>().is_dirty() {
        world.resource_mut::<EditorUiState>().dialog = Dialog::ConfirmDiscard { then: PendingAfterConfirm::Exit };
    } else {
        crate::playmode::exit_editor(world, AppExit::Success);
    }
}

/// File > New Project… / Open Project…: the Project Hub replaces this editor
/// (on `page`). Unsaved changes are asked about as when the window closes;
/// Cancel leaves everything as it was.
pub fn request_switch_project(world: &mut World, page: crate::project_hub::HubPage) {
    // Without the launcher nothing could happen after the questions.
    if crate::project_hub::launcher(crate::project_hub::is_stock(world)).is_none() {
        crate::state::set_status(world, crate::project_hub::NO_LAUNCHER);
        return;
    }
    if super::prefab_stage::leave_first(world, super::prefab_stage::AfterLeave::SwitchProject(page)) {
        return;
    }
    if world.resource::<History>().is_dirty() {
        world.resource_mut::<EditorUiState>().dialog = Dialog::ConfirmDiscard { then: PendingAfterConfirm::SwitchProject(page) };
    } else {
        crate::project_hub::switch_to_hub(world, page);
    }
}

/// Convert a Bevy color to egui.
pub fn to_egui_color(c: Color) -> egui::Color32 {
    let s = c.to_srgba();
    egui::Color32::from_rgba_unmultiplied(
        (s.red * 255.0) as u8,
        (s.green * 255.0) as u8,
        (s.blue * 255.0) as u8,
        (s.alpha * 255.0) as u8,
    )
}
