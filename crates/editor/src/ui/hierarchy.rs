//! Hierarchy panel: a virtualized entity tree with selection, rename,
//! drag-and-drop reparenting and context menus.

use std::collections::HashSet;

use bevy::ecs::change_detection::Tick;
use bevy::ecs::observer::Observer;
use bevy::ecs::query::QueryState;
use bevy::ecs::resource::IsResource;
use bevy::ecs::system::SystemIdMarker;
use bevy::prelude::*;
use bevy::window::Monitor;
use bevy_egui::egui;
use editor_runtime::EditorOnly;

use super::EditorUiState;
use super::rename::RenameEnd;
use crate::ops;
use crate::state::{EditorState, Selection};

#[derive(Default)]
pub struct HierarchyState {
    pub search: String,
    /// The scene row's arrow folded the scene's objects away.
    scene_collapsed: bool,
    pub expanded: HashSet<Entity>,
    pub renaming: Option<(Entity, String, bool)>,
    /// Where the rename field was drawn this UI pass (a press outside it
    /// keeps the name: `ui::rename`).
    pub(crate) rename_rect: Option<egui::Rect>,
    /// Cached root list, rebuilt when [`roots_signature`] changes or a
    /// cached root is gone.
    roots_cache: Vec<Entity>,
    roots_signature: Option<RootsSignature>,
    /// The flattened tree (when not searching), rebuilt with the roots, when
    /// the expanded set changes, or when some `Children` changed after
    /// `rows_tick` (a reparent, a reorder: also the UI's own, which plain
    /// change detection in this system would miss).
    rows_cache: Vec<Row>,
    rows_expanded: u64,
    rows_tick: Option<Tick>,
    children: Option<QueryState<Ref<'static, Children>>>,
    /// Scroll to this entity once.
    reveal: Option<Entity>,
    /// Highlighted for a moment (an object field's click: Unity's ping).
    ping: Option<(Entity, f64)>,
    /// Search results, refreshed when the query or the shape of the world
    /// ([`HierarchyShape`]) changes, or a name changed after `search_tick`.
    search_cache: Vec<Entity>,
    search_key: String,
    search_shape: u64,
    search_tick: Option<Tick>,
    names: Option<QueryState<Ref<'static, Name>>>,
    /// The selected entity and its parent last revealed (a new selection, or
    /// the selected entity moved under another parent, reveals it again).
    last_primary: Option<(Entity, Option<Entity>)>,
}

impl HierarchyState {
    /// Show `e` (open its parents, scroll to it) and highlight it a moment,
    /// without selecting it (Unity's ping).
    pub fn ping(&mut self, world: &World, e: Entity, now: f64) {
        let mut parent = world.get::<ChildOf>(e).map(|c| c.parent());
        while let Some(p) = parent {
            self.expanded.insert(p);
            parent = world.get::<ChildOf>(p).map(|c| c.parent());
        }
        self.reveal = Some(e);
        self.ping = Some((e, now));
    }

    /// Rename `e` inline (F2, the context menu): its row becomes a text field
    /// with the name selected, scrolled into view.
    pub fn start_rename(&mut self, world: &World, e: Entity) {
        let name = world.get::<Name>(e).map(|n| n.as_str().to_string()).unwrap_or_default();
        self.renaming = Some((e, name, true));
        self.reveal = Some(e);
    }
}

/// A Hierarchy row being dragged (onto another row, the Scene view, an
/// object field).
#[derive(Clone, Copy)]
pub(crate) struct DragEntity(pub(crate) Entity);

#[derive(Clone, Copy)]
struct Row {
    entity: Entity,
    depth: usize,
    has_children: bool,
}

/// Is this entity shown in the hierarchy?
fn visible_entity(world: &World, e: Entity, show_all: bool) -> bool {
    let Ok(er) = world.get_entity(e) else { return false };
    // (A model's scene root never shows; its children take its place.)
    if er.contains::<EditorOnly>() || er.contains::<IsResource>() || er.contains::<editor_runtime::prefab_overrides::ModelSceneRoot>() {
        return false;
    }
    if show_all {
        // Skip noise: observers, one-shot systems (every BRP method is one), monitors.
        !(er.contains::<Observer>() || er.contains::<Monitor>() || er.contains::<SystemIdMarker>())
    } else {
        ops::is_scene_object(&er)
    }
}

fn shown_children(world: &World, e: Entity, show_all: bool) -> Vec<Entity> {
    // A prefab instance with one root object: show that object's children
    // directly under the instance (no extra "Lamp > Lamp" level).
    if !show_all && let Some(root) = crate::prefab_ops::merged_root(world, e) {
        return shown_children(world, root, show_all);
    }
    // A model's glTF scene root ("Scene0", not a node of the file) is
    // skipped: its children show under the model object, like Unity.
    editor_runtime::prefab_overrides::shown_children(world, e).into_iter().filter(|c| visible_entity(world, *c, show_all)).collect()
}

/// Counts the changes that can change the Hierarchy's roots and search
/// results: an object parented or unparented, getting or losing what makes
/// it a scene object (Transform, Node), its name, or the editor-only and
/// resource markers (despawning removes them all). Observers bump it (the
/// events); the tab rebuilds when it moved.
#[derive(Resource, Default)]
pub struct HierarchyShape(pub u64);

fn bump<E: Event, B: Bundle>(_: On<E, B>, mut shape: ResMut<HierarchyShape>) {
    shape.0 = shape.0.wrapping_add(1);
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<HierarchyShape>()
        .add_observer(bump::<Add, ChildOf>)
        .add_observer(bump::<Remove, ChildOf>)
        .add_observer(bump::<Add, Transform>)
        .add_observer(bump::<Remove, Transform>)
        .add_observer(bump::<Add, Node>)
        .add_observer(bump::<Remove, Node>)
        .add_observer(bump::<Insert, Name>)
        .add_observer(bump::<Remove, Name>)
        .add_observer(bump::<Add, EditorOnly>)
        .add_observer(bump::<Remove, EditorOnly>)
        .add_observer(bump::<Add, IsResource>);
}

/// What the root list depends on, cheap to read every frame: the observed
/// shape changes, the entity count (an entity with none of those parts, shown
/// under "All"), when the scene's root order last changed, and "All".
/// (Rebuilding the list scans and sorts every root: 0.9 ms a frame with 3000
/// objects, which it did every frame below 5000 roots.)
type RootsSignature = (u64, u32, u32, bool);

fn roots_signature(world: &World, show_all: bool) -> RootsSignature {
    let shape = world.resource::<HierarchyShape>().0;
    let order = world.get_resource_change_ticks::<editor_runtime::scene::RootOrder>().map_or(0, |t| t.changed.get());
    (shape, world.entities().len(), order, show_all)
}

/// The tree under `roots` as rows, expanded where `expanded` says.
fn flatten(world: &World, roots: &[Entity], expanded: &HashSet<Entity>, show_all: bool) -> Vec<Row> {
    let mut rows = Vec::with_capacity(roots.len());
    let mut stack: Vec<(Entity, usize)> = roots.iter().rev().map(|e| (*e, 0)).collect();
    while let Some((e, depth)) = stack.pop() {
        let children = shown_children(world, e, show_all);
        rows.push(Row { entity: e, depth, has_children: !children.is_empty() });
        if expanded.contains(&e) {
            for c in children.into_iter().rev() {
                stack.push((c, depth + 1));
            }
        }
        if rows.len() > 200_000 {
            break;
        }
    }
    rows
}

/// The highlight of a pinged row or file (Unity's yellow).
pub(crate) const PING: egui::Color32 = egui::Color32::from_rgb(240, 200, 60);

fn compute_roots(world: &mut World, show_all: bool) -> Vec<Entity> {
    let mut q = world.query_filtered::<(Entity, Option<&ChildOf>), (Without<EditorOnly>, Without<IsResource>)>();
    let mut roots: Vec<Entity> = q
        .iter(world)
        .filter(|(_, parent)| parent.is_none())
        .map(|(e, _)| e)
        .collect();
    roots.retain(|e| visible_entity(world, *e, show_all));
    // Scene objects (with a Transform) first, in the scene's root order; then
    // UI roots, named entities, the rest.
    let order: bevy::ecs::entity::EntityHashMap<usize> = world
        .get_resource::<editor_runtime::scene::RootOrder>()
        .map(|o| o.0.iter().enumerate().map(|(i, e)| (*e, i)).collect())
        .unwrap_or_default();
    roots.sort_by_cached_key(|e| {
        let er = world.entity(*e);
        let rank = if er.contains::<Transform>() {
            0
        } else if er.contains::<Node>() {
            1
        } else if er.contains::<Name>() {
            2
        } else {
            3
        };
        (rank, order.get(e).copied().unwrap_or(usize::MAX), e.index())
    });
    roots
}

pub fn hierarchy_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    let mut show_all = world.resource::<EditorState>().show_all_entities;
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();

    // Prefab Mode: the breadcrumb (Scene › Lamp) with the back arrow.
    if standalone {
        super::prefab_stage::breadcrumb_bar(ui, world, s);
    }
    ui.horizontal(|ui| {
        if standalone {
            ui.menu_button("➕", |ui| super::create_menu(ui, s, None)).response.on_hover_text("Create");
        }
        ui.add(
            egui::TextEdit::singleline(&mut s.hierarchy.search)
                .hint_text("🔍 Search")
                .desired_width(ui.available_width() - 70.0),
        );
        if ui.toggle_value(&mut show_all, "All").on_hover_text("Show every entity, not only scene objects").changed() {
            world.resource_mut::<EditorState>().show_all_entities = show_all;
        }
    });
    ui.separator();

    // Roots: rebuilt when the world's shape changed (see roots_signature) or
    // a cached root is gone (undo replaced it).
    let mut roots_refreshed = false;
    let roots = {
        let signature = roots_signature(world, show_all);
        let h = &mut s.hierarchy;
        let before = h.roots_cache.len();
        h.roots_cache.retain(|e| world.get_entity(*e).is_ok());
        let refresh = h.roots_cache.len() != before || h.roots_signature != Some(signature);
        if refresh {
            h.roots_cache = compute_roots(world, show_all);
            h.roots_signature = Some(signature);
            roots_refreshed = true;
        }
        h.roots_cache.clone()
    };

    // Auto-expand ancestors of a newly selected entity.
    let primary = world.resource::<Selection>().primary();
    let primary_at = primary.map(|p| (p, world.get::<ChildOf>(p).map(|c| c.parent())));
    if primary_at != s.hierarchy.last_primary {
        s.hierarchy.last_primary = primary_at;
        if let Some(p) = primary {
            let mut cur = world.get::<ChildOf>(p).map(|c| c.parent());
            while let Some(a) = cur {
                s.hierarchy.expanded.insert(a);
                cur = world.get::<ChildOf>(a).map(|c| c.parent());
            }
            s.hierarchy.reveal = Some(p);
        }
    }

    // Flatten the visible tree.
    let search = s.hierarchy.search.trim().to_lowercase();
    let mut rows: Vec<Row> = Vec::new();
    if search.is_empty() {
        let h = &mut s.hierarchy;
        let this_run = world.read_change_tick();
        let expanded = h.expanded.iter().fold(h.expanded.len() as u64, |k, e| k ^ e.to_bits().wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29));
        let children_changed = h.rows_tick.is_none_or(|since| {
            let q = h.children.get_or_insert_with(|| world.query::<Ref<Children>>());
            q.iter(world).any(|c| c.last_changed().is_newer_than(since, this_run))
        });
        let gone = h.rows_cache.iter().any(|r| world.get_entity(r.entity).is_err());
        if roots_refreshed || children_changed || gone || h.rows_expanded != expanded {
            h.rows_cache = flatten(world, &roots, &h.expanded, show_all);
            h.rows_expanded = expanded;
            // One tick back: changes later in this tick (this frame's actions) count as newer.
            h.rows_tick = Some(Tick::new(this_run.get().wrapping_sub(1)));
        }
        rows = h.rows_cache.clone();
    } else {
        // Flat list of matches (names, or the guessed label for unnamed entities).
        let h = &mut s.hierarchy;
        let shape = world.resource::<HierarchyShape>().0;
        let this_run = world.read_change_tick();
        let renamed = h.search_tick.is_none_or(|since| {
            let q = h.names.get_or_insert_with(|| world.query::<Ref<Name>>());
            q.iter(world).any(|n| n.last_changed().is_newer_than(since, this_run))
        });
        if h.search_key != search || h.search_shape != shape || renamed {
            h.search_key = search.clone();
            h.search_shape = shape;
            h.search_tick = Some(this_run);
            h.search_cache.clear();
            let mut q = world.query_filtered::<Entity, (Without<EditorOnly>, Without<IsResource>)>();
            let all: Vec<Entity> = q.iter(world).collect();
            for e in all {
                if !visible_entity(world, e, show_all) {
                    continue;
                }
                let label = ops::entity_label(world, e).to_lowercase();
                if label.contains(&search) || format!("{e}").contains(&search) {
                    h.search_cache.push(e);
                }
                if h.search_cache.len() >= 5000 {
                    break;
                }
            }
        }
        h.search_cache.retain(|e| world.get_entity(*e).is_ok());
        rows.extend(h.search_cache.iter().map(|&e| Row { entity: e, depth: 0, has_children: false }));
    }

    let row_height = 20.0;
    let selection = world.resource::<Selection>().clone();
    let pinged = s.hierarchy.ping.filter(|(_, t)| now - t < 2.0).map(|(e, _)| e);
    if pinged.is_some() {
        ui.ctx().request_repaint();
    }
    let mut select_action: Option<(Entity, bool)> = None;
    let mut toggle_expand: Option<Entity> = None;
    // (entity, new parent, index among the new siblings)
    let mut reparent: Option<(Entity, Option<Entity>, Option<usize>)> = None;
    let mut double_clicked: Option<Entity> = None;
    if standalone {
        scene_row(ui, world, s, row_height, &mut reparent);
        if s.hierarchy.scene_collapsed {
            rows.clear();
        }
    }
    let reveal_index = s.hierarchy.reveal.take().and_then(|r| rows.iter().position(|row| row.entity == r));

    let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("hierarchy_scroll");
    if let Some(i) = reveal_index {
        scroll = scroll.vertical_scroll_offset((i as f32 * (row_height + ui.spacing().item_spacing.y) - 100.0).max(0.0));
    }
    let output = scroll.show_rows(ui, row_height, rows.len(), |ui, range| {
        for row in &rows[range] {
            let e = row.entity;
            ui.horizontal(|ui| {
                ui.set_height(row_height);
                ui.add_space(row.depth as f32 * 14.0);
                if row.has_children {
                    let open = s.hierarchy.expanded.contains(&e);
                    if ui.add(egui::Button::new(if open { "⏷" } else { "⏵" }).frame(false).small()).clicked() {
                        toggle_expand = Some(e);
                    }
                } else {
                    ui.add_space(16.0);
                }

                if let Some((re, buf, first)) = &mut s.hierarchy.renaming
                    && *re == e
                {
                    let mut field = egui::TextEdit::singleline(buf).desired_width(f32::INFINITY).show(ui);
                    if *first {
                        // Like Unity: focused with the whole name selected, so typing replaces it.
                        field.response.request_focus();
                        let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(buf.chars().count()));
                        field.state.cursor.set_char_range(Some(all));
                        field.state.store(ui.ctx(), field.response.id);
                        *first = false;
                    }
                    // Enter keeps the name (one undo step), Escape cancels; a
                    // press anywhere else keeps it too (`ui::rename`).
                    if field.response.lost_focus() {
                        // Taken here, so Escape doesn't also clear the selection.
                        let cancelled = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                        end_rename(world, s, if cancelled { RenameEnd::Cancel } else { RenameEnd::Keep });
                    } else {
                        s.hierarchy.rename_rect = Some(field.response.rect);
                    }
                    return;
                }

                let label = ops::entity_label(world, e);
                let dim = world.get::<Name>(e).is_none();
                let hidden = world.get::<Visibility>(e).is_some_and(|v| *v == Visibility::Hidden);
                let icon = entity_icon(world, e);
                let mut text = egui::RichText::new(format!("{icon} {label}"));
                if dim {
                    text = text.italics();
                }
                // Prefab and model instances in blue, like Unity.
                if world.get::<editor_runtime::Prefab>(e).is_some() || world.get::<editor_runtime::GltfModel>(e).is_some() {
                    text = text.color(egui::Color32::from_rgb(120, 175, 255));
                }
                // A part of an instance with overrides (renamed, moved, ...): bold.
                if !dim && !editor_runtime::prefab_overrides::object_overrides(world, e).is_empty() {
                    text = text.strong();
                }
                if hidden {
                    text = text.weak();
                }
                let selected = selection.contains(e);
                let resp = ui
                    .add(egui::Button::selectable(selected, text).sense(egui::Sense::click_and_drag()))
                    .on_hover_text(format!("{e}"));
                if pinged == Some(e) {
                    ui.painter().rect_stroke(resp.rect.expand(1.0), 3.0, egui::Stroke::new(2.0f32, PING), egui::StrokeKind::Outside);
                }
                // Unity's "+": an object added to a prefab instance (an override).
                if world.get::<editor_runtime::prefab_overrides::PrefabAttach>(e).is_some()
                    && editor_runtime::prefab_overrides::part_of(world, e).is_none()
                {
                    ui.colored_label(super::prefab_overrides_ui::ADDED_GREEN, "+")
                        .on_hover_text("Added to the prefab instance: saved with the scene as an override (Overrides: Apply or Revert)");
                }
                if !dim {
                    ui.weak(format!("{}v{}", e.index(), e.generation()));
                }
                resp.dnd_set_drag_payload(DragEntity(e));
                // Top / bottom quarter of a row: insert before / after it
                // (same parent); the middle: make it a child.
                let zone = |ui: &egui::Ui| {
                    let y = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())).map_or(resp.rect.center().y, |p| p.y);
                    let t = (y - resp.rect.top()) / resp.rect.height().max(1.0);
                    if t < 0.25 {
                        DropZone::Before
                    } else if t > 0.75 {
                        DropZone::After
                    } else {
                        DropZone::Child
                    }
                };
                if let Some(p) = resp.dnd_hover_payload::<DragEntity>()
                    && p.0 != e
                {
                    let stroke = ui.visuals().selection.stroke;
                    let r = resp.rect;
                    match zone(ui) {
                        DropZone::Before => {
                            ui.painter().hline(r.x_range(), r.top(), egui::Stroke::new(2.0f32, stroke.color));
                        }
                        DropZone::After => {
                            ui.painter().hline(r.x_range(), r.bottom(), egui::Stroke::new(2.0f32, stroke.color));
                        }
                        DropZone::Child => {
                            ui.painter().rect_stroke(r, 2.0, stroke, egui::StrokeKind::Inside);
                        }
                    }
                }
                // `dnd_release_payload` takes the payload and drops it if the
                // type differs, so check the type first (entities vs assets).
                let carrying_entity = egui::DragAndDrop::has_payload_of_type::<DragEntity>(ui.ctx());
                let carrying_asset = egui::DragAndDrop::has_payload_of_type::<super::assets::AssetPayload>(ui.ctx());
                if carrying_entity
                    && let Some(p) = resp.dnd_release_payload::<DragEntity>()
                    && p.0 != e
                {
                    reparent = Some(match zone(ui) {
                        DropZone::Child => (p.0, Some(e), None),
                        side => {
                            let parent = world.get::<ChildOf>(e).map(|c| c.parent());
                            let i = ops::sibling_index(world, e, p.0).unwrap_or(0);
                            (p.0, parent, Some(if side == DropZone::After { i + 1 } else { i }))
                        }
                    });
                }
                // Assets dropped on a row: scripts attach, shaders / textures
                // apply, models and prefabs become children of the object.
                // A Rust script (the Assets panel's Scripts root): the components its file defines.
                let carrying_script = egui::DragAndDrop::has_payload_of_type::<super::assets::ScriptPayload>(ui.ctx());
                if carrying_script && let Some(p) = resp.dnd_release_payload::<super::assets::ScriptPayload>() {
                    let file = p.file.clone();
                    s.queue(move |w| crate::script_files::add_script_components(w, e, &file));
                } else if carrying_asset && let Some(p) = resp.dnd_release_payload::<super::assets::AssetPayload>() {
                    let rel = p.relative.clone();
                    s.queue(move |w| crate::project_ops::drop_asset_on(w, e, &rel));
                } else if resp.dnd_hover_payload::<super::assets::AssetPayload>().is_some()
                    || resp.dnd_hover_payload::<super::assets::ScriptPayload>().is_some()
                {
                    ui.painter().rect_stroke(
                        resp.rect,
                        2.0,
                        egui::Stroke::new(1.5f32, egui::Color32::LIGHT_BLUE),
                        egui::StrokeKind::Inside,
                    );
                }
                if resp.double_clicked() {
                    double_clicked = Some(e);
                } else if resp.clicked() {
                    let additive = ui.input(|i| i.modifiers.ctrl || i.modifiers.shift);
                    select_action = Some((e, additive));
                }
                resp.context_menu(|ui| {
                    entity_context_menu(ui, world, s, e);
                });
            });
        }
    });

    // The empty space under the last row (the list fills the panel): drop an
    // object there to make it a root, click to clear the selection,
    // right-click for the Create menu.
    let inner = output.inner_rect;
    let rows_end = inner.min.y + output.content_size.y - output.state.offset.y;
    let drop_rect = egui::Rect::from_min_max(egui::pos2(inner.min.x, rows_end.clamp(inner.min.y, inner.max.y)), inner.max);
    if drop_rect.height() > 2.0 {
        let r = ui.interact(drop_rect, ui.id().with("hier_drop_root"), egui::Sense::click());
        if egui::DragAndDrop::has_payload_of_type::<DragEntity>(ui.ctx())
            && let Some(p) = r.dnd_release_payload::<DragEntity>()
        {
            reparent = Some((p.0, None, None));
        }
        if egui::DragAndDrop::has_payload_of_type::<super::assets::AssetPayload>(ui.ctx())
            && let Some(p) = r.dnd_release_payload::<super::assets::AssetPayload>()
        {
            let rel = p.relative.clone();
            s.queue(move |w| {
                crate::project_ops::spawn_asset(w, &rel, None);
            });
        }
        if r.clicked() {
            world.resource_mut::<Selection>().clear();
        }
        if standalone {
            r.context_menu(|ui| super::create_menu(ui, s, None));
        }
    }

    if let Some(e) = toggle_expand
        && !s.hierarchy.expanded.remove(&e)
    {
        s.hierarchy.expanded.insert(e);
    }
    if let Some((e, additive)) = select_action {
        let mut sel = world.resource_mut::<Selection>();
        if additive {
            sel.toggle(e);
        } else {
            sel.set(e);
        }
    }
    if let Some(e) = double_clicked {
        world.resource_mut::<Selection>().set(e);
        s.queue(move |w| {
            ops::frame_entities(w, &[e]);
        });
    }
    if let Some((child, parent, index)) = reparent {
        if let Some(p) = parent {
            s.hierarchy.expanded.insert(p);
        }
        let same_parent = world.get::<ChildOf>(child).map(|c| c.parent()) == parent;
        let label = if same_parent && index.is_some() { "Reorder" } else { "Reparent" };
        s.queue(move |w| match ops::reparent(w, child, parent, index) {
            Ok(()) => crate::history::commit(w, label),
            Err(e) => crate::state::set_status(w, e),
        });
    }
}

/// End the inline rename: keep the typed name (one undo step) or leave the
/// old one.
pub(crate) fn end_rename(world: &World, s: &mut EditorUiState, end: RenameEnd) {
    let Some((e, name, _)) = s.hierarchy.renaming.take() else { return };
    let unchanged = world.get::<Name>(e).is_some_and(|n| n.as_str() == name);
    if end == RenameEnd::Keep && !unchanged && world.get_entity(e).is_ok() {
        s.queue(move |w| {
            let _ = ops::rename(w, e, &name);
            crate::history::commit(w, "Rename");
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DropZone {
    Before,
    After,
    Child,
}

/// Unity's scene row on top of the Hierarchy: the open scene's name (* =
/// unsaved changes), its arrow folds the objects away, an object dropped on
/// it becomes a root, right-click has the scene's commands.
fn scene_row(
    ui: &mut egui::Ui,
    world: &mut World,
    s: &mut EditorUiState,
    row_height: f32,
    reparent: &mut Option<(Entity, Option<Entity>, Option<usize>)>,
) {
    use super::commands::Cmd;
    let path = world.resource::<EditorState>().scene_path.clone();
    let name = path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().trim_end_matches(".scn.ron").to_string())
        .unwrap_or_else(|| "Untitled".into());
    let dirty = world.resource::<crate::history::History>().is_dirty();
    let dragging = egui::DragAndDrop::has_payload_of_type::<DragEntity>(ui.ctx());
    let row = ui.horizontal(|ui| {
        ui.set_height(row_height);
        let open = !s.hierarchy.scene_collapsed;
        if ui.add(egui::Button::new(if open { "⏷" } else { "⏵" }).frame(false).small()).clicked() {
            s.hierarchy.scene_collapsed = open;
        }
        let text = egui::RichText::new(format!("🎬 {name}{}", if dirty { " *" } else { "" })).strong();
        ui.add(egui::Label::new(text).sense(egui::Sense::click()).truncate())
    });
    let resp = row.inner.union(row.response);
    if dragging && resp.contains_pointer() {
        ui.painter().rect_stroke(resp.rect, 3.0, egui::Stroke::new(1.5f32, ui.visuals().selection.stroke.color), egui::StrokeKind::Inside);
    }
    if let Some(d) = resp.dnd_release_payload::<DragEntity>() {
        *reparent = Some((d.0, None, None));
    }
    let tip = match &path {
        Some(p) => format!("{}{}", p.display(), if dirty { "\nUnsaved changes" } else { "" }),
        None => "Not saved yet".to_string(),
    };
    let resp = resp.on_hover_text(tip);
    resp.context_menu(|ui| {
        if ui.button("Save Scene").clicked() {
            super::commands::run(world, s, Cmd::Save);
            ui.close();
        }
        if ui.button("Save Scene As…").clicked() {
            super::commands::run(world, s, Cmd::SaveAs);
            ui.close();
        }
        if let Some(p) = &path {
            if ui.button("Set as Startup Scene").clicked() {
                super::commands::run(world, s, Cmd::SetStartupScene);
                ui.close();
            }
            if ui.button("Show in Assets").clicked() {
                if let Some(rel) = crate::project_ops::assets_relative(world, p) {
                    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
                    super::object_field::ping_file(world, s, &rel, now);
                }
                ui.close();
            }
        }
        ui.separator();
        ui.menu_button("Create", |ui| super::create_menu(ui, s, None));
    });
    ui.separator();
}

fn entity_icon(world: &World, e: Entity) -> &'static str {
    let Ok(er) = world.get_entity(e) else { return "?" };
    if er.contains::<Camera>() || er.contains::<editor_runtime::GameCamera>() {
        "🎥"
    } else if er.contains::<DirectionalLight>() || er.contains::<PointLight>() || er.contains::<SpotLight>() {
        "💡"
    } else if er.contains::<editor_runtime::Prefab>() {
        "🔷"
    } else if er.contains::<editor_runtime::GltfModel>() {
        "📦"
    } else if er.contains::<Mesh3d>() || er.contains::<editor_runtime::MeshPrimitive>() {
        "◼"
    } else if er.contains::<Sprite>() {
        "🖼"
    } else if er.contains::<editor_runtime::Environment>() {
        "🌐"
    } else if er.contains::<Window>() {
        "🔳"
    } else if er.contains::<Node>() {
        "🔲"
    } else {
        "○"
    }
}

fn entity_context_menu(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity) {
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    use super::commands::{Cmd, key_text};
    let keyed = |ui: &egui::Ui, title: &str, cmd: Cmd| {
        let b = egui::Button::new(title.to_string());
        match key_text(ui.ctx(), cmd) {
            Some(k) => b.shortcut_text(k),
            None => b,
        }
    };
    if ui.add(keyed(ui, "Rename", Cmd::Rename)).clicked() {
        s.hierarchy.start_rename(world, e);
        ui.close();
    }
    if ui.add(keyed(ui, "Frame", Cmd::Frame)).clicked() {
        s.queue(move |w| {
            ops::frame_entities(w, &[e]);
        });
        ui.close();
    }
    if standalone && ui.add(keyed(ui, "Duplicate", Cmd::Duplicate)).clicked() {
        s.queue(move |w| {
            if !w.resource::<Selection>().contains(e) {
                w.resource_mut::<Selection>().set(e);
            }
            super::duplicate_selection(w);
        });
        ui.close();
    }
    if standalone {
        if world.get::<editor_runtime::Prefab>(e).is_some() {
            if ui
                .button("🔷 Open Prefab")
                .on_hover_text("Edit the prefab in Prefab Mode, in context (the scene stays visible around it); all instances update")
                .clicked()
            {
                s.queue(move |w| super::prefab_stage::open_in_context_from_ui(w, e));
                ui.close();
            }
            if ui.button("Open Prefab in Isolation").on_hover_text("Prefab Mode with only the prefab shown").clicked() {
                s.queue(move |w| {
                    if let Some(rel) = w.get::<editor_runtime::Prefab>(e).map(|p| p.path.clone()) {
                        super::prefab_stage::open_from_ui(w, &rel);
                    }
                });
                ui.close();
            }
            if ui.button("Select Prefab Asset").on_hover_text("Show the prefab file in the Assets panel").clicked() {
                if let Some(rel) = world.get::<editor_runtime::Prefab>(e).map(|p| p.path.clone()) {
                    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
                    super::object_field::ping_file(world, s, &rel, now);
                }
                ui.close();
            }
            super::prefab_stage::unpack_items(ui, s, e);
            super::prefab_stage::replace_menu(ui, world, s, e);
        } else if ui.button("🔷 Save as Prefab").on_hover_text("Save to assets/prefabs and replace with an instance").clicked() {
            s.queue(move |w| {
                if let Err(err) = crate::prefab_ops::create_prefab(w, e, None) {
                    crate::state::set_status(w, err);
                }
            });
            ui.close();
        }
    }
    if world.get::<ChildOf>(e).is_some() && ui.button("Unparent").clicked() {
        s.queue(move |w| {
            if ops::reparent(w, e, None, None).is_ok() {
                crate::history::commit(w, "Unparent");
            }
        });
        ui.close();
    }
    if world.get::<Visibility>(e).is_some() {
        let hidden = world.get::<Visibility>(e).is_some_and(|v| *v == Visibility::Hidden);
        if ui.button(if hidden { "Show" } else { "Hide" }).clicked() {
            s.queue(move |w| {
                if let Some(mut v) = w.get_mut::<Visibility>(e) {
                    *v = if hidden { Visibility::Inherited } else { Visibility::Hidden };
                }
                crate::history::commit(w, if hidden { "Show" } else { "Hide" });
            });
            ui.close();
        }
    }
    if ui.button("Copy entity id").clicked() {
        ui.ctx().copy_text(format!("{}", e.to_bits()));
        ui.close();
    }
    ui.separator();
    if ui.button("🗑 Delete (Del)").clicked() {
        s.queue(move |w| {
            if !w.resource::<Selection>().contains(e) {
                w.resource_mut::<Selection>().set(e);
            }
            super::delete_selection(w);
        });
        ui.close();
    }
    // As in Unity, the create items follow; what they make goes under this object.
    if standalone {
        ui.separator();
        ui.weak(format!("Create under {}", ops::entity_label(world, e)));
        super::create_menu(ui, s, Some(e));
    }
}
