//! Profiler tab: frame-time graph, per-phase CPU time, editor overhead,
//! world and asset counts, process CPU / memory.

use bevy::diagnostic::{DiagnosticsStore, SystemInformationDiagnosticsPlugin};
use bevy::ecs::resource::IsResource;
use bevy::prelude::*;
use bevy::camera::visibility::ViewVisibility;
use bevy_egui::egui;

use super::EditorUiState;
use crate::profiler::{FrameProfiler, HISTORY, Phase};

/// World statistics, refreshed twice a second (counting is not free on big worlds).
#[derive(Default, Clone)]
pub struct WorldStats {
    time: f64,
    entities: u32,
    resources: usize,
    archetypes: usize,
    tables: usize,
    component_types: usize,
    meshes: usize,
    materials: usize,
    images: usize,
    mesh_entities: usize,
    visible_meshes: usize,
    lights: usize,
    shadows: crate::profiler::ShadowCasters,
    active_cameras: usize,
    undo_steps: usize,
    undo_bytes: usize,
}

fn refresh_stats(world: &mut World, stats: &mut WorldStats) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    if now - stats.time < 0.5 {
        return;
    }
    stats.time = now;
    stats.entities = world.entities().count_spawned();
    stats.resources = world.query_filtered::<(), With<IsResource>>().iter(world).count();
    stats.archetypes = world.archetypes().len();
    stats.tables = world.storages().tables.len();
    stats.component_types = world.components().len();
    stats.meshes = world.get_resource::<Assets<Mesh>>().map_or(0, |a| a.len());
    stats.materials = world.get_resource::<Assets<StandardMaterial>>().map_or(0, |a| a.len());
    stats.images = world.get_resource::<Assets<Image>>().map_or(0, |a| a.len());
    let mut q = world.query::<(&Mesh3d, Option<&ViewVisibility>)>();
    let (mut total, mut visible) = (0, 0);
    for (_, vis) in q.iter(world) {
        total += 1;
        if vis.is_some_and(|v| v.get()) {
            visible += 1;
        }
    }
    stats.mesh_entities = total;
    stats.visible_meshes = visible;
    stats.lights = world.query::<&PointLight>().iter(world).count()
        + world.query::<&SpotLight>().iter(world).count()
        + world.query::<&DirectionalLight>().iter(world).count();
    stats.shadows = crate::profiler::shadow_casters(world);
    stats.active_cameras = world.query::<&Camera>().iter(world).filter(|c| c.is_active).count();
    if let Some(h) = world.get_resource::<crate::history::History>() {
        stats.undo_steps = h.undo_count() + h.redo_count();
        stats.undo_bytes = h.memory_bytes();
    }
}

pub fn profiler_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    refresh_stats(world, &mut s.profiler_stats);
    // Per-system timing stays on while this tab is drawn.
    crate::system_profiler::keep_alive(world, 1.5);
    let systems = world.resource::<crate::system_profiler::SystemTimes>().top(30);
    let index = super::code::index(world);
    if s.profiler_stats.time != s.profiler_passes_time {
        s.profiler_passes_time = s.profiler_stats.time;
        s.profiler_passes = crate::profiler::render_pass_timings(world);
    }
    let stats = s.profiler_stats.clone();
    let scripts = world.get_resource::<editor_runtime::script_debug::ScriptFrameTimes>().copied();
    let (cpu, mem) = {
        let d = world.get_resource::<DiagnosticsStore>();
        let get = |p| d.and_then(|d| d.get(p)).and_then(|d| d.smoothed());
        (
            get(&SystemInformationDiagnosticsPlugin::PROCESS_CPU_USAGE),
            get(&SystemInformationDiagnosticsPlugin::PROCESS_MEM_USAGE),
        )
    };
    let Some(mut prof) = world.get_resource_mut::<FrameProfiler>() else {
        ui.weak("Profiler not installed.");
        return;
    };
    let (avg, max, low) = prof.frame_stats();

    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("profiler_scroll").show(ui, |ui| {
        ui.horizontal(|ui| {
            let fps = if avg > 0.0 { 1000.0 / avg } else { 0.0 };
            ui.heading(format!("{fps:.0} FPS"));
            ui.label(format!("frame {avg:.2} ms · worst 1% {low:.2} ms · max {max:.2} ms"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if prof.paused { "▶ Resume" } else { "⏸ Freeze" };
                if ui.button(label).clicked() {
                    prof.paused = !prof.paused;
                }
            });
        });
        if cfg!(debug_assertions) {
            ui.colored_label(
                egui::Color32::from_rgb(230, 180, 80),
                "⚠ Debug build: numbers are much worse than a release build (cargo build --release).",
            );
        }

        frame_graph(ui, &prof.frame_ms, &prof.cpu_ms);
        ui.horizontal(|ui| {
            legend(ui, FRAME_COLOR, "frame time");
            legend(ui, CPU_COLOR, "main-world CPU");
            ui.weak("· lines at 16.7 ms (60 FPS) and 33.3 ms (30 FPS)");
        });

        ui.add_space(6.0);
        ui.strong("Where the frame goes (main world, smoothed)");
        let total: f32 = prof.phases.iter().map(|p| p.avg_ms).sum::<f32>() + prof.waiting.avg_ms;
        egui::Grid::new("phases").num_columns(4).striped(true).spacing([12.0, 3.0]).show(ui, |ui| {
            ui.weak("phase");
            ui.weak("avg ms");
            ui.weak("peak ms (1 s)");
            ui.weak("");
            ui.end_row();
            for phase in prof.phases.iter().filter(|p| !p.name.starts_with("ProfilerMark")) {
                phase_row(ui, phase, total);
            }
            phase_row(ui, &prof.waiting, total);
        });
        ui.weak(
            "Waiting = time outside the main schedule: rendering back-pressure (the render world runs in \
             parallel), vsync and window events. Mostly waiting means the GPU or vsync limits the frame rate.",
        );

        ui.add_space(6.0);
        systems_ui(ui, &systems, index.as_deref(), s);

        ui.add_space(6.0);
        render_passes_ui(ui, &s.profiler_passes);

        ui.add_space(6.0);
        let ui_ms = prof.editor_ui_ms.back().copied().unwrap_or(0.0);
        let ui_avg = if prof.editor_ui_ms.is_empty() {
            0.0
        } else {
            prof.editor_ui_ms.iter().sum::<f32>() / prof.editor_ui_ms.len() as f32
        };
        ui.horizontal(|ui| {
            ui.strong("Editor UI");
            ui.label(format!("{ui_avg:.2} ms avg ({ui_ms:.2} ms last frame)"));
            ui.weak("— the cost of drawing these panels (part of the PostUpdate-side egui pass).");
        });
        if !prof.editor_ui_parts.is_empty() {
            let parts: Vec<String> = prof.editor_ui_parts.iter().map(|(name, ms)| format!("{name} {ms:.2}")).collect();
            ui.weak(format!("    by part (ms): {}", parts.join(" · ")));
        }
        if let Some(t) = scripts.filter(|t| t.scripts > 0) {
            ui.horizontal(|ui| {
                ui.strong("Scripts");
                ui.label(format!(
                    "{:.2} ms: snapshot {:.2} · run {:.2} · apply {:.2}",
                    t.snapshot_ms + t.run_ms + t.apply_ms,
                    t.snapshot_ms,
                    t.run_ms,
                    t.apply_ms
                ));
                ui.weak(format!(
                    "— {} scripted objects; the snapshot covers {} objects scripts can read (last Play)",
                    t.scripts, t.entities
                ));
            });
        }

        ui.add_space(6.0);
        ui.columns(2, |cols| {
            cols[0].strong("World");
            egui::Grid::new("world_stats").num_columns(2).striped(true).show(&mut cols[0], |ui| {
                row(ui, "Entities", stats.entities.to_string());
                row(ui, "Resources", stats.resources.to_string());
                row(ui, "Archetypes", stats.archetypes.to_string());
                row(ui, "Tables", stats.tables.to_string());
                row(ui, "Component types", stats.component_types.to_string());
                // Scene text the steps keep beyond the current scene (unchanged objects are shared).
                row(ui, "Undo history", format!("{} steps, {:.1} MB", stats.undo_steps, stats.undo_bytes as f64 / 1e6));
            });
            cols[1].strong("Rendering & assets");
            egui::Grid::new("render_stats").num_columns(2).striped(true).show(&mut cols[1], |ui| {
                row(ui, "Mesh entities (visible)", format!("{} ({})", stats.mesh_entities, stats.visible_meshes));
                row(ui, "Lights", stats.lights.to_string());
                let sh = stats.shadows;
                ui.label("Shadow maps / frame");
                // Point lights are where shadow cost hides: 6 maps each.
                let mut text = egui::RichText::new(format!(
                    "{} ({} point ×6, {} spot, {} directional)",
                    sh.maps, sh.point, sh.spot, sh.directional
                ))
                .monospace();
                if sh.point * 6 > 24 {
                    text = text.color(egui::Color32::from_rgb(240, 180, 80));
                }
                ui.label(text).on_hover_text(
                    "Each shadow-casting point light renders 6 shadow maps a frame (a cube), a spot light 1, a \
                     directional light one per cascade (at most: lights out of view skip theirs). Turn \
                     shadow_maps_enabled off on small or decorative lights.",
                );
                ui.end_row();
                row(ui, "Active cameras", stats.active_cameras.to_string());
                row(ui, "Mesh assets", stats.meshes.to_string());
                row(ui, "Standard materials", stats.materials.to_string());
                row(ui, "Images", stats.images.to_string());
                if let Some(c) = cpu {
                    row(ui, "Process CPU", format!("{c:.0} %"));
                }
                if let Some(m) = mem {
                    row(ui, "Process memory", format!("{:.0} MB", m * 1024.0));
                }
            });
        });
    });
}

const FRAME_COLOR: egui::Color32 = egui::Color32::from_rgb(90, 170, 240);
const CPU_COLOR: egui::Color32 = egui::Color32::from_rgb(240, 170, 70);

fn legend(ui: &mut egui::Ui, color: egui::Color32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2.0, color);
    ui.weak(text);
}

fn frame_graph(ui: &mut egui::Ui, frame: &std::collections::VecDeque<f32>, cpu: &std::collections::VecDeque<f32>) {
    let height = 110.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, egui::Color32::from_gray(24));
    let max_ms = frame.iter().copied().fold(20.0f32, f32::max).min(200.0) * 1.1;
    let y = |ms: f32| rect.bottom() - (ms / max_ms).min(1.0) * rect.height();
    for (ms, label) in [(16.7, "16.7"), (33.3, "33.3")] {
        if ms < max_ms {
            let yy = y(ms);
            painter.line_segment(
                [egui::pos2(rect.left(), yy), egui::pos2(rect.right(), yy)],
                egui::Stroke::new(1.0f32, egui::Color32::from_gray(70)),
            );
            painter.text(
                egui::pos2(rect.left() + 3.0, yy - 1.0),
                egui::Align2::LEFT_BOTTOM,
                label,
                egui::FontId::monospace(10.0),
                egui::Color32::from_gray(120),
            );
        }
    }
    let dx = rect.width() / (HISTORY - 1) as f32;
    let line = |data: &std::collections::VecDeque<f32>, color: egui::Color32| {
        let offset = HISTORY - data.len();
        let points: Vec<egui::Pos2> = data
            .iter()
            .enumerate()
            .map(|(i, &ms)| egui::pos2(rect.left() + (offset + i) as f32 * dx, y(ms)))
            .collect();
        if points.len() > 1 {
            painter.add(egui::Shape::line(points, egui::Stroke::new(1.5f32, color)));
        }
    };
    line(cpu, CPU_COLOR);
    line(frame, FRAME_COLOR);
    if let Some(pos) = resp.hover_pos() {
        let i = ((pos.x - rect.left()) / dx).round() as isize - (HISTORY - frame.len()) as isize;
        if i >= 0 && (i as usize) < frame.len() {
            let i = i as usize;
            resp.on_hover_text(format!(
                "frame {:.2} ms · CPU {:.2} ms",
                frame[i],
                cpu.get(i).copied().unwrap_or(0.0)
            ));
        }
    }
}

/// The most expensive systems, with links to their code.
fn systems_ui(
    ui: &mut egui::Ui,
    rows: &[crate::system_profiler::SystemRow],
    index: Option<&crate::source_index::SourceIndex>,
    s: &mut EditorUiState,
) {
    ui.strong("Systems (smoothed ms per frame, all runs)");
    if !crate::system_profiler::SystemTimes::available() {
        ui.weak("No per-system data: this app's Bevy is built without its `trace` feature.");
        return;
    }
    if rows.is_empty() {
        ui.weak("Collecting…");
        return;
    }
    let total: f32 = rows.iter().filter(|r| !r.runs_others).map(|r| r.avg_ms).sum();
    egui::Grid::new("system_times").num_columns(5).striped(true).spacing([10.0, 3.0]).show(ui, |ui| {
        ui.weak("system");
        ui.weak("avg ms");
        ui.weak("peak ms (1 s)");
        ui.weak("runs");
        ui.weak("");
        ui.end_row();
        for r in rows {
            let short = short_system_name(&r.name);
            ui.horizontal(|ui| {
                // Jump to the system's fn in the Code tab.
                if let Some(index) = index
                    && let Some(f) = index.find_fn(&r.name)
                {
                    let (path, line) = (index.file(f).path.clone(), f.line as usize);
                    if ui.small_button("📄").on_hover_text(format!("{}:{line}", index.file(f).rel)).clicked() {
                        s.queue(move |w| super::code::request_open(w, path, line));
                    }
                }
                if r.runs_others {
                    ui.weak(format!("⤷ {short}"))
                        .on_hover_text(format!("{}\nRuns a schedule: its time includes the systems it runs.", r.name));
                } else {
                    ui.label(short).on_hover_text(&r.name);
                }
            });
            ui.monospace(format!("{:7.3}", r.avg_ms));
            ui.monospace(format!("{:7.3}", r.peak_ms));
            ui.monospace(r.runs.to_string());
            if r.runs_others {
                ui.weak("includes others");
            } else {
                let frac = if total > 0.0 { (r.avg_ms / total).clamp(0.0, 1.0) } else { 0.0 };
                ui.add(egui::ProgressBar::new(frac).desired_width(120.0));
            }
            ui.end_row();
        }
    });
    ui.weak("Bars: share of the listed systems. ⤷ rows run whole schedules (render world, fixed timestep…), so their time contains other rows. Includes render-world systems; timing runs only while this tab is open.");
}

/// `crate::module::fn` -> `module::fn` (generic arguments dropped).
fn short_system_name(name: &str) -> String {
    let base = name.split('<').next().unwrap_or(name);
    let parts: Vec<&str> = base.split("::").collect();
    let n = parts.len();
    if n >= 2 { format!("{}::{}", parts[n - 2], parts[n - 1]) } else { base.to_string() }
}

fn render_passes_ui(ui: &mut egui::Ui, passes: &[crate::profiler::RenderPassTiming]) {
    ui.strong("Render passes (render world, smoothed)");
    if passes.is_empty() {
        ui.weak("No render timings yet (they appear after a few frames).");
        return;
    }
    let gpu_total: f64 = passes.iter().filter_map(|p| p.gpu_ms).sum();
    egui::Grid::new("render_passes").num_columns(3).striped(true).spacing([12.0, 3.0]).show(ui, |ui| {
        ui.weak("pass");
        ui.weak("GPU ms");
        ui.weak("CPU ms");
        ui.end_row();
        for p in passes.iter().take(14) {
            ui.label(&p.pass);
            ui.monospace(p.gpu_ms.map_or("-".into(), |v| format!("{v:7.3}")));
            ui.monospace(p.cpu_ms.map_or("-".into(), |v| format!("{v:7.3}")));
            ui.end_row();
        }
    });
    if gpu_total > 0.0 {
        ui.weak(format!("GPU total ≈ {gpu_total:.2} ms per frame (sum of passes)."));
    }
}

fn phase_row(ui: &mut egui::Ui, phase: &Phase, total: f32) {
    ui.label(&phase.name);
    ui.monospace(format!("{:7.2}", phase.avg_ms));
    ui.monospace(format!("{:7.2}", phase.peak_ms));
    let frac = if total > 0.0 { (phase.avg_ms / total).clamp(0.0, 1.0) } else { 0.0 };
    ui.add(egui::ProgressBar::new(frac).desired_width(160.0).text(format!("{:.0} %", frac * 100.0)));
    ui.end_row();
}

fn row(ui: &mut egui::Ui, label: &str, value: String) {
    ui.label(label);
    ui.monospace(value);
    ui.end_row();
}
