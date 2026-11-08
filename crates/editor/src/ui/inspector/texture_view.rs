//! The Inspector for an image (PNG / JPEG), like Unity's texture Import
//! Settings: Texture Type, sRGB, alpha, Advanced (Read/Write, mip maps),
//! Wrap / Filter Mode, Aniso Level and the Default platform box with Max
//! Size; edits wait for Apply (Revert drops them). Settings Bevy can't
//! honour are shown greyed out with the reason on hover. The preview pane
//! at the bottom (with a splitter) shows the image with its applied
//! settings, RGB / R / G / B / A buttons and the loaded size and format.
//! Storage and loading: `editor_runtime::texture_import`; Apply and the
//! API: `crate::texture_settings`.

use super::*;
use crate::texture_preview::{self, PreviewChannel, PreviewView};
use crate::texture_settings::{self, TexturePage};
use editor_runtime::texture_import::{AlphaSource, FilterMode, MAX_ANISO, MAX_SIZES, TextureImportSettings, TextureType, WrapMode};

const ERROR: egui::Color32 = egui::Color32::from_rgb(230, 110, 110);
const WARNING: egui::Color32 = egui::Color32::from_rgb(230, 180, 90);
const DEFAULT_PREVIEW_HEIGHT: f32 = 260.0;
const MIN_PREVIEW_HEIGHT: f32 = 90.0;
/// Room the settings keep above the preview.
const MIN_SETTINGS_HEIGHT: f32 = 160.0;

/// Unity's other texture types, listed greyed out with the reason.
const OTHER_TYPES: &[(&str, &str)] = &[
    ("Editor GUI and Legacy GUI", "Unity's IMGUI type; UI images here use Default or Sprite"),
    ("Cursor", "Any image can be a cursor; use Default"),
    ("Cookie", "Light cookies are not wired up in this editor"),
    ("Lightmap", "No lightmap baking here; Bevy's Lightmap component takes a Default texture with sRGB off"),
    ("Directional Lightmap", "No lightmap baking here"),
    ("Shadowmask", "No lightmap baking here"),
    ("Single Channel", "Bevy samples one-channel textures as red only (no channel swizzle), so materials would show red"),
];

/// The preview pane's height (kept from image to image).
#[derive(Resource)]
struct TexturePane {
    preview_height: f32,
}

impl Default for TexturePane {
    fn default() -> Self {
        Self { preview_height: DEFAULT_PREVIEW_HEIGHT }
    }
}

/// The Inspector for the image `rel` (relative to assets/).
pub(super) fn texture_inspector(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    texture_settings::page_for(world, rel);
    let applied = match texture_settings::applied(world, rel) {
        Ok(a) => a,
        Err(e) => {
            ui.colored_label(ERROR, e);
            return;
        }
    };
    let name = std::path::Path::new(rel).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let height = world.get_resource_or_insert_with(TexturePane::default).preview_height;
    let max_height = (ui.available_height() - MIN_SETTINGS_HEIGHT).max(MIN_PREVIEW_HEIGHT);
    let height = height.clamp(MIN_PREVIEW_HEIGHT, max_height);
    egui::Panel::bottom("texture_preview_pane")
        .resizable(false)
        .exact_size(height)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show_inside(ui, |ui| preview_pane(ui, world, rel, &name, &applied.settings, max_height));
    egui::CentralPanel::no_frame().show_inside(ui, |ui| {
        ui.label(egui::RichText::new(format!("{} {name} Import Settings", crate::ui::assets::file_icon(rel, false))).strong().size(15.0));
        let size = crate::project_ops::assets_dir(world).ok().and_then(|d| std::fs::metadata(d.join(rel)).ok()).map_or(0, |m| m.len());
        ui.weak(format!("{rel} · {} KB", size / 1024 + 1));
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("texture_inspector_scroll").show(ui, |ui| {
            if let Some(err) = &applied.error {
                ui.colored_label(ERROR, format!("The .meta file can't be read: {err}. Bevy can't load the image until it is fixed; Apply writes a new one."));
            }
            settings_ui(ui, world, rel, &applied.settings);
            notes(ui, world, rel, &applied);
            revert_apply(ui, world, s, rel);
            ui.add_space(6.0);
            ui.separator();
            file_buttons(ui, world, rel);
        });
    });
}

/// The settings shown: the pending edit, else the applied ones.
fn shown(world: &World, applied: &TextureImportSettings) -> TextureImportSettings {
    world.resource::<TexturePage>().pending.clone().unwrap_or_else(|| applied.clone())
}

/// A greyed-out row: Unity has it, Bevy can't do it.
fn unsupported_row(ui: &mut egui::Ui, label: &str, value: &str, why: &str) {
    ui.add_enabled(false, egui::Label::new(label)).on_disabled_hover_text(why);
    ui.add_enabled(false, egui::Button::new(value)).on_disabled_hover_text(why);
    ui.end_row();
}

/// A Unity-style row: the label, then a checkbox named after it (for the API's ui_find).
fn check_row(ui: &mut egui::Ui, label: &str, value: &mut bool, enabled: bool, hover: &str) {
    ui.add_enabled(enabled, egui::Label::new(label)).on_hover_text(hover).on_disabled_hover_text(hover);
    let r = ui.add_enabled(enabled, egui::Checkbox::new(value, ""));
    let now = *value;
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, now, label));
    let _ = r.on_hover_text(hover).on_disabled_hover_text(hover);
    ui.end_row();
}

fn settings_ui(ui: &mut egui::Ui, world: &mut World, rel: &str, applied: &TextureImportSettings) {
    let before = shown(world, applied);
    let mut edited = before.clone();
    let mut per_axis = world.resource::<TexturePage>().per_axis;

    egui::Grid::new(("texture_main_grid", rel)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
        ui.label("Texture Type").on_hover_text("What the texture is for; picking one takes Unity's defaults for it");
        let mut picked = edited.texture_type;
        egui::ComboBox::from_id_salt(("texture_type", rel)).selected_text(picked.label()).width(180.0).show_ui(ui, |ui| {
            for t in TextureType::ALL {
                ui.selectable_value(&mut picked, t, t.label());
            }
            ui.separator();
            for (label, why) in OTHER_TYPES {
                ui.add_enabled(false, egui::Button::selectable(false, *label)).on_disabled_hover_text(*why);
            }
        });
        if picked != edited.texture_type {
            edited.set_texture_type(picked);
        }
        ui.end_row();
        unsupported_row(ui, "Texture Shape", "2D", "2D only: Cube and 2D Array need a layout Bevy's loader reads from KTX2 / DDS files");
    });
    ui.add_space(4.0);
    egui::Grid::new(("texture_color_grid", rel)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
        if edited.texture_type == TextureType::NormalMap {
            check_row(ui, "sRGB (Color Texture)", &mut false, false, "A normal map is always linear (no sRGB), as in Unity");
        } else {
            check_row(ui, "sRGB (Color Texture)", &mut edited.srgb, true, "Colour data stored in sRGB (albedo, UI). Off for data textures (masks, roughness)");
        }
        ui.label("Alpha Source").on_hover_text("Where the alpha channel comes from");
        egui::ComboBox::from_id_salt(("alpha_source", rel)).selected_text(edited.alpha_source.label()).width(180.0).show_ui(ui, |ui| {
            for a in AlphaSource::ALL {
                ui.selectable_value(&mut edited.alpha_source, a, a.label());
            }
        });
        ui.end_row();
        let has_alpha = edited.alpha_source != AlphaSource::None;
        check_row(
            ui,
            "Alpha Is Transparency",
            &mut edited.alpha_is_transparency,
            has_alpha,
            "Fill fully transparent pixels with the colour of their nearest visible pixel, so filtering and mip maps don't bleed dark edges",
        );
    });

    egui::CollapsingHeader::new("Advanced").id_salt(("texture_advanced", rel)).default_open(true).show(ui, |ui| {
        egui::Grid::new(("texture_advanced_grid", rel)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
            unsupported_row(ui, "Non Power of 2", "None", "Bevy keeps the image's own size; wgpu needs no power of two");
            check_row(
                ui,
                "Read/Write Enabled",
                &mut edited.read_write,
                true,
                "Keep the pixels on the CPU after upload (Bevy's MAIN_WORLD asset usage), for code that reads them. Off saves memory",
            );
            unsupported_row(ui, "Streaming Mip Maps", "Off", "Bevy has no texture streaming");
            check_row(
                ui,
                "Generate Mip Maps",
                &mut edited.generate_mip_maps,
                true,
                "Smaller copies for distant / small use, made at load (box filtered; normal maps renormalised)",
            );
            if edited.generate_mip_maps {
                unsupported_row(ui, "    Mip Map Filtering", "Box", "Mip maps are box filtered (area average), in linear light for sRGB");
                unsupported_row(ui, "    Border Mip Maps", "Off", "Not implemented");
                unsupported_row(ui, "    Mip Maps Preserve Coverage", "Off", "Not implemented");
                unsupported_row(ui, "    Fadeout Mip Maps", "Off", "Not implemented");
            }
        });
    });

    egui::Grid::new(("texture_sampler_grid", rel)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
        ui.label("Wrap Mode").on_hover_text("What the texture does outside 0..1 UVs");
        let common = texture_settings::common_wrap(&edited).filter(|_| !per_axis);
        let text = common.map_or("Per-axis", WrapMode::label);
        egui::ComboBox::from_id_salt(("wrap_mode", rel)).selected_text(text).width(180.0).show_ui(ui, |ui| {
            for w in WrapMode::ALL {
                if ui.add(egui::Button::selectable(common == Some(w), w.label())).clicked() {
                    edited.wrap_u = w;
                    edited.wrap_v = w;
                    per_axis = false;
                }
            }
            ui.add_enabled(false, egui::Button::selectable(false, "Mirror Once")).on_disabled_hover_text("wgpu has no mirror-once address mode");
            if ui.add(egui::Button::selectable(common.is_none(), "Per-axis")).clicked() {
                per_axis = true;
            }
        });
        ui.end_row();
        if per_axis || texture_settings::common_wrap(&edited).is_none() {
            for (label, value) in [("    U axis", &mut edited.wrap_u), ("    V axis", &mut edited.wrap_v)] {
                ui.label(label);
                egui::ComboBox::from_id_salt(("wrap_axis", label, rel)).selected_text(value.label()).width(180.0).show_ui(ui, |ui| {
                    for w in WrapMode::ALL {
                        ui.selectable_value(value, w, w.label());
                    }
                });
                ui.end_row();
            }
            unsupported_row(ui, "    W axis", "Same as U", "A 2D texture has no W axis");
        }
        ui.label("Filter Mode").on_hover_text("How texels are blended when the texture is scaled");
        egui::ComboBox::from_id_salt(("filter_mode", rel)).selected_text(edited.filter_mode.label()).width(180.0).show_ui(ui, |ui| {
            for f in FilterMode::ALL {
                ui.selectable_value(&mut edited.filter_mode, f, f.label());
            }
        });
        ui.end_row();
        let trilinear = edited.filter_mode == FilterMode::Trilinear;
        let why = if trilinear {
            "Sharper textures at grazing angles (1 = off)"
        } else {
            "Bevy (wgpu) allows anisotropic filtering only when every filter is linear: pick Trilinear"
        };
        ui.add_enabled(trilinear, egui::Label::new("Aniso Level")).on_hover_text(why).on_disabled_hover_text(why);
        ui.add_enabled(trilinear, egui::Slider::new(&mut edited.aniso_level, 1..=MAX_ANISO)).on_hover_text(why).on_disabled_hover_text(why);
        ui.end_row();
    });

    ui.add_space(6.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("Default").strong()).on_hover_text("Every platform (Bevy has no per-platform overrides)");
        });
        egui::Grid::new(("texture_platform_grid", rel)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
            ui.label("Max Size").on_hover_text("Longest side after import; larger images are downscaled when they load (editor and game)");
            egui::ComboBox::from_id_salt(("max_size", rel)).selected_text(edited.max_size.to_string()).width(120.0).show_ui(ui, |ui| {
                for m in MAX_SIZES {
                    ui.selectable_value(&mut edited.max_size, m, m.to_string());
                }
            });
            ui.end_row();
            unsupported_row(ui, "Resize Algorithm", "Area average", "Max Size downscales by area average (in linear light for sRGB)");
            let why = "Bevy decodes PNG / JPEG to uncompressed RGBA8 and has no compressor at load time; use KTX2 files for GPU-compressed textures";
            unsupported_row(ui, "Format", "RGBA 8-bit", why);
            unsupported_row(ui, "Compression", "None", why);
            unsupported_row(ui, "Use Crunch Compression", "Off", why);
        });
        ui.weak("Greyed out: Bevy can't do it at load time (hover for why).");
    });

    world.resource_mut::<TexturePage>().per_axis = per_axis;
    if edited != before {
        world.resource_mut::<TexturePage>().pending = (edited != *applied).then_some(edited);
    }
}

/// Notes under the settings: no meta file yet, a sprite hint, formats the pixel settings skip.
fn notes(ui: &mut egui::Ui, world: &mut World, rel: &str, applied: &texture_settings::Applied) {
    ui.add_space(4.0);
    if !applied.has_file {
        ui.weak(format!("No {rel}.meta yet: these are Bevy's defaults. Apply writes it (builds ship it)."));
    }
    let settings = shown(world, &applied.settings);
    if settings.texture_type == TextureType::Sprite {
        ui.weak("Drawn by a SpriteRenderer (drag the image onto an object). Pixel art: Filter Mode Point. A sheet of frames: set Sheet on the SpriteRenderer.");
    }
    if let Some(info) = texture_settings::loaded_info(world, rel)
        && !matches!(info.format, bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb | bevy::render::render_resource::TextureFormat::Rgba8Unorm)
        && applied.settings.needs_pixel_work(info.width, info.height)
    {
        ui.colored_label(
            WARNING,
            format!(
                "This image decodes to {}: Alpha Source, Alpha Is Transparency, Max Size and mip maps apply to 8-bit images only and are skipped.",
                texture_preview::format_label(info.format)
            ),
        );
    }
}

/// Unity's Revert / Apply, right-aligned.
fn revert_apply(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    let pending = world.resource::<TexturePage>().pending.clone();
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let apply = ui
                .add_enabled(pending.is_some(), egui::Button::new("Apply"))
                .on_hover_text("Save the settings to the .meta file and reload the image everywhere it is used");
            let revert = ui.add_enabled(pending.is_some(), egui::Button::new("Revert")).on_hover_text("Drop the changes not applied yet");
            if pending.is_some() {
                ui.colored_label(WARNING, "Unapplied changes");
            }
            if revert.clicked() {
                world.resource_mut::<TexturePage>().pending = None;
            }
            if apply.clicked()
                && let Some(settings) = pending
            {
                let r = rel.to_string();
                s.queue(move |w| {
                    if let Err(e) = texture_settings::apply(w, &r, &settings) {
                        crate::state::set_status(w, e);
                    }
                });
            }
        });
    });
}

fn file_buttons(ui: &mut egui::Ui, world: &mut World, rel: &str) {
    let Ok(assets) = crate::project_ops::assets_dir(world) else { return };
    let path = assets.join(rel);
    ui.horizontal_wrapped(|ui| {
        if ui.button("Copy path").clicked() {
            ui.ctx().copy_text(rel.to_string());
        }
        if ui.button("Show in file manager").clicked() {
            crate::project_ops::open_in_file_manager(path.parent().unwrap_or(&path));
        }
    });
}

/// Squares behind transparent pixels.
fn checkerboard(painter: &egui::Painter, rect: egui::Rect) {
    let cell = (rect.width().max(rect.height()) / 48.0).max(8.0);
    painter.rect_filled(rect, 0.0, egui::Color32::from_gray(200));
    let (cols, rows) = ((rect.width() / cell).ceil() as i32, (rect.height() / cell).ceil() as i32);
    for y in 0..rows {
        for x in (y % 2..cols).step_by(2) {
            let min = rect.min + egui::vec2(x as f32 * cell, y as f32 * cell);
            let r = egui::Rect::from_min_size(min, egui::vec2(cell, cell)).intersect(rect);
            painter.rect_filled(r, 0.0, egui::Color32::from_gray(150));
        }
    }
}

/// The pane at the bottom: splitter, title with the channel buttons, the
/// image fitted to the pane and the info line.
fn preview_pane(ui: &mut egui::Ui, world: &mut World, rel: &str, name: &str, applied: &TextureImportSettings, max_height: f32) {
    let (strip, drag) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::drag());
    let drag = drag.on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical);
    drag.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Texture preview splitter"));
    let line = if drag.hovered() || drag.dragged() { ui.visuals().selection.stroke.color } else { ui.visuals().widgets.noninteractive.bg_stroke.color };
    ui.painter().hline(strip.x_range(), strip.center().y, egui::Stroke::new(2.0f32, line));
    if drag.dragged() {
        let mut pane = world.resource_mut::<TexturePane>();
        pane.preview_height = (pane.preview_height - drag.drag_delta().y).clamp(MIN_PREVIEW_HEIGHT, max_height);
    }

    let channel = texture_preview::channel(world);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(name).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for c in PreviewChannel::ALL.into_iter().rev() {
                let hover = match c {
                    PreviewChannel::Rgb => "Colour with transparency over a checkerboard",
                    PreviewChannel::Alpha => "The alpha channel as grey",
                    _ => "This channel as grey",
                };
                if ui.add(egui::Button::selectable(channel == c, c.label())).on_hover_text(hover).clicked() && channel != c {
                    texture_preview::show_channel(world, c);
                }
            }
        });
    });

    let Ok(assets) = crate::project_ops::assets_dir(world) else { return };
    let view = texture_preview::view(world, &assets.join(rel), applied);
    let info = texture_settings::loaded_info(world, rel).map_or_else(|| "Loading…".to_string(), |i| i.line());
    let line_height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
    let size = (ui.available_size() - egui::vec2(0.0, line_height)).max(egui::vec2(32.0, 32.0));
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Texture preview"));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, egui::Color32::from_gray(40));
    match view {
        PreviewView::Ready(tex, px) => {
            let scale = (rect.width() / px.x.max(1) as f32).min(rect.height() / px.y.max(1) as f32);
            let shown = egui::Rect::from_center_size(rect.center(), egui::vec2(px.x as f32 * scale, px.y as f32 * scale));
            if channel == PreviewChannel::Rgb {
                checkerboard(&painter, shown);
            }
            painter.image(tex, shown, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        PreviewView::Pending => {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Loading…", egui::FontId::proportional(13.0), egui::Color32::GRAY);
        }
        PreviewView::Failed(e) => {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, format!("Can't preview: {e}"), egui::FontId::proportional(12.0), ERROR);
        }
    }
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(info).monospace()).on_hover_text("The image as Bevy loaded it: size, GPU format, mip levels and GPU memory");
    });
}
