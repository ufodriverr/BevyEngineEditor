//! The Code tab's left side: symbol search, kind filters and the file tree.

use super::*;

pub(super) fn kind_color(kind: SymbolKind) -> egui::Color32 {
    use egui::Color32;
    match kind {
        SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Type => Color32::from_rgb(78, 201, 176),
        SymbolKind::Trait => Color32::from_rgb(184, 215, 163),
        SymbolKind::Fn => Color32::from_rgb(220, 220, 170),
        SymbolKind::Impl => Color32::from_rgb(150, 150, 150),
        SymbolKind::Const | SymbolKind::Static => Color32::from_rgb(79, 193, 255),
        SymbolKind::Mod | SymbolKind::Macro => Color32::from_rgb(197, 134, 192),
        SymbolKind::Plugin | SymbolKind::PluginReg => Color32::from_rgb(255, 170, 80),
        SymbolKind::SystemReg => Color32::from_rgb(120, 180, 255),
    }
}

pub(super) const FILTERS: &[(Option<KindFilter>, &str)] = &[
    (None, "All"),
    (Some(KindFilter::AnyType), "Types"),
    (Some(KindFilter::Component), "Components"),
    (Some(KindFilter::Resource), "Resources"),
    (Some(KindFilter::Kind(SymbolKind::Fn)), "Functions"),
    (Some(KindFilter::Kind(SymbolKind::Plugin)), "Plugins"),
    (Some(KindFilter::Kind(SymbolKind::SystemReg)), "System registrations"),
];

pub(super) fn side_panel(ui: &mut egui::Ui, st: &mut CodeState, indexer: Option<&SourceIndexer>, index: Option<&SourceIndex>) {
    let Some(indexer) = indexer else {
        ui.weak("Source index is not available.");
        return;
    };
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut st.query)
                .id(egui::Id::new(SEARCH_ID))
                .hint_text("🔍 Find symbol (Player, move_, Type::fn)")
                .desired_width((ui.available_width() - 28.0).max(60.0)),
        );
        if r.changed() {
            st.refs = None;
        }
        if r.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && let (Some(index), Some(&first)) = (index, st.results.first())
        {
            let s = &index.symbols[first as usize];
            st.open_at(index.file(s).path.clone(), s.line as usize);
        }
        let label = FILTERS.iter().find(|f| f.0 == st.filter).map(|f| f.1).unwrap_or("All");
        ui.menu_button("⏷", |ui| {
            for (f, name) in FILTERS {
                if ui.selectable_label(st.filter == *f, *name).clicked() {
                    st.filter = *f;
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text(format!("Kind filter: {label}"));
    });
    ui.horizontal(|ui| {
        match index {
            Some(i) => {
                let roots: Vec<String> = i.roots.iter().map(|r| r.display().to_string()).collect();
                ui.weak(format!("{} files · {} symbols", i.stats.files, i.stats.symbols)).on_hover_text(format!(
                    "Indexed folders:\n{}\n\n{} lines, built in {:.0} ms ({} files parsed){}\nRe-checks file changes every few seconds.",
                    roots.join("\n"),
                    i.stats.lines,
                    i.stats.build_ms,
                    i.stats.reparsed_files,
                    if i.stats.truncated { "\nStopped early: the folder is very large." } else { "" }
                ));
            }
            None => {
                ui.weak("Indexing…");
            }
        }
        if indexer.is_building() {
            ui.spinner();
        }
        if st.filter.is_some() {
            ui.weak(format!("· {}", FILTERS.iter().find(|f| f.0 == st.filter).map(|f| f.1).unwrap_or("")));
        }
        if ui.small_button("⟳").on_hover_text("Re-index all files now").clicked() {
            indexer.request_refresh();
        }
    });
    ui.separator();
    let Some(index) = index else { return };
    if st.refs.is_some() {
        super::references_panel(ui, st, index);
    } else if st.query.trim().is_empty() && st.filter.is_none() {
        file_tree(ui, st, index);
    } else {
        search_results(ui, st, index);
    }
}

pub(super) fn search_results(ui: &mut egui::Ui, st: &mut CodeState, index: &SourceIndex) {
    let key = (st.query.clone(), st.filter, index.generation);
    if key != st.results_key {
        st.results = if st.query.trim().is_empty() {
            // Filter only: list everything of that kind.
            let f = st.filter;
            index.symbols.iter().enumerate().filter(|(_, s)| f.is_none_or(|f| f.matches(s))).map(|(i, _)| i as u32).take(2000).collect()
        } else {
            index.search(&st.query, st.filter, 500)
        };
        st.results_key = key;
    }
    if st.results.is_empty() {
        ui.weak("No matching symbols.");
        return;
    }
    let row_h = ui.spacing().interact_size.y;
    let mut clicked: Option<u32> = None;
    let results = std::mem::take(&mut st.results);
    egui::ScrollArea::vertical().id_salt("code_results").auto_shrink([false, false]).show_rows(
        ui,
        row_h,
        results.len(),
        |ui, range| {
            for &id in &results[range] {
                let sym = &index.symbols[id as usize];
                let file = index.file(sym);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::click());
                let painter = ui.painter_at(rect);
                if resp.hovered() {
                    painter.rect_filled(rect, 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                let font = egui::TextStyle::Body.resolve(ui.style());
                let mono = egui::TextStyle::Monospace.resolve(ui.style());
                let y = rect.center().y;
                painter.text(egui::pos2(rect.left() + 4.0, y), egui::Align2::LEFT_CENTER, sym.kind.badge(), mono, kind_color(sym.kind));
                let name_rect = painter.text(
                    egui::pos2(rect.left() + 20.0, y),
                    egui::Align2::LEFT_CENTER,
                    sym.display_name(),
                    font.clone(),
                    ui.visuals().strong_text_color(),
                );
                let where_ = if sym.kind == SymbolKind::SystemReg {
                    format!("{} · {}:{}", sym.container, file_name(&file.rel), sym.line)
                } else {
                    format!("{}:{}", file_name(&file.rel), sym.line)
                };
                painter.text(
                    egui::pos2(name_rect.right() + 8.0, y),
                    egui::Align2::LEFT_CENTER,
                    where_,
                    egui::FontId::proportional(font.size * 0.9),
                    ui.visuals().weak_text_color(),
                );
                let resp = resp.on_hover_ui(|ui| symbol_tooltip(ui, index, sym));
                if resp.clicked() {
                    clicked = Some(id);
                }
            }
        },
    );
    st.results = results;
    if let Some(id) = clicked {
        let s = &index.symbols[id as usize];
        st.open_at(index.file(s).path.clone(), s.line as usize);
    }
}

pub(super) fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

pub(super) fn symbol_tooltip(ui: &mut egui::Ui, index: &SourceIndex, sym: &Symbol) {
    ui.set_max_width(520.0);
    ui.horizontal(|ui| {
        ui.colored_label(kind_color(sym.kind), sym.kind.name());
        ui.strong(sym.display_name());
    });
    if !sym.detail.is_empty() {
        ui.monospace(&sym.detail);
    }
    if !sym.derives.is_empty() {
        ui.weak(format!("derives: {}", sym.derives.join(", ")));
    }
    if !sym.doc.is_empty() {
        ui.separator();
        let doc: String = sym.doc.lines().take(14).collect::<Vec<_>>().join("\n");
        ui.label(doc);
    }
    ui.separator();
    ui.weak(format!("{}:{}", index.file(sym).rel, sym.line));
    if !sym.module.is_empty() {
        ui.weak(format!("module {}", sym.module));
    }
}

pub(super) fn file_tree(ui: &mut egui::Ui, st: &mut CodeState, index: &SourceIndex) {
    if st.tree.as_ref().is_none_or(|(g, _)| *g != index.generation) {
        let mut root = TreeNode::default();
        for (i, f) in index.files.iter().enumerate() {
            let parts: Vec<&str> = f.rel.split('/').collect();
            let Some((name, dirs)) = parts.split_last() else { continue };
            let mut node = &mut root;
            for d in dirs {
                node = node.dirs.entry((*d).to_string()).or_default();
            }
            node.files.push(((*name).to_string(), i));
        }
        st.tree = Some((index.generation, root));
    }
    let open_path = st.open.as_ref().map(|o| o.path.clone());
    let open_rel = open_path.as_ref().and_then(|p| index.files.iter().find(|f| &f.path == p)).map(|f| format!("/{}", f.rel));
    let mut clicked = None;
    if let Some((_, root)) = &st.tree {
        egui::ScrollArea::vertical().id_salt("code_tree").auto_shrink([false, false]).show(ui, |ui| {
            tree_node_ui(ui, root, "", 0, index, open_path.as_deref(), open_rel.as_deref(), &mut clicked);
        });
    }
    if let Some(fi) = clicked {
        st.open_at(index.files[fi].path.clone(), 0);
    }
}

pub(super) fn tree_node_ui(
    ui: &mut egui::Ui,
    node: &TreeNode,
    prefix: &str,
    depth: usize,
    index: &SourceIndex,
    open_path: Option<&Path>,
    open_rel: Option<&str>,
    clicked: &mut Option<usize>,
) {
    for (name, child) in &node.dirs {
        let full = format!("{prefix}/{name}");
        let contains_open = open_rel.is_some_and(|r| r.len() > full.len() && r.starts_with(&full) && r[full.len()..].starts_with('/'));
        egui::CollapsingHeader::new(format!("🗀 {name}"))
            .id_salt(("code_dir", &full))
            .default_open(depth == 0 || contains_open)
            .show(ui, |ui| tree_node_ui(ui, child, &full, depth + 1, index, open_path, open_rel, clicked));
    }
    for (name, fi) in &node.files {
        let f = &index.files[*fi];
        let selected = open_path == Some(f.path.as_path());
        let r = ui.selectable_label(selected, format!("{} {name}", f.lang.icon()));
        let r = r.on_hover_text(format!(
            "{} lines · {} symbols{}",
            f.lines,
            f.symbols.len(),
            if f.parsed { "" } else { " (too large to parse)" }
        ));
        if r.clicked() {
            *clicked = Some(*fi);
        }
    }
}
