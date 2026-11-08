//! Mesh element editing in the Scene view (Unity's ProBuilder): vertex /
//! edge / face selection, move / rotate / scale with the transform gizmo,
//! Shift+drag on the gizmo to extrude, and the operations (extrude, inset,
//! subdivide, connect, collapse, weld, detach, material slot, smoothing).
//!
//! The tool is on while `SceneTool::MeshEdit(entity)` (the ProMesh card's
//! Edit Mesh button, GameObject > ProBuilder > Edit Mesh, or
//! `editor.promesh_selection`). A small toolbar at the top of the Scene view
//! picks the element mode (keys 1-4: Object leaves the tool). Hovered
//! elements light up; a click selects, Shift+click adds or removes, a drag
//! draws a selection rectangle. Each operation is one undo step (a gizmo
//! drag is one step when the mouse is released). The geometry is
//! `editor_runtime::pro_mesh::ops`; this file only picks, draws and calls.

use std::collections::{HashMap, HashSet};

use bevy::math::{DMat4, DQuat, DVec3};
use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::pro_mesh::{ProMesh, ProShape, ops as mesh_ops};
use serde_json::{Value, json};
use transform_gizmo_egui::{
    Gizmo, GizmoConfig, GizmoInteraction, GizmoMode, GizmoOrientation, config::TransformPivotPoint, math::Transform as GTransform,
};

use super::{SceneTool, SceneView};
use crate::history::History;
use crate::promesh_ops::{self, Elements, MeshOp};
use crate::state::{EditorState, GizmoTool, Selection, set_status};
use crate::ui::EditorUiState;

/// Which elements clicks pick (ProBuilder's Vertex / Edge / Face modes;
/// Object mode is the tool turned off).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ElementMode {
    Vertex,
    Edge,
    #[default]
    Face,
}

impl ElementMode {
    pub fn name(self) -> &'static str {
        match self {
            ElementMode::Vertex => "vertex",
            ElementMode::Edge => "edge",
            ElementMode::Face => "face",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "vertex" | "vertices" => Some(ElementMode::Vertex),
            "edge" | "edges" => Some(ElementMode::Edge),
            "face" | "faces" => Some(ElementMode::Face),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Element {
    Vertex(u32),
    Edge([u32; 2]),
    Face(usize),
}

/// A gizmo drag in progress: where the gizmo started and the mesh then
/// (after the extrude when Shift started it), so each frame re-applies the
/// gizmo's whole motion to the start (no drift).
struct GizmoDrag {
    start: Mat4,
    base: ProMesh,
    verts: Vec<u32>,
    label: &'static str,
}

/// The element tool's state (selection, mode, operation amounts, its gizmo).
#[derive(Resource)]
pub struct MeshEditState {
    /// The object the selection belongs to.
    entity: Option<Entity>,
    pub mode: ElementMode,
    pub selection: Elements,
    gizmo: Gizmo,
    drag: Option<GizmoDrag>,
    /// Where the primary button went down in the view (a click or a rectangle).
    press: Option<egui::Pos2>,
    pub extrude: f32,
    pub inset: f32,
    pub weld: f32,
    pub slot: u32,
    pub group: u32,
    /// The selection's center on screen last frame (egui points), for the API.
    pub pivot_screen: Option<egui::Pos2>,
}

impl Default for MeshEditState {
    fn default() -> Self {
        MeshEditState {
            entity: None,
            mode: ElementMode::Face,
            selection: Elements::default(),
            gizmo: Gizmo::default(),
            drag: None,
            press: None,
            extrude: 0.5,
            inset: 0.1,
            weld: 0.01,
            slot: 1,
            group: 1,
            pivot_screen: None,
        }
    }
}

impl MeshEditState {
    fn reset_for(&mut self, e: Entity) {
        self.entity = Some(e);
        self.selection = Elements::default();
        self.drag = None;
        self.press = None;
        self.pivot_screen = None;
    }

    /// Drop elements the mesh no longer has (after undo, an API edit...).
    fn retain_valid(&mut self, pm: &ProMesh) {
        let (nv, nf) = (pm.positions.len() as u32, pm.faces.len());
        self.selection.faces.retain(|&f| f < nf);
        self.selection.vertices.retain(|&v| v < nv);
        self.selection.edges.retain(|e| e[0] < nv && e[1] < nv);
    }

    /// Switch modes, carrying the selection over (faces -> their edges or
    /// vertices; vertices -> the edges and faces they fully cover).
    fn set_mode(&mut self, mode: ElementMode, pm: &ProMesh) {
        if mode == self.mode {
            return;
        }
        let verts: HashSet<u32> = self.selection.all_vertices(pm).into_iter().collect();
        let mut sel = Elements::default();
        match mode {
            ElementMode::Vertex => sel.vertices = verts.into_iter().collect(),
            ElementMode::Edge => {
                sel.edges = if self.selection.faces.is_empty() {
                    pm.edges().into_iter().filter(|e| verts.contains(&e[0]) && verts.contains(&e[1])).collect()
                } else {
                    let mut e: Vec<[u32; 2]> = self
                        .selection
                        .faces
                        .iter()
                        .filter_map(|&f| pm.faces.get(f))
                        .flat_map(|f| f.edges().map(|(a, b)| mesh_ops::edge_key(a, b)))
                        .collect();
                    e.sort_unstable();
                    e.dedup();
                    e
                }
            }
            ElementMode::Face => {
                sel.faces = (0..pm.faces.len())
                    .filter(|&f| !verts.is_empty() && pm.faces[f].indices.iter().all(|v| verts.contains(v)))
                    .collect()
            }
        }
        sel.vertices.sort_unstable();
        self.selection = sel;
        self.mode = mode;
    }

    fn select_all(&mut self, pm: &ProMesh) {
        self.selection = Elements::default();
        match self.mode {
            ElementMode::Vertex => self.selection.vertices = mesh_ops::vertices_of_faces(pm, &(0..pm.faces.len()).collect::<Vec<_>>()),
            ElementMode::Edge => self.selection.edges = pm.edges(),
            ElementMode::Face => self.selection.faces = (0..pm.faces.len()).collect(),
        }
    }

    fn contains(&self, el: Element) -> bool {
        match el {
            Element::Vertex(v) => self.selection.vertices.contains(&v),
            Element::Edge(e) => self.selection.edges.contains(&e),
            Element::Face(f) => self.selection.faces.contains(&f),
        }
    }

    fn toggle(&mut self, el: Element) {
        fn flip<T: PartialEq>(list: &mut Vec<T>, x: T) {
            match list.iter().position(|y| *y == x) {
                Some(i) => {
                    list.remove(i);
                }
                None => list.push(x),
            }
        }
        match el {
            Element::Vertex(v) => flip(&mut self.selection.vertices, v),
            Element::Edge(e) => flip(&mut self.selection.edges, e),
            Element::Face(f) => flip(&mut self.selection.faces, f),
        }
    }

    fn add(&mut self, el: Element) {
        if !self.contains(el) {
            self.toggle(el);
        }
    }
}

/// An operation changed the object's mesh outside the Scene view (the API):
/// the element selection becomes what the operation left selected.
pub fn selection_changed(world: &mut World, e: Entity, sel: &Elements) {
    let mut st = world.get_resource_or_insert_with(MeshEditState::default);
    if st.entity != Some(e) {
        st.reset_for(e);
    }
    st.drag = None;
    st.selection = sel.clone();
    if !sel.faces.is_empty() {
        st.mode = ElementMode::Face;
    } else if !sel.edges.is_empty() {
        st.mode = ElementMode::Edge;
    } else if !sel.vertices.is_empty() {
        st.mode = ElementMode::Vertex;
    }
}

const SELECTED: egui::Color32 = egui::Color32::from_rgb(255, 160, 40);
const HOVERED: egui::Color32 = egui::Color32::from_rgb(110, 190, 255);
/// How close (points) the pointer must be to pick a vertex / an edge.
const PICK_VERTEX: f32 = 10.0;
const PICK_EDGE: f32 = 7.0;
/// A press that moves further than this is a rectangle, not a click.
const DRAG: f32 = 4.0;

/// World <-> Scene view points (the camera's projection into the view rect).
struct Proj {
    clip_from_world: Mat4,
    world_from_clip: Mat4,
    rect: egui::Rect,
}

impl Proj {
    fn new(camera: &Camera, cam_t: &GlobalTransform, rect: egui::Rect) -> Self {
        let clip_from_world = camera.clip_from_view() * cam_t.to_matrix().inverse();
        Proj { clip_from_world, world_from_clip: clip_from_world.inverse(), rect }
    }

    fn to_screen(&self, p: Vec3) -> Option<egui::Pos2> {
        let c = self.clip_from_world * p.extend(1.0);
        if c.w <= 1e-6 {
            return None;
        }
        let n = c.truncate() / c.w;
        Some(egui::pos2(self.rect.min.x + (n.x + 1.0) * 0.5 * self.rect.width(), self.rect.min.y + (1.0 - n.y) * 0.5 * self.rect.height()))
    }

    /// The ray under a screen point (Bevy's depth is reversed: near = 1).
    fn ray(&self, s: egui::Pos2) -> Option<(Vec3, Vec3)> {
        let nx = (s.x - self.rect.min.x) / self.rect.width() * 2.0 - 1.0;
        let ny = 1.0 - (s.y - self.rect.min.y) / self.rect.height() * 2.0;
        let near = self.world_from_clip.project_point3(Vec3::new(nx, ny, 1.0));
        let farther = self.world_from_clip.project_point3(Vec3::new(nx, ny, 0.5));
        Some((near, (farther - near).try_normalize()?))
    }
}

fn ray_triangle(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-20 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > 0.0).then_some(t)
}

/// The mesh as the Scene view sees it this frame.
struct Geometry {
    proj: Proj,
    world: Vec<Vec3>,
    screen: Vec<Option<egui::Pos2>>,
    /// Faces turned towards the camera.
    front: Vec<bool>,
    /// (face, triangle in position indices)
    tris: Vec<(usize, [u32; 3])>,
    /// Edges next to a front face (the wireframe drawn).
    edges: Vec<([u32; 2], bool)>,
    centers: Vec<Vec3>,
}

impl Geometry {
    fn new(pm: &ProMesh, gt: &GlobalTransform, view: &SceneView) -> Self {
        let proj = Proj::new(view.camera, view.camera_transform, view.rect);
        let m = gt.to_matrix();
        let normal_m = Mat3::from_mat4(m).inverse().transpose();
        let world: Vec<Vec3> = pm.positions.iter().map(|p| m.transform_point3(*p)).collect();
        let screen = world.iter().map(|p| proj.to_screen(*p)).collect();
        let mut front = Vec::with_capacity(pm.faces.len());
        let mut centers = Vec::with_capacity(pm.faces.len());
        let mut tris = Vec::new();
        for f in 0..pm.faces.len() {
            let c = m.transform_point3(pm.face_center(f));
            centers.push(c);
            let n = normal_m * pm.face_normal(f);
            let facing = proj.to_screen(c).and_then(|s| proj.ray(s)).is_some_and(|(_, d)| n.dot(d) < 0.0);
            front.push(facing);
            tris.extend(pm.face_triangles(f).into_iter().map(|t| (f, t)));
        }
        let mut by_edge: HashMap<[u32; 2], bool> = HashMap::new();
        for (f, face) in pm.faces.iter().enumerate() {
            for (a, b) in face.edges() {
                *by_edge.entry(mesh_ops::edge_key(a, b)).or_default() |= front[f];
            }
        }
        let mut edges: Vec<([u32; 2], bool)> = by_edge.into_iter().collect();
        edges.sort_unstable_by_key(|(e, _)| *e);
        Geometry { proj, world, screen, front, tris, edges, centers }
    }

    fn tri_world(&self, t: &[u32; 3]) -> (Vec3, Vec3, Vec3) {
        (self.world[t[0] as usize], self.world[t[1] as usize], self.world[t[2] as usize])
    }

    /// Nothing of the mesh is in front of world point `p` (seen from the camera).
    fn visible(&self, p: Vec3) -> bool {
        let Some((o, d)) = self.proj.to_screen(p).and_then(|s| self.proj.ray(s)) else { return false };
        let t = (p - o).dot(d);
        let eps = t.abs() * 1e-3 + 1e-4;
        !self.tris.iter().any(|(_, tri)| {
            let (a, b, c) = self.tri_world(tri);
            ray_triangle(o, d, a, b, c).is_some_and(|h| h < t - eps)
        })
    }

    /// The face under a screen point (nearest hit).
    fn face_at(&self, s: egui::Pos2) -> Option<usize> {
        let (o, d) = self.proj.ray(s)?;
        let mut best: Option<(f32, usize)> = None;
        for (f, tri) in &self.tris {
            let (a, b, c) = self.tri_world(tri);
            if let Some(t) = ray_triangle(o, d, a, b, c)
                && best.is_none_or(|(bt, _)| t < bt)
            {
                best = Some((t, *f));
            }
        }
        best.map(|(_, f)| f)
    }

    fn pick(&self, s: egui::Pos2, mode: ElementMode) -> Option<Element> {
        match mode {
            ElementMode::Face => self.face_at(s).map(Element::Face),
            ElementMode::Vertex => {
                let mut near: Vec<(f32, u32)> = self
                    .screen
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| p.map(|p| (p.distance(s), i as u32)))
                    .filter(|(d, _)| *d <= PICK_VERTEX)
                    .collect();
                near.sort_by(|a, b| a.0.total_cmp(&b.0));
                near.into_iter().find(|(_, v)| self.visible(self.world[*v as usize])).map(|(_, v)| Element::Vertex(v))
            }
            ElementMode::Edge => {
                let mut near: Vec<(f32, [u32; 2], f32)> = Vec::new();
                for (e, _) in &self.edges {
                    let (Some(a), Some(b)) = (self.screen[e[0] as usize], self.screen[e[1] as usize]) else { continue };
                    let ab = b - a;
                    let k = if ab.length_sq() > 0.0 { ((s - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
                    let d = (a + ab * k).distance(s);
                    if d <= PICK_EDGE {
                        near.push((d, *e, k));
                    }
                }
                near.sort_by(|a, b| a.0.total_cmp(&b.0));
                near.into_iter()
                    .find(|(_, e, k)| self.visible(self.world[e[0] as usize].lerp(self.world[e[1] as usize], *k)))
                    .map(|(_, e, _)| Element::Edge(e))
            }
        }
    }

    /// Visible elements inside a screen rectangle.
    fn in_rect(&self, pm: &ProMesh, r: egui::Rect, mode: ElementMode) -> Vec<Element> {
        match mode {
            ElementMode::Vertex => {
                let used: HashSet<u32> = pm.faces.iter().flat_map(|f| f.indices.iter().copied()).collect();
                (0..self.world.len() as u32)
                    .filter(|v| used.contains(v) && self.screen[*v as usize].is_some_and(|p| r.contains(p)))
                    .filter(|v| self.visible(self.world[*v as usize]))
                    .map(Element::Vertex)
                    .collect()
            }
            ElementMode::Edge => self
                .edges
                .iter()
                .filter(|(e, _)| e.iter().all(|&v| self.screen[v as usize].is_some_and(|p| r.contains(p))))
                .filter(|(e, _)| self.visible((self.world[e[0] as usize] + self.world[e[1] as usize]) * 0.5))
                .map(|(e, _)| Element::Edge(*e))
                .collect(),
            ElementMode::Face => (0..self.centers.len())
                .filter(|&f| self.front[f] && self.proj.to_screen(self.centers[f]).is_some_and(|p| r.contains(p)))
                .filter(|&f| self.visible(self.centers[f]))
                .map(Element::Face)
                .collect(),
        }
    }
}

/// What the toolbar or a key asked for.
#[derive(Clone, Copy, Debug)]
enum Action {
    Exit,
    Mode(ElementMode),
    SelectAll,
    Op(MeshOp),
    /// Delete in vertex / edge mode: the faces those elements touch.
    DeleteTouching,
}

fn gizmo_to_bevy(g: &GTransform) -> Transform {
    Transform {
        translation: DVec3::from(g.translation).as_vec3(),
        rotation: DQuat::from(g.rotation).as_quat().normalize(),
        scale: DVec3::from(g.scale).as_vec3(),
    }
}

fn bevy_to_gizmo(t: &Transform) -> GTransform {
    GTransform::from_scale_rotation_translation(t.scale.as_dvec3(), t.rotation.as_dquat(), t.translation.as_dvec3())
}

/// The Scene view's input while this tool is on; true when it used the
/// pointer (its toolbar, its gizmo, a click or rectangle on the mesh): the
/// Scene view then skips object click-select and its own rectangle. The
/// camera keeps its buttons (right / middle mouse, Alt + left) otherwise.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView, mesh: Entity) -> bool {
    let Some(pm) = world.get::<ProMesh>(mesh).cloned() else {
        // Not (or no longer) a ProBuilder mesh, e.g. an undone ProBuilderize.
        s.scene_tool = SceneTool::None;
        return false;
    };
    let gt = world.get::<GlobalTransform>(mesh).copied().unwrap_or_default();
    let mut st = world.remove_resource::<MeshEditState>().unwrap_or_default();
    if st.entity != Some(mesh) {
        st.reset_for(mesh);
    }
    st.retain_valid(&pm);
    let used = edit(ui, world, s, view, mesh, pm, gt, &mut st);
    world.insert_resource(st);
    used
}

#[allow(clippy::too_many_arguments)]
fn edit(
    ui: &mut egui::Ui,
    world: &mut World,
    s: &mut EditorUiState,
    view: &SceneView,
    mesh: Entity,
    pm: ProMesh,
    gt: GlobalTransform,
    st: &mut MeshEditState,
) -> bool {
    let ctx = ui.ctx().clone();
    let (bar, mut action) = toolbar(ui, view.rect, st, &pm);
    if action.is_none() && !ctx.egui_wants_keyboard_input() {
        action = keys(ui, st.mode, st);
    }
    match action {
        Some(Action::Exit) => {
            s.scene_tool = SceneTool::None;
            st.drag = None;
            st.press = None;
            return true;
        }
        Some(Action::Mode(m)) => st.set_mode(m, &pm),
        Some(Action::SelectAll) => st.select_all(&pm),
        Some(Action::Op(op)) => run_op(world, mesh, op, st),
        Some(Action::DeleteTouching) => {
            let touched = faces_touching(&pm, st);
            if touched.is_empty() {
                set_status(world, "Delete: select faces (or vertices / edges of faces) first");
            } else {
                st.selection = Elements { faces: touched, ..default() };
                run_op(world, mesh, MeshOp::Delete, st);
            }
        }
        None => {}
    }
    // An operation may have changed the mesh.
    let Some(pm) = world.get::<ProMesh>(mesh).cloned() else { return true };
    st.retain_valid(&pm);
    let geo = Geometry::new(&pm, &gt, view);

    let (pos, pressed, down, shift, alt) = ui.input(|i| {
        (i.pointer.hover_pos(), i.pointer.primary_pressed(), i.pointer.primary_down(), i.modifiers.shift, i.modifiers.alt)
    });
    let over_bar = pos.is_some_and(|p| bar.contains(p));
    let gizmo_busy = gizmo(ui, world, view, mesh, &pm, &gt, st, over_bar);

    // ---- hover, click and rectangle selection -------------------------------
    let free = view.pointer_in && !over_bar && !gizmo_busy && st.drag.is_none() && !alt;
    if pressed && free {
        st.press = pos;
    }
    // A primary-button press of ours is under way (or ends this frame).
    let pressing = st.press.is_some();
    let moved = st.press.zip(pos).is_some_and(|(a, b)| a.distance(b) > DRAG);
    let hover = if free && !moved { pos.and_then(|p| geo.pick(p, st.mode)) } else { None };
    let painter = ui.painter_at(view.rect);
    if let Some(start) = st.press {
        let now = pos.unwrap_or(start);
        let r = egui::Rect::from_two_pos(start, now).intersect(view.rect);
        if down {
            if moved {
                painter.rect_filled(r, 0.0f32, SELECTED.gamma_multiply(0.12));
                painter.rect_stroke(r, 0.0f32, egui::Stroke::new(1.0f32, SELECTED), egui::StrokeKind::Inside);
            }
        } else {
            st.press = None;
            if moved {
                let hits = geo.in_rect(&pm, r, st.mode);
                if !shift {
                    st.selection = Elements::default();
                }
                for h in hits {
                    st.add(h);
                }
            } else {
                match geo.pick(now, st.mode) {
                    Some(el) if shift => st.toggle(el),
                    Some(el) => {
                        st.selection = Elements::default();
                        st.add(el);
                    }
                    None if !shift => st.selection = Elements::default(),
                    None => {}
                }
            }
        }
    }
    draw(&painter, &pm, &geo, st, hover);
    (over_bar && view.pointer_in) || gizmo_busy || pressing || action.is_some()
}

/// Faces that use the selected vertices / edges / faces (Delete outside face mode).
fn faces_touching(pm: &ProMesh, st: &MeshEditState) -> Vec<usize> {
    match st.mode {
        ElementMode::Face => st.selection.faces.clone(),
        ElementMode::Vertex => {
            let v: HashSet<u32> = st.selection.vertices.iter().copied().collect();
            (0..pm.faces.len()).filter(|&f| pm.faces[f].indices.iter().any(|i| v.contains(i))).collect()
        }
        ElementMode::Edge => {
            let e: HashSet<[u32; 2]> = st.selection.edges.iter().copied().collect();
            (0..pm.faces.len()).filter(|&f| pm.faces[f].edges().any(|(a, b)| e.contains(&mesh_ops::edge_key(a, b)))).collect()
        }
    }
}

/// Run an operation on the selection: one undo step, the selection becomes its result.
fn run_op(world: &mut World, mesh: Entity, op: MeshOp, st: &mut MeshEditState) {
    match promesh_ops::apply_op(world, mesh, op, &st.selection) {
        Ok(r) => {
            st.selection = r.selected;
            st.drag = None;
            if let Some(n) = r.new_object {
                let name = crate::ops::entity_label(world, n);
                set_status(world, format!("Detached the faces to '{name}'"));
            }
            crate::history::commit(world, op.label());
        }
        Err(e) => set_status(world, e),
    }
}

/// The transform gizmo on the selection (pivot at its center). Returns
/// whether it has the pointer (hovered or dragged).
#[allow(clippy::too_many_arguments)]
fn gizmo(
    ui: &mut egui::Ui,
    world: &mut World,
    view: &SceneView,
    mesh: Entity,
    pm: &ProMesh,
    gt: &GlobalTransform,
    st: &mut MeshEditState,
    over_bar: bool,
) -> bool {
    let verts = st.selection.all_vertices(pm);
    if verts.is_empty() {
        st.drag = None;
        st.pivot_screen = None;
        return false;
    }
    let state = world.resource::<EditorState>().clone();
    let to_world = gt.to_matrix();
    let pivot = verts.iter().map(|&v| to_world.transform_point3(pm.positions[v as usize])).sum::<Vec3>() / verts.len() as f32;
    let rotation = if state.local_space { gt.to_scale_rotation_translation().1 } else { Quat::IDENTITY };
    let target = Transform { translation: pivot, rotation, scale: Vec3::ONE };
    st.pivot_screen = Proj::new(view.camera, view.camera_transform, view.rect).to_screen(pivot);
    let modes = match state.tool {
        GizmoTool::Rotate => GizmoMode::all_rotate(),
        GizmoTool::Scale => GizmoMode::all_scale(),
        // (The Select tool moves elements too: they have no other handle.)
        GizmoTool::Translate | GizmoTool::Select => GizmoMode::all_translate(),
    };
    let (cursor, alt, ctrl, pressed, down, shift) = ui.input(|i| {
        (
            i.pointer.hover_pos().unwrap_or_default(),
            i.modifiers.alt,
            i.modifiers.ctrl,
            i.pointer.button_pressed(egui::PointerButton::Primary),
            i.pointer.button_down(egui::PointerButton::Primary),
            i.modifiers.shift,
        )
    });
    let config = GizmoConfig {
        view_matrix: view.camera_transform.to_matrix().inverse().as_dmat4().into(),
        projection_matrix: DMat4::from(view.camera.clip_from_view().as_dmat4()).into(),
        viewport: view.rect,
        modes,
        orientation: if state.local_space { GizmoOrientation::Local } else { GizmoOrientation::Global },
        pivot_point: TransformPivotPoint::MedianPoint,
        snapping: state.snapping != ctrl,
        snap_distance: state.snap_translate,
        snap_angle: state.snap_rotate_degrees.to_radians(),
        snap_scale: state.snap_scale,
        pixels_per_point: ui.ctx().pixels_per_point(),
        ..*st.gizmo.config()
    };
    st.gizmo.update_config(config);
    let hovered = view.pointer_in && !alt && !over_bar && st.press.is_none();
    let result = st.gizmo.update(
        GizmoInteraction { cursor_pos: (cursor.x, cursor.y), hovered, drag_started: hovered && pressed, dragging: down },
        &[bevy_to_gizmo(&target)],
    );
    let focused = st.gizmo.is_focused();
    if let Some((_, moved)) = result {
        if st.drag.is_none() {
            // The drag starts: with Shift, extrude first and move the new elements (ProBuilder).
            let mut base = pm.clone();
            let mut moving = verts.clone();
            let mut label = "Move Elements";
            if shift {
                match st.mode {
                    ElementMode::Face if !st.selection.faces.is_empty() => {
                        let faces = mesh_ops::extrude_faces(&mut base, &st.selection.faces, 0.0);
                        moving = mesh_ops::vertices_of_faces(&base, &faces);
                        st.selection.faces = faces;
                        label = "Extrude Faces";
                    }
                    ElementMode::Edge if !st.selection.edges.is_empty() => {
                        let edges = mesh_ops::extrude_edges(&mut base, &st.selection.edges, 0.0);
                        if !edges.is_empty() {
                            moving = mesh_ops::vertices_of_edges(&edges);
                            st.selection.edges = edges;
                            label = "Extrude Edges";
                        }
                    }
                    _ => {}
                }
            }
            st.drag = Some(GizmoDrag { start: target.to_matrix(), base, verts: moving, label });
        }
        if let (Some(drag), Some(g)) = (&st.drag, moved.first()) {
            // The gizmo's motion since the drag started, in the mesh's own space.
            let delta = to_world.inverse() * gizmo_to_bevy(g).to_matrix() * drag.start.inverse() * to_world;
            let mut out = drag.base.clone();
            for &v in &drag.verts {
                if let Some(p) = out.positions.get_mut(v as usize) {
                    *p = delta.transform_point3(drag.base.positions[v as usize]);
                }
            }
            promesh_ops::write_mesh(world, mesh, out);
            world.resource_mut::<History>().request_commit(drag.label);
        }
    }
    if st.drag.is_some() && !down {
        // Let go: the undo step was asked for while dragging.
        st.drag = None;
    }
    let draw = st.gizmo.draw();
    if !draw.vertices.is_empty() {
        ui.painter_at(view.rect).add(egui::Mesh {
            indices: draw.indices,
            vertices: draw
                .vertices
                .into_iter()
                .zip(draw.colors)
                .map(|(pos, [r, g, b, a])| egui::epaint::Vertex {
                    pos: pos.into(),
                    uv: egui::Pos2::ZERO,
                    color: egui::Rgba::from_rgba_premultiplied(r, g, b, a).into(),
                })
                .collect(),
            ..Default::default()
        });
    }
    focused || st.drag.is_some()
}

/// The wireframe, the selection and the hovered element.
fn draw(painter: &egui::Painter, pm: &ProMesh, geo: &Geometry, st: &MeshEditState, hover: Option<Element>) {
    let wire = egui::Stroke::new(1.0f32, egui::Color32::from_white_alpha(90));
    for (e, front) in &geo.edges {
        if let (true, Some(a), Some(b)) = (*front, geo.screen[e[0] as usize], geo.screen[e[1] as usize]) {
            painter.line_segment([a, b], wire);
        }
    }
    let fill_face = |f: usize, color: egui::Color32| {
        let mut mesh = egui::Mesh::default();
        for (_, t) in geo.tris.iter().filter(|(face, _)| *face == f) {
            let pts: Option<Vec<egui::Pos2>> = t.iter().map(|&v| geo.screen[v as usize]).collect();
            let Some(pts) = pts else { continue };
            let base = mesh.vertices.len() as u32;
            for p in pts {
                mesh.colored_vertex(p, color);
            }
            mesh.add_triangle(base, base + 1, base + 2);
        }
        painter.add(mesh);
    };
    let edge_line = |e: [u32; 2], color: egui::Color32, width: f32| {
        if let (Some(a), Some(b)) = (geo.screen[e[0] as usize], geo.screen[e[1] as usize]) {
            painter.line_segment([a, b], egui::Stroke::new(width, color));
        }
    };
    match st.mode {
        ElementMode::Face => {
            for &f in &st.selection.faces {
                fill_face(f, SELECTED.gamma_multiply(0.35));
                if let Some(face) = pm.faces.get(f) {
                    for (a, b) in face.edges() {
                        edge_line([a, b], SELECTED, 2.0);
                    }
                }
            }
            if let Some(Element::Face(f)) = hover {
                fill_face(f, HOVERED.gamma_multiply(0.3));
            }
        }
        ElementMode::Edge => {
            for &e in &st.selection.edges {
                edge_line(e, SELECTED, 3.0);
            }
            if let Some(Element::Edge(e)) = hover {
                edge_line(e, HOVERED, 3.0);
            }
        }
        ElementMode::Vertex => {
            let mut shown: HashSet<u32> = HashSet::new();
            for (f, face) in pm.faces.iter().enumerate() {
                if geo.front[f] {
                    shown.extend(face.indices.iter().copied());
                }
            }
            for v in shown {
                if let Some(p) = geo.screen[v as usize] {
                    painter.circle_filled(p, 2.5, egui::Color32::from_white_alpha(200));
                }
            }
            for &v in &st.selection.vertices {
                if let Some(p) = geo.screen.get(v as usize).copied().flatten() {
                    painter.circle(p, 4.5, SELECTED, egui::Stroke::new(1.0f32, egui::Color32::BLACK));
                }
            }
            if let Some(Element::Vertex(v)) = hover
                && let Some(p) = geo.screen[v as usize]
            {
                painter.circle(p, 5.5, HOVERED, egui::Stroke::new(1.0f32, egui::Color32::BLACK));
            }
        }
    }
}

/// Keys while the tool is on (when no text field has the keyboard).
fn keys(ui: &mut egui::Ui, mode: ElementMode, st: &MeshEditState) -> Option<Action> {
    use egui::{Key, Modifiers};
    let k = |m: Modifiers, key: Key| ui.input_mut(|i| i.consume_key(m, key));
    if k(Modifiers::NONE, Key::Num1) {
        return Some(Action::Exit);
    }
    for (key, m) in [(Key::Num2, ElementMode::Vertex), (Key::Num3, ElementMode::Edge), (Key::Num4, ElementMode::Face)] {
        if k(Modifiers::NONE, key) {
            return Some(Action::Mode(m));
        }
    }
    if k(Modifiers::COMMAND, Key::A) {
        return Some(Action::SelectAll);
    }
    // Delete is ours in every mode (it would delete the whole object otherwise).
    if k(Modifiers::NONE, Key::Delete) || k(Modifiers::NONE, Key::Backspace) {
        return Some(if mode == ElementMode::Face { Action::Op(MeshOp::Delete) } else { Action::DeleteTouching });
    }
    if mode != ElementMode::Vertex && k(Modifiers::COMMAND, Key::E) {
        return Some(Action::Op(MeshOp::Extrude(st.extrude)));
    }
    match mode {
        ElementMode::Face => {
            if k(Modifiers::NONE, Key::I) {
                return Some(Action::Op(MeshOp::Inset(st.inset)));
            }
            if k(Modifiers::ALT, Key::N) {
                return Some(Action::Op(MeshOp::Flip));
            }
            if k(Modifiers::ALT, Key::S) {
                return Some(Action::Op(MeshOp::Subdivide));
            }
            if k(Modifiers::ALT, Key::D) {
                return Some(Action::Op(MeshOp::Detach));
            }
        }
        ElementMode::Edge => {
            if k(Modifiers::ALT, Key::E) {
                return Some(Action::Op(MeshOp::Connect));
            }
        }
        ElementMode::Vertex => {
            if k(Modifiers::ALT, Key::C) {
                return Some(Action::Op(MeshOp::Collapse));
            }
            if k(Modifiers::ALT, Key::V) {
                return Some(Action::Op(MeshOp::Weld(st.weld)));
            }
        }
    }
    None
}

/// The overlay toolbar at the top of the Scene view. Returns its rectangle
/// (the pointer over it is not the scene's) and what was clicked.
fn toolbar(ui: &mut egui::Ui, view: egui::Rect, st: &mut MeshEditState, pm: &ProMesh) -> (egui::Rect, Option<Action>) {
    let area = egui::Rect::from_min_max(
        egui::pos2(view.min.x + 48.0, view.min.y + 6.0),
        egui::pos2((view.max.x - 110.0).max(view.min.x + 60.0), view.max.y),
    );
    let mut action = None;
    let r = ui.scope_builder(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Center)), |ui| {
        egui::Frame::new()
            .fill(ui.visuals().panel_fill.gamma_multiply(0.92))
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(4))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 3.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("ProBuilder").strong());
                    if ui.button("Object").on_hover_text("Back to object editing (1 or Esc)").clicked() {
                        action = Some(Action::Exit);
                    }
                    for (m, label, key) in [(ElementMode::Vertex, "Vertex", 2), (ElementMode::Edge, "Edge", 3), (ElementMode::Face, "Face", 4)] {
                        let b = egui::Button::new(label).selected(st.mode == m);
                        if ui.add(b).on_hover_text(format!("Select {}s ({key})", label.to_lowercase())).clicked() {
                            action = Some(Action::Mode(m));
                        }
                    }
                    ui.separator();
                    let count = match st.mode {
                        ElementMode::Vertex => format!("{} of {} vertices", st.selection.vertices.len(), pm.positions.len()),
                        ElementMode::Edge => format!("{} edges selected", st.selection.edges.len()),
                        ElementMode::Face => format!("{} of {} faces", st.selection.faces.len(), pm.faces.len()),
                    };
                    ui.weak(count).on_hover_text(
                        "Click: select · Shift+click: add / remove · drag: rectangle · Ctrl+A: all\n\
                         W / E / R: move / rotate / scale · Shift+drag the move arrows: extrude",
                    );
                });
                ui.horizontal(|ui| {
                    let amount = |ui: &mut egui::Ui, v: &mut f32, tip: &str| {
                        ui.add(egui::DragValue::new(v).speed(0.01).range(0.0..=100.0).max_decimals(3)).on_hover_text(tip);
                    };
                    match st.mode {
                        ElementMode::Face => {
                            if ui.button("Extrude").on_hover_text("Extrude the faces (Ctrl+E; or Shift+drag the gizmo)").clicked() {
                                action = Some(Action::Op(MeshOp::Extrude(st.extrude)));
                            }
                            amount(ui, &mut st.extrude, "Extrude distance");
                            if ui.button("Inset").on_hover_text("A smaller copy of each face inside it (I)").clicked() {
                                action = Some(Action::Op(MeshOp::Inset(st.inset)));
                            }
                            amount(ui, &mut st.inset, "Inset amount");
                            for (label, tip, op) in [
                                ("Subdivide", "Split each face into quads around its center (Alt+S)", MeshOp::Subdivide),
                                ("Flip", "Flip the faces' normals (Alt+N)", MeshOp::Flip),
                                ("Delete", "Delete the faces (Delete)", MeshOp::Delete),
                                ("Detach", "Move the faces to a new object (Alt+D)", MeshOp::Detach),
                            ] {
                                if ui.button(label).on_hover_text(tip).clicked() {
                                    action = Some(Action::Op(op));
                                }
                            }
                        }
                        ElementMode::Edge => {
                            if ui.button("Extrude").on_hover_text("New faces off open edges (Ctrl+E; or Shift+drag the gizmo)").clicked() {
                                action = Some(Action::Op(MeshOp::Extrude(st.extrude)));
                            }
                            amount(ui, &mut st.extrude, "Extrude distance");
                            if ui.button("Connect").on_hover_text("Join the midpoints of selected edges across their faces (Alt+E)").clicked() {
                                action = Some(Action::Op(MeshOp::Connect));
                            }
                        }
                        ElementMode::Vertex => {
                            if ui.button("Collapse").on_hover_text("Merge the vertices into one at their center (Alt+C)").clicked() {
                                action = Some(Action::Op(MeshOp::Collapse));
                            }
                            if ui.button("Weld").on_hover_text("Merge vertices closer than the distance (Alt+V)").clicked() {
                                action = Some(Action::Op(MeshOp::Weld(st.weld)));
                            }
                            amount(ui, &mut st.weld, "Weld distance");
                        }
                    }
                });
                if st.mode == ElementMode::Face {
                    ui.horizontal(|ui| {
                        ui.label("Material slot");
                        ui.add(egui::DragValue::new(&mut st.slot).range(0..=63)).on_hover_text("0 = the object's own material");
                        if ui.button("Set").on_hover_text("Give the faces this material slot (Inspector: Material slots)").clicked() {
                            action = Some(Action::Op(MeshOp::SetMaterial(st.slot)));
                        }
                        ui.separator();
                        ui.label("Smoothing");
                        ui.add(egui::DragValue::new(&mut st.group).range(1..=255)).on_hover_text("Smoothing group");
                        if ui.button("Smooth").on_hover_text("Faces in one group share normals: soft edges between them").clicked() {
                            action = Some(Action::Op(MeshOp::SetSmoothing(st.group)));
                        }
                        if ui.button("Hard").on_hover_text("Flat faces: hard edges (smoothing group 0)").clicked() {
                            action = Some(Action::Op(MeshOp::SetSmoothing(0)));
                        }
                    });
                }
            })
            .response
            .rect
    });
    (r.inner, action)
}

// ---------------------------------------------------------------------------
// Inspector card and menu
// ---------------------------------------------------------------------------

/// The ProMesh card in the Inspector (instead of its long arrays): counts,
/// Edit Mesh, Export to GLB and the material slots.
pub fn inspector_card(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity) {
    let Some(pm) = world.get::<ProMesh>(e) else { return };
    let (verts, faces, mut slots) = (pm.positions.len(), pm.faces.len(), pm.materials.clone());
    ui.label(format!("{verts} vertices, {faces} faces"));
    let on = s.scene_tool == SceneTool::MeshEdit(e);
    ui.horizontal(|ui| {
        let edit = egui::Button::new("✏ Edit Mesh").selected(on);
        if ui
            .add(edit)
            .on_hover_text("Select and move vertices, edges and faces in the Scene view; extrude, inset, subdivide... (ProBuilder)")
            .clicked()
        {
            s.scene_tool = if on { SceneTool::None } else { SceneTool::MeshEdit(e) };
            world.resource_mut::<Selection>().set(e);
        }
        if ui.button("Export to GLB").on_hover_text("Write the mesh and its materials to models/<name>.glb").clicked() {
            s.queue(move |w| match promesh_ops::export_glb(w, e, None) {
                Ok(rel) => set_status(w, format!("Exported {rel}")),
                Err(err) => set_status(w, format!("Export to GLB failed: {err}")),
            });
        }
    });
    if world.get::<ProShape>(e).is_some() {
        ui.weak("Made from a shape: its parameters are in the ProShape card. Editing the mesh keeps it as it is (the shape is baked).");
    }
    ui.label("Material slots");
    let mut changed = false;
    if slots.is_empty() {
        slots.push(String::new());
    }
    for (i, path) in slots.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.label(format!("{i}"));
            let hint = if i == 0 { "(the object's material)" } else { "materials/name.material.ron" };
            let w = (ui.available_width() - 8.0).max(60.0);
            changed |= ui.add(egui::TextEdit::singleline(path).hint_text(hint).desired_width(w)).changed();
        });
    }
    ui.horizontal(|ui| {
        if ui.small_button("+ Slot").on_hover_text("Add a material slot (faces get it with Set in Face mode)").clicked() {
            slots.push(String::new());
            changed = true;
        }
        if slots.len() > 1 && ui.small_button("Remove Slot").on_hover_text("Remove the last slot (its faces use the object's material)").clicked() {
            slots.pop();
            changed = true;
        }
    });
    if changed && world.get::<ProMesh>(e).is_some() {
        if let Some(mut pm) = world.get_mut::<ProMesh>(e) {
            pm.materials = slots;
        }
        world.resource_mut::<History>().request_commit("Edit Material Slots");
    }
}

/// GameObject > ProBuilder: New Shape, ProBuilderize, Edit Mesh, Export to GLB.
pub fn probuilder_menu(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    ui.menu_button("New Shape", |ui| {
        for name in ProShape::NAMES {
            let Some(shape) = ProShape::from_name(name) else { continue };
            if ui.button(shape.kind_name()).on_hover_text("Its parameters are in the Inspector (ProShape card)").clicked() {
                s.queue(move |w| {
                    let e = promesh_ops::create_shape(w, shape, None, None, None);
                    w.resource_mut::<Selection>().set(e);
                    crate::history::commit(w, "Create Shape");
                });
            }
        }
    });
    let primary = world.resource::<Selection>().primary();
    let can = primary.is_some_and(|e| promesh_ops::can_probuilderize(world, e));
    let r = ui
        .add_enabled(can, egui::Button::new("ProBuilderize"))
        .on_hover_text("Turn the selected primitive, mesh or model into an editable ProBuilder mesh")
        .on_disabled_hover_text("Select a primitive, mesh or model object");
    if r.clicked()
        && let Some(e) = primary
    {
        s.queue(move |w| match promesh_ops::probuilderize(w, e) {
            Ok(_) => crate::history::commit(w, "ProBuilderize"),
            Err(err) => set_status(w, format!("ProBuilderize: {err}")),
        });
    }
    let pro = primary.filter(|e| world.get::<ProMesh>(*e).is_some());
    if ui.add_enabled(pro.is_some(), egui::Button::new("Edit Mesh")).on_hover_text("Vertex / edge / face editing in the Scene view").clicked()
        && let Some(e) = pro
    {
        s.scene_tool = SceneTool::MeshEdit(e);
    }
    if ui.add_enabled(pro.is_some(), egui::Button::new("Export to GLB")).on_hover_text("Write the mesh to models/<name>.glb").clicked()
        && let Some(e) = pro
    {
        s.queue(move |w| match promesh_ops::export_glb(w, e, None) {
            Ok(rel) => set_status(w, format!("Exported {rel}")),
            Err(err) => set_status(w, format!("Export to GLB failed: {err}")),
        });
    }
}

// ---------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------

/// `editor.promesh_selection`: turn the element tool on / off, set the mode
/// and the selection, and read where the selection's center is on screen
/// (for synthetic drags of the gizmo).
pub fn m_promesh_selection(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    use crate::remote::{p, p_bool, p_str, resolve_entity};
    let edit = p_bool(&params, "edit");
    if let Some(v) = p(&params, "entity").cloned() {
        let e = resolve_entity(world, &v)?;
        if world.get::<ProMesh>(e).is_none() {
            return Err("the object is not a ProBuilder mesh (editor.probuilderize it first)".into());
        }
        if edit != Some(false) {
            world.resource_mut::<EditorUiState>().scene_tool = SceneTool::MeshEdit(e);
            world.resource_mut::<Selection>().set(e);
            let mut st = world.get_resource_or_insert_with(MeshEditState::default);
            if st.entity != Some(e) {
                st.reset_for(e);
            }
        }
    }
    if edit == Some(false) && matches!(world.resource::<EditorUiState>().scene_tool, SceneTool::MeshEdit(_)) {
        world.resource_mut::<EditorUiState>().scene_tool = SceneTool::None;
    }
    let target = match world.resource::<EditorUiState>().scene_tool {
        SceneTool::MeshEdit(e) => Some(e),
        _ => None,
    };
    let mut st = world.remove_resource::<MeshEditState>().unwrap_or_default();
    let result = (|| -> Result<(), String> {
        if let Some(m) = p_str(&params, "mode") {
            st.mode = ElementMode::from_name(&m).ok_or_else(|| format!("unknown mode '{m}' (vertex, edge, face)"))?;
        }
        let given = ["faces", "edges", "vertices"].iter().any(|k| p(&params, k).is_some());
        if given {
            let sel = promesh_ops::elements_param(&params)?;
            if p_str(&params, "mode").is_none() {
                st.mode = if !sel.faces.is_empty() {
                    ElementMode::Face
                } else if !sel.edges.is_empty() {
                    ElementMode::Edge
                } else if !sel.vertices.is_empty() {
                    ElementMode::Vertex
                } else {
                    st.mode
                };
            }
            st.selection = sel;
            st.drag = None;
        }
        Ok(())
    })();
    let ppp = world.resource::<EditorState>().pixels_per_point;
    let out = json!({
        "editing": target.map(|e| crate::remote::entity_ref_json(world, e)),
        "mode": st.mode.name(),
        "selected": promesh_ops::elements_json(&st.selection),
        // Screenshot pixels, like editor.info's scene_view_rect (updated each frame the tool draws).
        "pivot_screen": st.pivot_screen.filter(|_| target.is_some()).map(|p| [p.x * ppp, p.y * ppp]),
        "amounts": { "extrude": st.extrude, "inset": st.inset, "weld": st.weld, "slot": st.slot, "group": st.group },
    });
    world.insert_resource(st);
    result.map(|_| out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_carry_the_selection_over() {
        let pm = ProShape::Cube { size: Vec3::ONE }.to_pro_mesh();
        let mut st = MeshEditState::default();
        st.selection.faces = vec![0];
        st.set_mode(ElementMode::Edge, &pm);
        assert_eq!(st.selection.edges.len(), 4);
        st.set_mode(ElementMode::Vertex, &pm);
        assert_eq!(st.selection.vertices.len(), 4);
        st.set_mode(ElementMode::Face, &pm);
        assert_eq!(st.selection.faces, vec![0], "the four corners cover only that face");
        st.toggle(Element::Face(2));
        st.toggle(Element::Face(0));
        assert_eq!(st.selection.faces, vec![2]);
        st.select_all(&pm);
        assert_eq!(st.selection.faces.len(), 6);
        assert_eq!(ElementMode::from_name("Edges"), Some(ElementMode::Edge));
    }

    #[test]
    fn a_ray_hits_a_triangle_from_either_side() {
        let (a, b, c) = (Vec3::ZERO, Vec3::X, Vec3::Y);
        let t = ray_triangle(Vec3::new(0.2, 0.2, 5.0), Vec3::NEG_Z, a, b, c).unwrap();
        assert!((t - 5.0).abs() < 1e-5);
        assert!(ray_triangle(Vec3::new(0.2, 0.2, -5.0), Vec3::Z, a, b, c).is_some());
        assert!(ray_triangle(Vec3::new(2.0, 2.0, 5.0), Vec3::NEG_Z, a, b, c).is_none());
        assert!(ray_triangle(Vec3::new(0.2, 0.2, 5.0), Vec3::Z, a, b, c).is_none(), "behind the ray");
    }
}
