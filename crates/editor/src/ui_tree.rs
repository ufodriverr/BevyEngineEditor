//! The editor UI as a list of widgets (role, text, where it is) for the LLM:
//! `editor.ui_find`, and `editor.ui_click` with `target` instead of pixels.
//! The game's own bevy_ui widgets in the Game view are listed too
//! ([`game_widgets`]), so an LLM can play a game's menus by their text.
//!
//! Source: egui's AccessKit tree (always compiled into egui 0.34; nothing is
//! sent to the OS here), plus each widget's visible rect from egui's
//! `WidgetRects` (the rect clipped by its scroll area / panel). Building the
//! tree costs a little every frame, so it is only on while the remote API is
//! in use: every API call keeps it on for [`KEEP_ON_SECS`]. The first call
//! after a quiet period finds no tree yet and says to call again.

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;
use bevy_egui::egui::{self, accesskit};
use bevy_egui::{EguiContext, EguiOutput, PrimaryEguiContext};

/// How long after the last API call the tree keeps being built.
pub const KEEP_ON_SECS: f64 = 30.0;
/// A tree older than this is not used (the UI may have changed).
const MAX_AGE_SECS: f64 = 1.0;

#[derive(Resource, Default)]
pub struct UiTree {
    wanted_until: f64,
    enabled: bool,
    update: Option<accesskit::TreeUpdate>,
    /// Widget id -> its visible (clipped) rect, points.
    visible: HashMap<u64, egui::Rect>,
    captured_at: f64,
    pixels_per_point: f32,
}

impl UiTree {
    /// Called for every API request: keep the tree fresh for a while.
    pub fn keep_on(&mut self, now: f64) {
        self.wanted_until = now + KEEP_ON_SECS;
    }
}

/// One widget, in pixels of a window screenshot.
#[derive(Clone, Debug, PartialEq)]
pub struct UiWidget {
    pub role: &'static str,
    /// Label, or the text of a label / text field.
    pub text: String,
    /// A text field's or number's current value when it differs from `text`.
    pub value: Option<String>,
    pub placeholder: Option<String>,
    /// Visible part [x, y, w, h].
    pub rect: [f32; 4],
    pub enabled: bool,
    /// Checkboxes, toggles and selected buttons / rows.
    pub checked: Option<bool>,
}

impl UiWidget {
    pub fn center(&self) -> [f32; 2] {
        [self.rect[0] + self.rect[2] * 0.5, self.rect[1] + self.rect[3] * 0.5]
    }

    /// Match tier: buttons, checkboxes and the like first, then text fields
    /// and numbers (their text is content), then plain text.
    pub fn tier(&self) -> u8 {
        match self.role {
            "label" | "image" | "other" | "game_text" => 2,
            "text_input" | "number" => 1,
            _ => 0,
        }
    }
}

fn role_name(role: accesskit::Role) -> &'static str {
    use accesskit::Role;
    match role {
        Role::Button => "button",
        Role::Label => "label",
        Role::Link => "link",
        Role::TextInput => "text_input",
        Role::CheckBox => "checkbox",
        Role::RadioButton => "radio",
        Role::ComboBox => "combo_box",
        Role::Slider => "slider",
        Role::SpinButton => "number",
        Role::ColorWell => "color",
        Role::Image => "image",
        Role::Window => "window",
        Role::ScrollBar => "scroll_bar",
        Role::Splitter => "splitter",
        _ => "other",
    }
}

/// Update: build the AccessKit tree only while the API was used recently.
pub fn toggle_ui_tree(
    time: Res<Time<Real>>,
    tree: Option<ResMut<UiTree>>,
    mut contexts: Query<&mut EguiContext, With<PrimaryEguiContext>>,
) {
    let Some(mut tree) = tree else { return };
    let want = time.elapsed_secs_f64() < tree.wanted_until;
    if want == tree.enabled {
        return;
    }
    let Ok(mut ctx) = contexts.single_mut() else { return };
    if want {
        ctx.get_mut().enable_accesskit();
    } else {
        ctx.get_mut().disable_accesskit();
        tree.update = None;
        tree.visible.clear();
    }
    tree.enabled = want;
}

/// PostUpdate, after bevy_egui handled the pass output: keep the tree (moved
/// out of the output, no copy) and the widgets' visible rects.
pub fn capture_ui_tree(
    time: Res<Time<Real>>,
    tree: Option<ResMut<UiTree>>,
    mut contexts: Query<(&mut EguiContext, &mut EguiOutput), With<PrimaryEguiContext>>,
) {
    let Some(mut tree) = tree else { return };
    if !tree.enabled {
        return;
    }
    let Ok((mut ctx, mut output)) = contexts.single_mut() else { return };
    let Some(update) = output.bypass_change_detection().platform_output.accesskit_update.take() else { return };
    let tree = &mut *tree;
    tree.visible.clear();
    ctx.get_mut().viewport(|v| {
        for (_, widgets) in v.prev_pass.widgets.layers() {
            for w in widgets {
                tree.visible.insert(w.id.value(), w.interact_rect);
            }
        }
    });
    tree.pixels_per_point = output.pixels_per_point;
    tree.update = Some(update);
    tree.captured_at = time.elapsed_secs_f64();
}

/// The widgets of the last frame, visible ones only, in reading order.
pub fn widgets(world: &World) -> Result<Vec<UiWidget>, String> {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let tree = world.get_resource::<UiTree>().ok_or("the UI tree is not available")?;
    let update = tree
        .update
        .as_ref()
        .filter(|_| now - tree.captured_at < MAX_AGE_SECS)
        .ok_or("the UI tree is being captured (it is only built while the API is in use); call again in a moment")?;
    let ppp = tree.pixels_per_point.max(0.1);
    let mut out = Vec::new();
    for (id, node) in &update.nodes {
        // A label's text run repeats the label.
        if node.role() == accesskit::Role::TextRun {
            continue;
        }
        let text = node.label().or(node.value()).unwrap_or_default().trim().to_string();
        let placeholder = node.placeholder().map(str::to_string);
        if text.is_empty() && placeholder.is_none() && node.numeric_value().is_none() {
            continue;
        }
        let Some(b) = node.bounds() else { continue };
        let full = egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
        // Clipped by its scroll area or panel; widgets without a registered
        // rect (plain painted text) use their full rect.
        let r = tree.visible.get(&id.0).map_or(full, |v| v.intersect(full));
        if !r.is_positive() {
            continue;
        }
        let value = node
            .value()
            .filter(|v| node.label().is_some() && *v != text)
            .map(str::to_string)
            .or_else(|| node.numeric_value().map(|n| format!("{n}")))
            .filter(|v| *v != text);
        out.push(UiWidget {
            role: role_name(node.role()),
            text,
            value,
            placeholder,
            rect: [r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp],
            enabled: !node.is_disabled(),
            checked: node.toggled().map(|t| t == accesskit::Toggled::True),
        });
    }
    out.extend(game_widgets(world));
    out.sort_by(|a, b| {
        let row = |w: &UiWidget| (w.rect[1] / 8.0).round() as i32;
        row(a).cmp(&row(b)).then(a.rect[0].total_cmp(&b.rect[0]))
    });
    Ok(out)
}

/// The game's bevy_ui widgets on active cameras (the Game view while it
/// shows them), in window pixels: `game_button` for a node with
/// `Interaction` (a `Button`), named by the text under it, and `game_text`
/// for the rest of its text. Node rects are physical pixels from the
/// camera viewport's corner (as bevy_ui hit-tests them).
fn game_widgets(world: &World) -> Vec<UiWidget> {
    use bevy::text::TextSpan;
    use bevy::ui::{ComputedNode, ComputedUiTargetCamera, Interaction, UiGlobalTransform, widget::Text};
    let (Some(mut nodes), Some(mut cams), Some(mut kids), Some(mut texts)) = (
        world.try_query::<(Entity, &ComputedNode, &UiGlobalTransform, &ComputedUiTargetCamera, &InheritedVisibility, Has<Interaction>, Has<Text>)>(),
        world.try_query::<&Camera>(),
        world.try_query::<&Children>(),
        world.try_query::<(Option<&Text>, Option<&TextSpan>)>(),
    ) else {
        return Vec::new();
    };
    // Visible nodes on an active camera, with that camera's viewport corner.
    let shown: Vec<(Entity, [f32; 4], bool, bool)> = nodes
        .iter(world)
        .filter(|(_, node, _, _, vis, ..)| vis.get() && node.size().cmpgt(Vec2::ZERO).all())
        .filter_map(|(e, node, t, target, _, clickable, text)| {
            let cam = cams.get(world, target.get()?).ok().filter(|c| c.is_active)?;
            let corner = cam.viewport.as_ref().map_or(Vec2::ZERO, |v| v.physical_position.as_vec2());
            let (c, s) = (t.translation + corner, node.size());
            Some((e, [c.x - s.x * 0.5, c.y - s.y * 0.5, s.x, s.y], clickable, text))
        })
        .collect();
    // The text of `root` and everything under it (spans included); `seen`
    // collects the text nodes used.
    let mut text_under = |root: Entity, seen: &mut HashSet<Entity>| {
        let mut parts = Vec::new();
        let mut stack = vec![root];
        while let Some(e) = stack.pop() {
            if let Ok((text, span)) = texts.get(world, e)
                && let Some(s) = text.map(|t| t.0.as_str()).or(span.map(|s| s.0.as_str()))
                && !s.trim().is_empty()
            {
                parts.push(s.trim().to_string());
                seen.insert(e);
            }
            if let Ok(children) = kids.get(world, e) {
                stack.extend(children.iter().rev());
            }
        }
        parts.join(" ")
    };
    let widget = |role: &'static str, text: String, rect: [f32; 4]| UiWidget {
        role,
        text,
        value: None,
        placeholder: None,
        rect,
        enabled: true,
        checked: None,
    };
    let mut out = Vec::new();
    let mut named = HashSet::new();
    for &(e, rect, clickable, _) in &shown {
        if clickable {
            out.push(widget("game_button", text_under(e, &mut named), rect));
        }
    }
    for &(e, rect, _, is_text) in &shown {
        if is_text && !named.contains(&e) {
            let text = text_under(e, &mut HashSet::new());
            if !text.is_empty() {
                out.push(widget("game_text", text, rect));
            }
        }
    }
    out
}

/// How well `w` matches `query` (lower is better), `None` = no match.
pub fn match_rank(w: &UiWidget, query: &str) -> Option<u8> {
    let query = query.trim();
    let q = query.to_lowercase();
    let fields = [Some(w.text.as_str()), w.value.as_deref(), w.placeholder.as_deref()];
    let best = fields
        .iter()
        .flatten()
        .filter_map(|original| {
            // Icons in front ("▶ Play") do not count against an exact match.
            let bare_original = original.trim_start_matches(|c: char| !c.is_alphanumeric()).trim();
            let f = original.to_lowercase();
            let bare = bare_original.to_lowercase();
            if *original == query || bare_original == query {
                // Same capitals too: "Assets" is the tab, not the "assets" folder.
                Some(0)
            } else if f == q || bare == q {
                Some(1)
            } else if bare.starts_with(&q) {
                Some(2)
            } else if f.contains(&q) {
                Some(3)
            } else {
                None
            }
        })
        .min()?;
    Some(best * 3 + w.tier())
}

/// The one widget `query` means: the best match, or an error listing the
/// candidates when several match equally well (pick one with `index`).
pub fn resolve<'a>(widgets: &'a [UiWidget], query: &str, role: Option<&str>, index: Option<usize>) -> Result<&'a UiWidget, String> {
    let mut ranked: Vec<(u8, &UiWidget)> = widgets
        .iter()
        .filter(|w| role.is_none_or(|r| w.role == r))
        .filter_map(|w| match_rank(w, query).map(|r| (r, w)))
        .collect();
    ranked.sort_by_key(|(r, _)| *r);
    let Some(&(best, _)) = ranked.first() else {
        return Err(format!("no visible widget matches '{query}'; editor.ui_find lists what is on screen"));
    };
    let top: Vec<&UiWidget> = ranked.iter().filter(|(r, _)| *r == best).map(|(_, w)| *w).collect();
    match index {
        Some(i) => top.get(i).copied().ok_or_else(|| format!("index {i} out of range: {} widgets match '{query}' equally", top.len())),
        None if top.len() == 1 => Ok(top[0]),
        None => {
            let list: Vec<String> = top
                .iter()
                .take(8)
                .enumerate()
                .map(|(i, w)| format!("{i}: {} '{}' at [{:.0}, {:.0}]", w.role, w.text, w.center()[0], w.center()[1]))
                .collect();
            Err(format!("{} widgets match '{query}': {}; pass index (or role, or a more exact text)", top.len(), list.join("; ")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(role: &'static str, text: &str, x: f32, y: f32) -> UiWidget {
        UiWidget { role, text: text.into(), value: None, placeholder: None, rect: [x, y, 40.0, 20.0], enabled: true, checked: None }
    }

    #[test]
    fn resolves_the_best_match() {
        let ws = vec![w("button", "▶ Play", 700.0, 30.0), w("label", "Play mode", 10.0, 300.0), w("button", "Pause", 760.0, 30.0)];
        assert_eq!(resolve(&ws, "play", None, None).unwrap().text, "▶ Play", "exact match despite the icon");
        assert_eq!(resolve(&ws, "Paus", None, None).unwrap().text, "Pause");
        assert!(resolve(&ws, "Stop", None, None).unwrap_err().contains("no visible widget"));
        // Same capitals break a tie between exact matches.
        let tabs = vec![w("button", "📁 Assets", 340.0, 641.0), w("button", "assets", 320.0, 666.0)];
        assert_eq!(resolve(&tabs, "Assets", None, None).unwrap().text, "📁 Assets");
        assert_eq!(resolve(&tabs, "assets", None, None).unwrap().text, "assets");
        // Two equal matches: ambiguous unless an index or role picks one.
        let ws = vec![w("button", "Ball", 40.0, 236.0), w("text_input", "Ball", 1100.0, 82.0)];
        assert_eq!(resolve(&ws, "Ball", None, None).unwrap().role, "button", "a button ranks above a field holding the same text");
        assert_eq!(resolve(&ws, "Ball", Some("text_input"), None).unwrap().rect[0], 1100.0);
    }

    #[test]
    fn ambiguity_is_reported() {
        let ws = vec![w("button", "Ball", 40.0, 236.0), w("button", "Ball", 40.0, 400.0)];
        let e = resolve(&ws, "ball", None, None).unwrap_err();
        assert!(e.contains("2 widgets match") && e.contains("index"), "{e}");
        assert_eq!(resolve(&ws, "ball", None, Some(1)).unwrap().rect[1], 400.0);
        assert_eq!(resolve(&ws, "ball", Some("button"), Some(0)).unwrap().rect[1], 236.0);
    }
}
