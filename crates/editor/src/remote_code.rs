//! `editor.find_symbol` and `editor.read_source`: code navigation for LLMs, on
//! top of the background source index (see `source_index.rs`).

use std::time::Duration;

use bevy::prelude::*;
use serde_json::{Value, json};

use crate::remote::{p, p_bool, p_f32, p_str};
use crate::source_index::{KindFilter, SourceIndex, SourceIndexer};

fn index(world: &World) -> Result<std::sync::Arc<SourceIndex>, String> {
    let indexer = world.get_resource::<SourceIndexer>().ok_or("the source index is not available")?;
    indexer
        .wait_for_index(Duration::from_secs(15))
        .ok_or_else(|| "the source index is still being built; try again in a moment".to_string())
}

/// Plugins -> systems per schedule -> the data each one touches (see `code_map`).
/// `editor.script_api`: what Rhai scripts can call, straight from the script engine.
pub fn m_script_api(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    use editor_runtime::script_api::{ApiKind, ScriptApi};
    let filter = p_str(&params, "filter").map(|f| f.to_lowercase()).filter(|f| !f.is_empty());
    let api = world.get_resource::<ScriptApi>().ok_or("scripting is not part of this app")?;
    let kind = |k: ApiKind| match k {
        ApiKind::Function => "function",
        ApiKind::Method => "method",
        ApiKind::Property => "property",
    };
    let entries: Vec<Value> = api
        .entries
        .iter()
        .filter(|e| filter.as_ref().is_none_or(|f| e.name.to_lowercase().contains(f.as_str())))
        .map(|e| json!({ "name": e.name, "kind": kind(e.kind), "on": e.receiver, "signatures": e.signatures, "doc": e.doc }))
        .collect();
    Ok(json!({
        "entries": entries,
        "count": entries.len(),
        "callbacks": ["start()", "update(dt)", "on_message(name, data, sender)", "on_collision(other)", "on_trigger(other)"],
        "note": "Methods and properties are on `this` and on other entities (on: Entity) or on vectors (on: Vec3). Entries whose doc starts with 'Rhai:' are Rhai's own math / string / array / map functions (on: String / Array / Map). See docs/SCRIPTING.md.",
    }))
}

/// `editor.search`: scene objects, asset files and code symbols for a query.
pub fn m_search(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let query = p_str(&params, "query").ok_or("'query' is required")?;
    let limit = p_f32(&params, "limit").map_or(30, |l| l.clamp(1.0, 200.0) as usize);
    let kinds: Option<Vec<crate::quick_search::Kind>> = params
        .as_ref()
        .and_then(|p| p.get("kinds"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|k| k.as_str().and_then(crate::quick_search::Kind::parse)).collect());
    let index = crate::ui::code::index(world);
    let hits = crate::quick_search::search(world, index.as_deref(), &query, &[], kinds.as_deref(), limit);
    let results: Vec<Value> = hits
        .iter()
        .map(|h| {
            let mut v = json!({ "kind": h.kind.name(), "title": h.title, "detail": h.detail });
            match &h.target {
                crate::quick_search::Target::Object(e) => v["entity"] = crate::remote::entity_ref_json(world, *e),
                crate::quick_search::Target::Asset { rel, .. } => v["path"] = json!(rel),
                crate::quick_search::Target::Code { path, line } => {
                    v["file"] = json!(path.display().to_string());
                    v["line"] = json!(line);
                }
                crate::quick_search::Target::Command(_) => {}
            }
            v
        })
        .collect();
    let indexing = index.is_none();
    Ok(json!({ "results": results, "count": results.len(), "code_index_ready": !indexing }))
}

pub fn m_code_map(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    use crate::code_map::{GroupKind, Loc};
    use crate::type_uses::Access;
    let filter = p_str(&params, "filter").map(|f| f.to_lowercase()).filter(|f| !f.is_empty());
    let limit = p(&params, "limit").and_then(|v| v.as_u64()).unwrap_or(100).clamp(1, 5000) as usize;
    let index = index(world)?;
    let map = crate::code_map::get(world, &index);
    let running = crate::code_map::running_systems(world);
    let loc = |(f, l): Loc| {
        let file = &index.files[f as usize];
        json!({ "rel": file.rel, "file": file.path.display().to_string(), "line": l })
    };
    let mut groups = Vec::new();
    for g in &map.groups {
        let group_hit = filter.as_ref().is_none_or(|f| g.name.to_lowercase().contains(f));
        let systems: Vec<Value> = g
            .systems
            .iter()
            .filter(|s| {
                group_hit
                    || filter.as_ref().is_some_and(|f| {
                        s.name.to_lowercase().contains(f)
                            || s.schedule.to_lowercase().contains(f)
                            || s.types.iter().any(|(t, _)| t.to_lowercase().contains(f))
                    })
            })
            .map(|s| {
                let pick = |a: Access| s.types.iter().filter(|(_, x)| *x == a).map(|(t, _)| t.clone()).collect::<Vec<_>>();
                json!({
                    "name": s.name,
                    "module": s.module,
                    "schedule": s.schedule,
                    "writes": pick(Access::Write),
                    "reads": pick(Access::Read),
                    "filters": pick(Access::Filter),
                    "commands": s.commands,
                    "exclusive": s.world,
                    "running": s.is_running(&running),
                    "defined_at": s.def.map(loc),
                    "registered_at": loc(s.registered),
                })
            })
            .collect();
        if !group_hit && systems.is_empty() {
            continue;
        }
        let kind = match g.kind {
            GroupKind::Plugin => "plugin",
            GroupKind::Function => "fn",
            GroupKind::File => "file",
        };
        groups.push(json!({
            "name": g.name,
            "kind": kind,
            "at": loc(g.at),
            "doc": g.doc,
            "plugins_added": g.plugins.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(),
            "systems": systems,
        }));
        if groups.len() >= limit {
            break;
        }
    }
    let scene = crate::code_map::SceneScripts::read(world);
    let users = &scene.users;
    let mut scripts = Vec::new();
    for sc in &map.scripts {
        let file = &index.files[sc.file as usize];
        let full = file.path.to_string_lossy().replace('\\', "/");
        let used_by: Vec<String> = users
            .iter()
            .filter(|(k, _)| full.ends_with(&format!("/{k}")))
            .flat_map(|(_, v)| v.iter().map(|(_, n)| n.clone()))
            .collect();
        let pick = |a: Access| sc.types.iter().filter(|(_, x, _)| *x == a).map(|(t, _, _)| t.clone()).collect::<Vec<_>>();
        let hit = filter.as_ref().is_none_or(|f| {
            file.rel.to_lowercase().contains(f)
                || sc.types.iter().any(|(t, _, _)| t.to_lowercase().contains(f))
                || sc.sends.iter().any(|x| x.to.to_lowercase().contains(f) || x.message.to_lowercase().contains(f))
                || sc.receives.iter().any(|(m, _)| m.to_lowercase().contains(f))
                || used_by.iter().any(|n| n.to_lowercase().contains(f))
        });
        if !hit {
            continue;
        }
        scripts.push(json!({
            "rel": file.rel,
            "file": file.path.display().to_string(),
            "fns": sc.callbacks.iter().map(|(n, l)| json!({"name": n, "line": l})).collect::<Vec<_>>(),
            "writes": pick(Access::Write),
            "reads": pick(Access::Read),
            "params": sc.params,
            "does": sc.actions.iter().map(|(a, l)| json!({"what": a, "line": l})).collect::<Vec<_>>(),
            "sends": sc.sends.iter().map(|x| {
                let (handlers, note) = crate::code_map::deliver(&map, &index, x, &scene);
                let mut v = json!({
                    "to": x.to,
                    "to_object_named": x.to_name,
                    "message": x.message,
                    "line": x.line,
                    "handled_by": handlers.iter().map(|(i, l)| json!({"rel": index.files[map.scripts[*i].file as usize].rel, "line": l})).collect::<Vec<_>>(),
                });
                if let Some(n) = note {
                    v["note"] = json!(n);
                }
                v
            }).collect::<Vec<_>>(),
            "receives": sc.receives.iter().map(|(m, l)| json!({"message": m, "line": l})).collect::<Vec<_>>(),
            "used_by": used_by,
        }));
    }
    Ok(json!({
        "groups": groups,
        "scripts": scripts,
        "group_count": map.groups.len(),
        "system_count": map.system_count,
        "build_ms": map.build_ms,
    }))
}

/// Which functions / scripts use a type, and how (see `type_uses`).
pub fn m_type_uses(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let ty = p_str(&params, "type").ok_or("missing 'type'")?;
    let limit = p(&params, "limit").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 1000) as usize;
    let index = index(world)?;
    let uses = crate::type_uses::uses(world, &index, &ty);
    let rows: Vec<Value> = uses
        .iter()
        .take(limit)
        .map(|u| {
            let f = &index.files[u.file as usize];
            json!({
                "function": u.function,
                "access": u.access.label(),
                "file": f.path.display().to_string(),
                "rel": f.rel,
                "line": u.line,
                "snippet": u.snippet,
            })
        })
        .collect();
    Ok(json!({
        "type": crate::type_uses::base_name(&ty),
        "count": uses.len(),
        "uses": rows,
        "note": "static analysis of the indexed source (signatures, constructions in bodies, script get/set calls); uses behind type aliases or custom SystemParams can be missed",
    }))
}

/// `editor.find_references`: every use of a name in the indexed source.
pub fn m_find_references(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let raw = p_str(&params, "name").ok_or("missing 'name'")?;
    // `Type::fn` or a path: the last segment.
    let name = raw.trim().rsplit("::").next().unwrap_or("").trim().to_string();
    if !crate::source_index::is_identifier(&name) {
        return Err(format!("'{raw}' is not a name (letters, digits and _, not starting with a digit)"));
    }
    let limit = p(&params, "limit").and_then(|v| v.as_u64()).unwrap_or(200).clamp(1, 5000) as usize;
    let index = index(world)?;
    let found = crate::source_index::references(&index, &name, limit);
    if p_bool(&params, "show").unwrap_or(false) {
        crate::ui::code::request_references(world, &name);
    }
    let rows: Vec<Value> = found
        .refs
        .iter()
        .map(|r| {
            let f = &index.files[r.file as usize];
            json!({
                "file": f.path.display().to_string(),
                "rel": f.rel,
                "line": r.line,
                "column": r.col + 1,
                "text": r.text,
                "declaration": r.declaration,
            })
        })
        .collect();
    Ok(json!({
        "name": name,
        "count": rows.len(),
        "files": found.files,
        "truncated": found.truncated,
        "references": rows,
        "note": "whole-word matches outside comments and strings, by name only (no type checking): other items with the same name are listed too",
    }))
}

pub fn m_find_symbol(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let query = p_str(&params, "query").ok_or("missing 'query'")?;
    let filter = match p_str(&params, "kind") {
        Some(k) => Some(KindFilter::parse(&k).ok_or_else(|| format!("unknown kind '{k}'"))?),
        None => None,
    };
    let limit = p(&params, "limit").and_then(|v| v.as_u64()).unwrap_or(20).clamp(1, 500) as usize;
    let index = index(world)?;
    let hits: Vec<Value> = index
        .search(&query, filter, limit)
        .into_iter()
        .map(|i| {
            let s = &index.symbols[i as usize];
            let f = index.file(s);
            let mut v = json!({
                "name": s.display_name(),
                "kind": s.kind.name(),
                "file": f.path.display().to_string(),
                "rel": f.rel,
                "line": s.line,
                "doc": s.doc,
                "detail": s.detail,
                "module": s.module,
            });
            if !s.derives.is_empty() {
                v["derives"] = json!(s.derives);
            }
            if !s.container.is_empty() {
                v["container"] = json!(s.container);
            }
            v
        })
        .collect();
    Ok(Value::Array(hits))
}

pub fn m_read_source(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let mut path = p_str(&params, "path").ok_or("missing 'path'")?;
    let mut line = p(&params, "line").and_then(|v| v.as_u64()).map(|l| l as usize);
    // Accept "file.rs:42".
    if line.is_none()
        && let Some((head, tail)) = path.rsplit_once(':')
        && let Ok(l) = tail.parse::<usize>()
    {
        line = Some(l);
        path = head.to_string();
    }
    let context = p(&params, "context").and_then(|v| v.as_u64()).unwrap_or(20).min(400) as usize;
    let index = index(world)?;
    // Assets-relative first ("scripts/door.rhai", as editor.code_errors and the
    // Assets tab name files), which also finds a file written since the index
    // last looked.
    let in_assets = world
        .resource::<crate::state::EditorState>()
        .mode
        .assets_dir()
        .map(|a| a.join(path.trim().trim_start_matches(['/', '\\'])))
        .filter(|p| p.is_file());
    // A crate's source file (Bevy's in Cargo's registry, the editor's own),
    // as editor.type_source names them.
    let mut crate_source = |p: &std::path::Path| {
        p.is_file() && world.get_resource_or_insert_with(crate::type_source::TypeSources::default).is_crate_source(p)
    };
    let given = editor_runtime::project::absolute(std::path::Path::new(path.trim()));
    let in_crate = (std::path::Path::new(path.trim()).is_absolute() && crate_source(&given)).then_some(given);
    let resolved = in_assets
        .or(in_crate)
        .or_else(|| index.resolve_path(&path))
        .ok_or_else(|| format!("'{path}' not found in the indexed folders (or the name is ambiguous); use editor.find_symbol to get paths"))?;
    if !resolved.is_file() {
        return Err(format!("{} does not exist any more (the index catches up within seconds)", resolved.display()));
    }
    if !index.contains_path(&resolved) && !crate_source(&resolved) {
        return Err(format!("{} is outside the indexed source folders", resolved.display()));
    }
    let text = std::fs::read_to_string(&resolved).map_err(|e| format!("{}: {e}", resolved.display()))?;
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    let (start, end) = match line {
        Some(l) => {
            let l = l.clamp(1, total.max(1));
            (l.saturating_sub(context).max(1), (l + context).min(total))
        }
        None => (1, total.min((2 * context).max(1))),
    };
    let width = end.to_string().len();
    let mut out = String::new();
    for n in start..=end.max(start).min(total) {
        let mark = if Some(n) == line { '>' } else { ' ' };
        out.push_str(&format!("{mark}{n:>width$}| {}\n", lines[n - 1]));
    }
    if p_bool(&params, "show").unwrap_or(false) {
        crate::ui::code::request_open(world, resolved.clone(), line.unwrap_or(0));
    }
    Ok(json!({
        "path": resolved.display().to_string(),
        "start_line": start,
        "end_line": end.min(total),
        "total_lines": total,
        "text": out,
    }))
}
