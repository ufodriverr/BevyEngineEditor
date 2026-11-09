//! Window > Rendering > Lighting (Unity's Lighting window): the open
//! scene's Environment (sky, sun, environment lighting and reflections),
//! where fog lives, the reflection probes and Generate Lighting. Plus the
//! Inspector's extras for an Environment (open this window) and a
//! Reflection Probe (Bake / Render).
//!
//! Every edit writes the scene's `Environment` component, one undo step per
//! finished edit (`History::request_commit` waits for the mouse); the
//! runtime makes the sky's maps again from that change. Fog stays on each
//! camera's CameraEffects (Bevy's fog is per camera): this window links to
//! the primary camera instead of keeping a second copy.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::asset_field::{FileKind, file_kind};
use editor_runtime::lighting::probe::{CapturePurpose, ProbeCaptures, ProbeMode, ProbeRenderRequest, ReflectionProbe};
use editor_runtime::lighting::{
    AmbientSource, CubemapResolution, EnvironmentLighting, GenerationStatus, ReflectionSource, SkyKind, SunDisk,
};
use editor_runtime::{EditorOnly, Environment};

use super::{EditorTab, EditorUiState};
use crate::history::History;
use crate::lighting_ops::{self, ProbeBakes};
use crate::state::Selection;

pub fn lighting_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| body(ui, world, s));
}

fn body(ui: &mut egui::Ui, world: &mut World, _s: &mut EditorUiState) {
    let Some(env_entity) = lighting_ops::environment_entity(world) else {
        ui.label("This scene has no Environment object: its lighting settings live there.");
        if ui.button("Create Environment").clicked() {
            lighting_ops::ensure_environment(world);
            crate::history::commit(world, "Create Environment");
        }
        return;
    };
    let Some(before) = world.get::<Environment>(env_entity).cloned() else { return };
    let mut env = before.clone();
    let lights = directional_lights(world);

    egui::CollapsingHeader::new(egui::RichText::new("Environment").strong()).default_open(true).show(ui, |ui| {
        environment_section(ui, world, &mut env, &lights);
    });
    egui::CollapsingHeader::new(egui::RichText::new("Environment Lighting").strong()).default_open(true).show(ui, |ui| {
        ambient_section(ui, &mut env);
    });
    egui::CollapsingHeader::new(egui::RichText::new("Environment Reflections").strong()).default_open(true).show(ui, |ui| {
        reflections_section(ui, world, &mut env);
    });
    if env != before
        && let Some(mut target) = world.get_mut::<Environment>(env_entity)
    {
        *target = env.clone();
        world.resource_mut::<History>().request_commit("Edit Lighting");
    }

    egui::CollapsingHeader::new(egui::RichText::new("Fog").strong()).default_open(true).show(ui, |ui| fog_section(ui, world));
    egui::CollapsingHeader::new(egui::RichText::new("Scene View").strong()).default_open(true).show(ui, |ui| {
        let mut on = lighting_ops::scene_view_skybox(world);
        if ui.checkbox(&mut on, "Skybox").on_hover_text("Draw the sky behind the Scene view (its light applies either way)").changed() {
            lighting_ops::set_scene_view_skybox(world, on);
        }
    });
    egui::CollapsingHeader::new(egui::RichText::new("Reflection Probes").strong()).default_open(true).show(ui, |ui| probes_section(ui, world));
    ui.separator();
    generation_line(ui, world);
    ui.horizontal(|ui| {
        let baking = world.resource::<ProbeBakes>().running();
        let button = ui
            .add_enabled(baking == 0, egui::Button::new("Generate Lighting"))
            .on_hover_text("Make the sky's lighting again and bake every Baked reflection probe into assets/lighting/<scene>/");
        if button.clicked()
            && let Err(e) = lighting_ops::start_bake(world, None)
        {
            crate::state::set_status(world, format!("Generate Lighting: {e}"));
        }
        if baking > 0 {
            ui.spinner();
            ui.weak(format!("baking {baking} probe(s)"));
        }
    });
}

/// The scene's directional lights by name (for Sun Source).
fn directional_lights(world: &mut World) -> Vec<String> {
    let mut q = world.query_filtered::<&Name, (With<DirectionalLight>, Without<EditorOnly>)>();
    let mut names: Vec<String> = q.iter(world).map(|n| n.as_str().to_string()).collect();
    names.sort();
    names.dedup();
    names
}

/// A Bevy colour button (sRGB, no alpha).
fn color_button(ui: &mut egui::Ui, color: &mut Color) -> bool {
    let s = color.to_srgba();
    let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut rgba = [b(s.red), b(s.green), b(s.blue), 255];
    let changed = ui.color_edit_button_srgba_unmultiplied(&mut rgba).changed();
    if changed {
        *color = Color::srgb_u8(rgba[0], rgba[1], rgba[2]);
    }
    changed
}

fn row(ui: &mut egui::Ui, label: &str, hover: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.add_sized([150.0, 18.0], egui::Label::new(label)).on_hover_text(hover);
        add(ui);
    });
}

/// A path field with a picker of the project's files of one kind (the
/// list is read when the picker opens).
fn path_field(ui: &mut egui::Ui, world: &mut World, path: &mut String, accept: fn(&str) -> bool, what: &str) {
    ui.add(egui::TextEdit::singleline(path).desired_width(200.0).hint_text(what));
    ui.menu_button("📁", |ui| {
        let (_, files) = crate::quick_search::asset_files(world);
        let files: Vec<String> = files.into_iter().filter(|f| accept(f)).collect();
        if files.is_empty() {
            ui.weak("No matching files in assets/");
        }
        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
            for f in files {
                if ui.button(f.as_str()).clicked() {
                    *path = f;
                    ui.close();
                }
            }
        });
    })
    .response
    .on_hover_text(format!("Pick {what} from the project"));
}

fn is_image(path: &str) -> bool {
    file_kind(path) == FileKind::Image
}

fn is_cube_file(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p.ends_with(".ktx2")
}

fn sky_kind_label(kind: SkyKind) -> &'static str {
    match kind {
        SkyKind::None => "None (Solid Color)",
        SkyKind::Procedural => "Procedural",
        SkyKind::Cubemap => "Cubemap",
        SkyKind::Panoramic => "Panoramic",
        SkyKind::SixSided => "6 Sided",
    }
}

fn environment_section(ui: &mut egui::Ui, world: &mut World, env: &mut Environment, lights: &[String]) {
    row(ui, "Skybox", "What is drawn behind the scene (Unity's Skybox Material)", |ui| {
        egui::ComboBox::from_id_salt("lighting_sky_kind").selected_text(sky_kind_label(env.sky.kind)).show_ui(ui, |ui| {
            for kind in [SkyKind::None, SkyKind::Procedural, SkyKind::Cubemap, SkyKind::Panoramic, SkyKind::SixSided] {
                ui.selectable_value(&mut env.sky.kind, kind, sky_kind_label(kind));
            }
        });
    });
    ui.indent("sky_settings", |ui| match env.sky.kind {
        SkyKind::None => row(ui, "Background", "The camera's clear colour", |ui| {
            color_button(ui, &mut env.clear_color);
        }),
        SkyKind::Procedural => {
            let p = &mut env.sky.procedural;
            row(ui, "Sun", "The sun disk: none, a simple spot, or Unity's high quality disk", |ui| {
                egui::ComboBox::from_id_salt("lighting_sun_disk").selected_text(format!("{:?}", p.sun_disk)).show_ui(ui, |ui| {
                    for d in [SunDisk::None, SunDisk::Simple, SunDisk::HighQuality] {
                        ui.selectable_value(&mut p.sun_disk, d, format!("{d:?}"));
                    }
                });
            });
            row(ui, "Sun Size", "Size of the sun disk", |ui| {
                ui.add(egui::Slider::new(&mut p.sun_size, 0.0..=1.0));
            });
            row(ui, "Sun Size Convergence", "How sharp the High Quality disk's edge is", |ui| {
                ui.add(egui::Slider::new(&mut p.sun_size_convergence, 1.0..=10.0));
            });
            row(ui, "Atmosphere Thickness", "How much the air scatters light (0: black sky, 1: Earth)", |ui| {
                ui.add(egui::Slider::new(&mut p.atmosphere_thickness, 0.0..=5.0));
            });
            row(ui, "Sky Tint", "Tints the sky's scattering (mid grey: none)", |ui| {
                color_button(ui, &mut p.sky_tint);
            });
            row(ui, "Ground", "Colour under the horizon", |ui| {
                color_button(ui, &mut p.ground);
            });
            row(ui, "Exposure", "Brightness of the sky and ground", |ui| {
                ui.add(egui::Slider::new(&mut p.exposure, 0.0..=8.0));
            });
        }
        SkyKind::Cubemap | SkyKind::Panoramic => {
            let (label, what, accept): (&str, &str, fn(&str) -> bool) = if env.sky.kind == SkyKind::Cubemap {
                ("Cubemap", "a cube .ktx2", is_cube_file)
            } else {
                ("Panorama", "a 2:1 image (.hdr, .png, .jpg)", is_image)
            };
            row(ui, label, what, |ui| path_field(ui, world, &mut env.sky.texture, accept, what));
            texture_sky_settings(ui, env);
        }
        SkyKind::SixSided => {
            let names = ["Left (+X)", "Right (-X)", "Up (+Y)", "Down (-Y)", "Front (-Z)", "Back (+Z)"];
            let f = &mut env.sky.faces;
            let fields = [&mut f.left, &mut f.right, &mut f.up, &mut f.down, &mut f.front, &mut f.back];
            for (name, field) in names.into_iter().zip(fields) {
                row(ui, name, "Unity's 6 Sided face image (Front is where a Bevy camera looks, -Z)", |ui| {
                    path_field(ui, world, field, is_image, "an image")
                });
            }
            texture_sky_settings(ui, env);
        }
    });
    row(ui, "Sun Source", "The directional light that is the sun: the procedural sky draws its disk there", |ui| {
        let current = if env.sun.trim().is_empty() { "Auto (brightest)".to_string() } else { env.sun.clone() };
        egui::ComboBox::from_id_salt("lighting_sun").selected_text(current).show_ui(ui, |ui| {
            ui.selectable_value(&mut env.sun, String::new(), "Auto (brightest)");
            for name in lights {
                ui.selectable_value(&mut env.sun, name.clone(), name.as_str());
            }
        });
    });
}

fn texture_sky_settings(ui: &mut egui::Ui, env: &mut Environment) {
    row(ui, "Tint", "Multiplies the image (white: as it is)", |ui| {
        color_button(ui, &mut env.sky.tint);
    });
    row(ui, "Exposure", "Brightness of the image", |ui| {
        ui.add(egui::Slider::new(&mut env.sky.exposure, 0.0..=8.0));
    });
    row(ui, "Rotation", "Turns the sky round the up axis", |ui| {
        ui.add(egui::Slider::new(&mut env.sky.rotation, 0.0..=360.0).suffix("°"));
    });
}

fn ambient_section(ui: &mut egui::Ui, env: &mut Environment) {
    row(ui, "Source", "Where ambient light comes from", |ui| {
        egui::ComboBox::from_id_salt("lighting_ambient_source").selected_text(format!("{:?}", env.ambient_source)).show_ui(ui, |ui| {
            for s in [AmbientSource::Skybox, AmbientSource::Gradient, AmbientSource::Color] {
                ui.selectable_value(&mut env.ambient_source, s, format!("{s:?}"));
            }
        });
    });
    match env.ambient_source {
        AmbientSource::Skybox => {
            row(ui, "Intensity Multiplier", "How strongly the sky lights the scene", |ui| {
                ui.add(egui::Slider::new(&mut env.ambient_intensity, 0.0..=8.0));
            });
            if env.sky.kind == SkyKind::None {
                ui.colored_label(ui.visuals().warn_fg_color, "There is no sky: the Skybox source gives no ambient light.");
            }
        }
        AmbientSource::Gradient => {
            row(ui, "Sky Color", "Light from above", |ui| {
                color_button(ui, &mut env.ambient_gradient.sky);
            });
            row(ui, "Equator Color", "Light from the sides", |ui| {
                color_button(ui, &mut env.ambient_gradient.equator);
            });
            row(ui, "Ground Color", "Light from below", |ui| {
                color_button(ui, &mut env.ambient_gradient.ground);
            });
            row(ui, "Brightness (cd/m2)", "How bright the colours are", |ui| {
                ui.add(egui::DragValue::new(&mut env.ambient_brightness).range(0.0..=100000.0).speed(5.0));
            });
        }
        AmbientSource::Color => {
            row(ui, "Ambient Color", "Light from every direction", |ui| {
                color_button(ui, &mut env.ambient_color);
            });
            row(ui, "Brightness (cd/m2)", "How bright it is (Bevy's default is 80)", |ui| {
                ui.add(egui::DragValue::new(&mut env.ambient_brightness).range(0.0..=100000.0).speed(5.0));
            });
        }
    }
}

fn reflections_section(ui: &mut egui::Ui, world: &mut World, env: &mut Environment) {
    let r = &mut env.reflections;
    row(ui, "Source", "Skybox: the sky, filtered by roughness; Custom: a cube map file", |ui| {
        egui::ComboBox::from_id_salt("lighting_reflection_source").selected_text(format!("{:?}", r.source)).show_ui(ui, |ui| {
            for s in [ReflectionSource::Skybox, ReflectionSource::Custom] {
                ui.selectable_value(&mut r.source, s, format!("{s:?}"));
            }
        });
    });
    match r.source {
        ReflectionSource::Skybox => row(ui, "Resolution", "Face size of the filtered sky", |ui| {
            egui::ComboBox::from_id_salt("lighting_reflection_res").selected_text(r.resolution.pixels().to_string()).show_ui(ui, |ui| {
                for res in CubemapResolution::ALL {
                    ui.selectable_value(&mut r.resolution, res, res.pixels().to_string());
                }
            });
        }),
        ReflectionSource::Custom => row(ui, "Cubemap", "A filtered cube map (.ktx2 with roughness mips, e.g. a baked probe)", |ui| {
            path_field(ui, world, &mut r.cubemap, is_cube_file, "a cube .ktx2")
        }),
    }
    row(ui, "Intensity Multiplier", "How strong reflections of the environment are", |ui| {
        ui.add(egui::Slider::new(&mut r.intensity, 0.0..=1.0));
    });
}

fn fog_section(ui: &mut egui::Ui, world: &mut World) {
    ui.label("Fog is part of each camera's Camera Effects (Bevy's fog is per camera): mode, colour, start / end or density.");
    match lighting_ops::primary_camera(world) {
        Some(cam) => {
            let name = crate::ops::entity_label(world, cam);
            if ui.button(format!("Select {name}")).on_hover_text("Its Camera Effects card has the fog").clicked() {
                world.resource_mut::<Selection>().set(cam);
            }
        }
        None => {
            ui.weak("The scene has no primary game camera.");
        }
    }
}

fn probes_section(ui: &mut egui::Ui, world: &mut World) {
    let list = lighting_ops::probes(world);
    if list.is_empty() {
        ui.weak("No reflection probes: GameObject > Light > Reflection Probe adds one.");
        return;
    }
    egui::Grid::new("lighting_probes").num_columns(3).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
        for e in list {
            let name = crate::ops::entity_label(world, e);
            if ui.link(name.as_str()).on_hover_text("Select it").clicked() {
                world.resource_mut::<Selection>().set(e);
            }
            let mode = world.get::<ReflectionProbe>(e).map(|p| p.mode).unwrap_or_default();
            ui.label(format!("{mode:?}"));
            ui.label(probe_state(world, e));
            ui.end_row();
        }
    });
}

/// A probe's state in words.
fn probe_state(world: &World, e: Entity) -> String {
    if let Some(state) = world.resource::<ProbeBakes>().states.get(&e) {
        return state.label();
    }
    let Some(p) = world.get::<ReflectionProbe>(e) else { return String::new() };
    match p.mode {
        ProbeMode::Baked if p.is_baked() => format!("baked: {}", p.baked),
        ProbeMode::Baked => "not baked".into(),
        ProbeMode::Realtime if world.resource::<ProbeCaptures>().is_capturing(e) => "rendering...".into(),
        ProbeMode::Realtime => format!("realtime ({:?})", p.refresh),
    }
}

fn generation_line(ui: &mut egui::Ui, world: &World) {
    let lighting = world.resource::<EnvironmentLighting>();
    match (lighting.status(), &lighting.error) {
        (GenerationStatus::Running, _) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak("Making the sky's lighting...");
            });
        }
        (GenerationStatus::Waiting(paths), _) => {
            ui.weak(format!("Waiting for {} to load", paths.join(", ")));
        }
        (GenerationStatus::Idle, Some(e)) => {
            ui.colored_label(ui.visuals().error_fg_color, format!("Sky lighting: {e}"));
        }
        (GenerationStatus::Idle, None) => {
            ui.weak(match &lighting.maps {
                Some(m) => format!(
                    "Sky lighting up to date ({:.0} ms){}",
                    lighting.last_milliseconds,
                    if m.skybox.is_none() { ", no sky" } else { "" }
                ),
                None => "No sky lighting (no sky, flat ambient colour)".to_string(),
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Inspector extras
// ---------------------------------------------------------------------------

/// Under an Environment's card: where its settings are edited best.
pub fn environment_card(ui: &mut egui::Ui, s: &mut EditorUiState) {
    if ui.button("Open Lighting Window").on_hover_text("Window > Rendering > Lighting: sky, sun, ambient light, reflections").clicked() {
        s.open_tab(EditorTab::Lighting);
    }
}

/// Above a Reflection Probe's fields: Bake (Baked) or Render (Realtime) and its state.
pub fn probe_card(ui: &mut egui::Ui, world: &mut World, e: Entity) {
    let Some(probe) = world.get::<ReflectionProbe>(e).cloned() else { return };
    ui.horizontal(|ui| {
        match probe.mode {
            ProbeMode::Baked => {
                let running = world.resource::<ProbeBakes>().states.get(&e).is_some_and(|s| s.is_running());
                if ui
                    .add_enabled(!running, egui::Button::new("Bake"))
                    .on_hover_text("Render what the probe sees and save it into assets/lighting/<scene>/")
                    .clicked()
                    && let Err(err) = lighting_ops::start_bake(world, Some(vec![e]))
                {
                    crate::state::set_status(world, format!("Bake: {err}"));
                }
            }
            ProbeMode::Realtime => {
                if ui.button("Render").on_hover_text("Render what the probe sees now (scripts: probe_render)").clicked() {
                    world.write_message(ProbeRenderRequest { probe: e, purpose: CapturePurpose::Realtime });
                }
            }
        }
        ui.weak(probe_state(world, e));
    });
}
