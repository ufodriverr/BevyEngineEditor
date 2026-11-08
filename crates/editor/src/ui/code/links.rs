//! Jump-to-source links used by the Inspector, Systems and Resources panels.

use super::*;

pub(super) fn current_index(world: &World) -> Option<std::sync::Arc<SourceIndex>> {
    world.get_resource::<SourceIndexer>()?.index()
}

/// The current source index (None while the first build is running).
pub fn index(world: &World) -> Option<std::sync::Arc<SourceIndex>> {
    current_index(world)
}

/// The type definition for a type path; for `Outer<Inner>` types defined outside
/// the indexed code (e.g. `State<Screen>`), the generic arguments are tried.
pub fn lookup_type<'a>(index: &'a SourceIndex, type_path: &str) -> Option<&'a Symbol> {
    if let Some(s) = index.find_type(type_path) {
        return Some(s);
    }
    let (a, z) = (type_path.find('<')?, type_path.rfind('>')?);
    if z <= a {
        return None;
    }
    type_path[a + 1..z].split(',').find_map(|part| lookup_type(index, part.trim()))
}

pub(super) fn link_button(ui: &mut egui::Ui, icon: &str, index: &SourceIndex, sym: &Symbol, what: &str) -> bool {
    ui.small_button(icon)
        .on_hover_ui(|ui| {
            ui.weak(what);
            symbol_tooltip(ui, index, sym);
        })
        .clicked()
}

/// "📄" button opening the definition of a component / resource / state type:
/// from the indexed code, else from its crate's folder (Bevy's and other
/// dependencies' in Cargo's registry, the editor's own crates), read-only.
pub fn type_link(ui: &mut egui::Ui, world: &mut World, type_path: &str) {
    if let Some(index) = current_index(world)
        && let Some(sym) = lookup_type(&index, type_path)
    {
        if link_button(ui, "📄", &index, sym, "Definition — click to open in the Code tab") {
            request_open(world, index.file(sym).path.clone(), sym.line as usize);
        }
        return;
    }
    let Some((file, line)) = world.get_resource_mut::<crate::type_source::TypeSources>().and_then(|mut s| s.locate(type_path)) else {
        return;
    };
    let krate = type_path.split("::").next().unwrap_or_default();
    let tip = format!("Definition in {krate} (read-only) — click to open in the Code tab\n{}:{line}", file.display());
    if ui.small_button("📄").on_hover_text(tip).clicked() {
        request_open(world, file, line);
    }
}

/// "📄" (fn definition) and "⚙" (the `add_systems` line registering it) buttons for a system name.
/// 📄 opens a system's function and ⚙ the add_systems line that adds it,
/// when the code index has them. Returns whether there was any link.
pub fn system_links(ui: &mut egui::Ui, world: &mut World, system_name: &str) -> bool {
    let Some(index) = current_index(world) else { return false };
    let mut target = None;
    let mut any = false;
    if let Some(f) = index.find_fn(system_name) {
        any = true;
        if link_button(ui, "📄", &index, f, "The system's code: click to open it in the Code tab") {
            target = Some((index.file(f).path.clone(), f.line as usize));
        }
    }
    for r in index.find_system_registrations(system_name).into_iter().take(3) {
        any = true;
        let what = format!("Where it is added (add_systems in {}): click to open that line", r.container);
        if link_button(ui, "⚙", &index, r, &what) {
            target = Some((index.file(r).path.clone(), r.line as usize));
        }
    }
    if let Some((p, l)) = target {
        request_open(world, p, l);
    }
    any
}
