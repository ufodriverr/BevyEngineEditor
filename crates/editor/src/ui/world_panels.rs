//! "Understand the game" panels: Systems (schedules and their systems, in run
//! order), Resources (with live values when reflected), States and component
//! statistics.

use std::any::TypeId;
use std::collections::BTreeMap;

use bevy::ecs::component::ComponentId;
use bevy::prelude::*;
use bevy_egui::egui;

use super::EditorUiState;
use crate::ops::short_type_name;

pub struct WorldPanelsState {
    pub system_search: String,
    pub hide_engine: bool,
    pub resource_search: String,
    pub hide_engine_resources: bool,
}

impl Default for WorldPanelsState {
    /// The engine's own systems and resources start hidden (hundreds of them).
    fn default() -> Self {
        Self { system_search: String::new(), hide_engine: true, resource_search: String::new(), hide_engine_resources: true }
    }
}

/// Resources that are set in Project Settings (they show a link there): the
/// type path's start and the category.
const SETTINGS_RESOURCES: &[(&str, super::project_settings_tab::SettingsCategory)] = &[
    ("avian3d::dynamics::integrator::Gravity", super::project_settings_tab::SettingsCategory::Physics),
    ("bevy_time::time::Time<bevy_time::fixed::Fixed>", super::project_settings_tab::SettingsCategory::Time),
    ("bevy_audio::volume::GlobalVolume", super::project_settings_tab::SettingsCategory::Audio),
];

/// Snapshot of every schedule's systems, refreshed every 2 s from `First`
/// and `Last` (a schedule can't be inspected while it is running). An
/// interval because nothing tells when systems are added: Bevy marks
/// `Schedules` changed every frame (running a schedule takes it out and puts
/// it back), and plugins or game code may add systems at any time.
#[derive(Resource, Default, Clone)]
pub struct ScheduleInfo {
    pub schedules: BTreeMap<String, Vec<String>>,
    pub last_update: f64,
}

/// Engine-side code: Bevy, the editor and its libraries (physics, UI,
/// scripting), Rust's own types. The game's code is the rest.
pub fn is_engine_name(name: &str) -> bool {
    const ENGINE: &[&str] =
        &["bevy_", "editor", "egui", "transform_gizmo", "avian3d", "parry3d", "rhai", "core::", "alloc::", "std::"];
    let n = name.trim_start_matches('<');
    ENGINE.iter().any(|p| n.starts_with(p))
}

/// Exclusive system (First and Last): record systems of all non-running schedules.
pub fn capture_schedules(world: &mut World) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    {
        let info = world.resource::<ScheduleInfo>();
        if !info.schedules.is_empty() && now - info.last_update < 2.0 {
            return;
        }
    }
    let mut found: Vec<(String, Vec<String>)> = Vec::new();
    if let Some(schedules) = world.get_resource::<Schedules>() {
        for (label, schedule) in schedules.iter() {
            let name = format!("{label:?}");
            let systems: Vec<String> = match schedule.systems() {
                Ok(iter) => iter.map(|(_, sys)| sys.name().to_string()).collect(),
                Err(_) => continue,
            };
            found.push((name, systems));
        }
    }
    let mut info = world.resource_mut::<ScheduleInfo>();
    for (k, v) in found {
        info.schedules.insert(k, v);
    }
    info.last_update = now;
}

const MAIN_ORDER: &[&str] = &[
    "PreStartup",
    "Startup",
    "PostStartup",
    "First",
    "PreUpdate",
    "StateTransition",
    "RunFixedMainLoop",
    "FixedFirst",
    "FixedPreUpdate",
    "FixedUpdate",
    "FixedPostUpdate",
    "FixedLast",
    "Update",
    "SpawnScene",
    "PostUpdate",
    "Last",
];

pub fn systems_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let st = &mut s.world_panels;
    ui.weak(
        "Systems are the code that runs every frame (what Update() is in a Unity script, kept apart from the data). \
         Each schedule runs top to bottom, in this order; 📄 opens a system's code, ⚙ where it is added.",
    );
    ui.horizontal(|ui| {
        ui.checkbox(&mut st.hide_engine, "Hide engine systems").on_hover_text("Bevy's and the plugins' own systems");
        ui.add(egui::TextEdit::singleline(&mut st.system_search).hint_text("🔍 Filter systems").desired_width(f32::INFINITY));
    });
    ui.separator();
    let info = world.resource::<ScheduleInfo>().clone();
    let search = st.system_search.to_lowercase();
    let mut names: Vec<&String> = info.schedules.keys().collect();
    names.sort_by_key(|n| MAIN_ORDER.iter().position(|m| m == n).unwrap_or(usize::MAX - 1));
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("systems_scroll").show(ui, |ui| {
        for name in names {
            let systems = &info.schedules[name];
            let shown: Vec<(usize, &String)> = systems
                .iter()
                .enumerate()
                .filter(|(_, n)| !st.hide_engine || !is_engine_name(n))
                .filter(|(_, n)| search.is_empty() || n.to_lowercase().contains(&search))
                .collect();
            if shown.is_empty() && (st.hide_engine || !search.is_empty()) {
                continue;
            }
            let header = format!("{name}  ({} shown / {} total)", shown.len(), systems.len());
            egui::CollapsingHeader::new(egui::RichText::new(header).strong())
                .id_salt(("sched", name))
                .default_open(!search.is_empty() || name == "Update" || name == "FixedUpdate")
                .show(ui, |ui| {
                    // Group by module path (≈ plugin / file).
                    let mut groups: BTreeMap<String, Vec<(usize, &String)>> = BTreeMap::new();
                    for (i, n) in shown {
                        let module = n.rsplit_once("::").map(|(m, _)| m.to_string()).unwrap_or_default();
                        groups.entry(module).or_default().push((i, n));
                    }
                    for (module, items) in groups {
                        ui.label(egui::RichText::new(if module.is_empty() { "(no module)".into() } else { module }).weak());
                        for (i, n) in items {
                            ui.horizontal(|ui| {
                                ui.add_space(12.0);
                                ui.monospace(format!("{i:>3}"));
                                ui.label(short_type_name(n)).on_hover_text(n.as_str());
                                super::code::system_links(ui, world, n);
                            });
                        }
                    }
                });
        }
    });
}

pub fn resources_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let st = &mut s.world_panels;
    let mut open_settings: Option<super::project_settings_tab::SettingsCategory> = None;
    ui.horizontal_wrapped(|ui| {
        ui.weak(
            "Resources are the world's global data, one of each (the game's score, the engine's clock and gravity). \
             These are live values: an edit works at once and is not saved. Project-wide settings are kept in",
        );
        if ui.link("Project Settings").clicked() {
            open_settings = Some(super::project_settings_tab::SettingsCategory::Player);
        }
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut st.hide_engine_resources, "Hide engine resources").on_hover_text("Bevy's and the plugins' own resources");
        ui.add(egui::TextEdit::singleline(&mut st.resource_search).hint_text("🔍 Filter").desired_width(f32::INFINITY));
    });
    ui.separator();
    let search = st.resource_search.to_lowercase();
    let hide_engine = st.hide_engine_resources;

    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let mut resources: Vec<(ComponentId, String, Option<TypeId>, usize)> = world
        .iter_resources()
        .map(|(info, _)| (info.id(), info.name().to_string(), info.type_id(), info.layout().size()))
        .collect();
    resources.sort_by(|a, b| short_type_name(&a.1).cmp(&short_type_name(&b.1)));
    let (states, others): (Vec<_>, Vec<_>) =
        resources.into_iter().partition(|r| short_type_name(&r.1).starts_with("State<"));

    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("resources_scroll").show(ui, |ui| {
        if !states.is_empty() {
            ui.label(egui::RichText::new("States").strong());
            for (_, name, type_id, _) in &states {
                if hide_engine && is_engine_name(name.trim_start_matches("bevy_state::state::resources::State<")) {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.label(short_type_name(name));
                    super::code::type_link(ui, world, name);
                    if let Some(t) = type_id {
                        let value = crate::remote::resource_debug_string(world, *t);
                        ui.monospace(value.unwrap_or_else(|| "(not reflected)".into()));
                    }
                });
            }
            ui.separator();
        }
        ui.label(egui::RichText::new("Resources").strong());
        let reg = registry.read();
        for (cid, name, type_id, size) in others {
            let settings = SETTINGS_RESOURCES.iter().any(|(path, _)| name.starts_with(path));
            // Project settings stay in sight (with their link) even among the engine's.
            if hide_engine && is_engine_name(&name) && !settings {
                continue;
            }
            let short = short_type_name(&name);
            if !search.is_empty() && !name.to_lowercase().contains(&search) {
                continue;
            }
            let reflected = type_id.and_then(|t| reg.get(t)).is_some_and(|r| r.data::<ReflectComponent>().is_some());
            let title = if reflected { egui::RichText::new(&short) } else { egui::RichText::new(&short).weak() };
            egui::CollapsingHeader::new(title).id_salt(("res", cid.index())).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.weak(&name);
                    super::code::type_link(ui, world, &name);
                    super::inspector::uses_button(ui, world, &name);
                });
                if let Some((_, category)) = SETTINGS_RESOURCES.iter().find(|(path, _)| name.starts_with(path)) {
                    ui.horizontal(|ui| {
                        ui.weak("Set for the project in");
                        if ui.link(format!("Project Settings ▸ {}", category.label())).clicked() {
                            open_settings = Some(*category);
                        }
                        ui.weak("(an edit here lasts until the editor restarts)");
                    });
                }
                match (reflected, type_id) {
                    (true, Some(t)) => {
                        bevy_inspector_egui::bevy_inspector::by_type_id::ui_for_resource(world, t, ui, &short, &reg);
                    }
                    _ => {
                        ui.weak(format!("Not reflected ({size} bytes)."));
                    }
                }
            });
        }
        ui.separator();
        component_stats(ui, world, hide_engine, &search);
    });
    if let Some(category) = open_settings {
        super::project_settings_tab::open(s, world, Some(category));
    }
}

fn component_stats(ui: &mut egui::Ui, world: &mut World, hide_engine: bool, search: &str) {
    egui::CollapsingHeader::new(egui::RichText::new("Component usage (entities per component)").strong())
        .id_salt("component_stats")
        .show(ui, |ui| {
            let mut counts: BTreeMap<ComponentId, usize> = BTreeMap::new();
            for archetype in world.archetypes().iter() {
                let n = archetype.len() as usize;
                if n == 0 {
                    continue;
                }
                for cid in archetype.components().iter() {
                    *counts.entry(*cid).or_default() += n;
                }
            }
            let mut rows: Vec<(String, usize)> = counts
                .into_iter()
                .filter_map(|(cid, n)| world.components().get_info(cid).map(|i| (i.name().to_string(), n)))
                .filter(|(name, _)| !hide_engine || !is_engine_name(name))
                .filter(|(name, _)| search.is_empty() || name.to_lowercase().contains(search))
                .collect();
            rows.sort_by(|a, b| b.1.cmp(&a.1));
            egui::Grid::new("comp_stats_grid").striped(true).num_columns(2).show(ui, |ui| {
                for (name, n) in rows.into_iter().take(400) {
                    ui.label(short_type_name(&name)).on_hover_text(&name);
                    ui.monospace(n.to_string());
                    ui.end_row();
                }
            });
        });
}
