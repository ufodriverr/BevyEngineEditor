//! The Inspector for a data asset file (`*.asset.ron`, see
//! `editor_runtime::data_asset`): its type and its fields, edited in place,
//! like Unity's ScriptableObject Inspector. A change is written to the file
//! at once and reaches every component pointing at it (also while playing).

use super::*;
use bevy::asset::LoadState;
use bevy::reflect::ReflectFromReflect;
use editor_runtime::data_asset::{DataAsset, DataAssetHandles};

pub(super) fn data_asset_editor(ui: &mut egui::Ui, world: &mut World, rel: &str) {
    let server = world.resource::<AssetServer>().clone();
    let Some(handle) = world.resource_mut::<DataAssetHandles>().load(&server, rel) else { return };
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    // A copy to edit: the loaded value is written back only when a field changed.
    let copy = world.resource::<Assets<DataAsset>>().get(&handle).map(|a| {
        let registry = registry.read();
        let value = registry
            .get(a.value.as_any().type_id())
            .and_then(|r| r.data::<ReflectFromReflect>())
            .and_then(|f| f.from_reflect(a.value.as_partial_reflect()))
            .or_else(|| a.value.reflect_clone().ok());
        (a.type_path.clone(), value)
    });
    let Some((type_path, value)) = copy else {
        match server.load_state(&handle) {
            LoadState::Failed(err) => {
                ui.colored_label(egui::Color32::from_rgb(230, 110, 110), format!("Can't read it: {err}"));
                ui.weak("Fix the file in the Code tab; it loads again when saved.");
            }
            _ => {
                ui.weak("Loading…");
            }
        }
        return;
    };
    let short = editor_runtime::scene_format::short_path(&type_path).to_string();
    ui.label(egui::RichText::new(format!("📄 {short}")).strong()).on_hover_text(format!(
        "A data asset: a {type_path} saved as a file (Unity's ScriptableObject). Components point at it with a \
         DataRef<{short}> field; a change here is saved to the file at once and reaches them, also while playing."
    ));
    let Some(mut value) = value else {
        ui.weak("This type can't be copied for editing; change the file in the Code tab.");
        return;
    };
    let changed = {
        let registry = registry.read();
        ui.push_id(("data_asset", rel), |ui| bevy_inspector_egui::reflect_inspector::ui_for_value(value.as_partial_reflect_mut(), ui, &registry))
            .inner
    };
    if changed && let Err(e) = crate::data_asset_ops::write_value(world, rel, value) {
        crate::state::set_status(world, e);
    }
}
