//! `editor.find_symbol` and `editor.read_source`: code navigation for LLMs, on
//! top of the background source index (see `source_index.rs`).

use std::time::Duration;

use bevy::prelude::*;
use serde_json::{Value, json};

use crate::remote::{p, p_bool, p_str};
use crate::source_index::{KindFilter, SourceIndex, SourceIndexer};

fn index(world: &World) -> Result<std::sync::Arc<SourceIndex>, String> {
    let indexer = world.get_resource::<SourceIndexer>().ok_or("the source index is not available")?;
    indexer
        .wait_for_index(Duration::from_secs(15))
        .ok_or_else(|| "the source index is still being built; try again in a moment".to_string())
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
    let resolved = index
        .resolve_path(&path)
        .ok_or_else(|| format!("'{path}' not found in the indexed folders (or the name is ambiguous); use editor.find_symbol to get paths"))?;
    if !index.contains_path(&resolved) {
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
