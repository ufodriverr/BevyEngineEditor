//! The editor side of script breakpoints (the data and the recording are in
//! `editor_runtime::script_debug` and the scripting crate): asset paths of
//! scripts, the debugger actions shared by the Code tab, the F-keys and the
//! LLM API (`editor.script_breakpoints`, `editor.script_debug`).

use std::path::Path;

use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::script_debug::{BreakpointOptions, ScriptBreakpoints, ScriptDebugSession, StepAction};
use serde_json::{Value, json};

use crate::remote::{p_f32, p_str};

/// `path` relative to `base` with '/' separators (case-insensitive drive and
/// folders, either slash, `\\?\` prefixes ignored).
pub fn rel_under(base: &Path, path: &Path) -> Option<String> {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        s.strip_prefix("//?/").map(str::to_string).unwrap_or(s)
    };
    let b = norm(base);
    let b = b.trim_end_matches('/');
    let p = norm(path);
    let (pb, bb) = (p.as_bytes(), b.as_bytes());
    (pb.len() > bb.len() + 1 && pb[..bb.len()].eq_ignore_ascii_case(bb) && pb[bb.len()] == b'/').then(|| p[b.len() + 1..].to_string())
}

/// A script's path as `Script` components store it (relative to the assets folder).
pub fn script_rel(world: &World, path: &Path) -> Option<String> {
    let assets = world.resource::<crate::state::EditorState>().mode.assets_dir()?;
    rel_under(&assets, path)
}

pub fn toggle_breakpoint(world: &mut World, rel: &str, line: u32) -> bool {
    world.get_resource_or_insert_with(ScriptBreakpoints::default).toggle(rel, line)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugAction {
    Step(StepAction),
    /// Leave the recording and play on (until the next breakpoint).
    Continue,
}

impl DebugAction {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "continue" | "resume" | "run" => Some(Self::Continue),
            other => StepAction::parse(other).map(Self::Step),
        }
    }
}

pub fn is_debugging(world: &World) -> bool {
    world.get_resource::<ScriptDebugSession>().is_some_and(|s| s.trace.is_some())
}

pub fn act(world: &mut World, action: DebugAction) -> Result<String, String> {
    let mut session = world.get_resource_mut::<ScriptDebugSession>().ok_or("scripting is not part of this app")?;
    if session.trace.is_none() {
        return Err("not stopped at a breakpoint".into());
    }
    match action {
        DebugAction::Step(a) => {
            if session.step(a) {
                let s = session.step_now().map(|s| format!("line {} in {}()", s.line, s.function)).unwrap_or_default();
                Ok(s)
            } else if a == StepAction::Back {
                Err("this is the first recorded step".into())
            } else {
                Err("end of the recording (the call returned): Continue (F5) plays on".into())
            }
        }
        DebugAction::Continue => {
            session.clear();
            if crate::playmode::sim_state(world) == SimulationState::Paused {
                world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Playing);
            }
            Ok("Continue".into())
        }
    }
}

fn pairs(list: &[(String, String)]) -> Value {
    Value::Object(list.iter().map(|(k, v)| (k.clone(), json!(v))).collect())
}

fn state_json(world: &World) -> Value {
    let breakpoints: Vec<Value> = world
        .get_resource::<ScriptBreakpoints>()
        .map(|b| {
            b.all_with_options()
                .into_iter()
                .map(|(path, line, o)| match (o.condition, o.log) {
                    (None, None) => json!({ "path": path, "line": line }),
                    (condition, log) => json!({ "path": path, "line": line, "condition": condition, "log": log }),
                })
                .collect()
        })
        .unwrap_or_default();
    let Some(session) = world.get_resource::<ScriptDebugSession>() else {
        return json!({ "stopped": false, "breakpoints": breakpoints });
    };
    let (Some(trace), Some(step)) = (&session.trace, session.step_now()) else {
        return json!({ "stopped": false, "breakpoints": breakpoints });
    };
    json!({
        "stopped": true,
        "script": trace.script,
        "entity": crate::remote::entity_ref_json(world, trace.entity),
        "call": trace.call,
        "step": session.current,
        "steps": trace.steps.len(),
        "truncated": trace.truncated,
        "line": step.line,
        "function": step.function,
        "locals": pairs(&step.locals),
        "this": pairs(&step.this_vars),
        "stack": step.stack,
        "returned": step.returned,
        "breakpoints": breakpoints,
    })
}

fn script_param(world: &World, params: &Option<Value>) -> Result<String, String> {
    let path = p_str(params, "path").ok_or("'path' is required (e.g. 'scripts/spinner.rhai')")?;
    let assets = world.resource::<crate::state::EditorState>().mode.assets_dir().ok_or("no project is open")?;
    let p = Path::new(&path);
    let rel = if p.is_absolute() { rel_under(&assets, p).ok_or("the script is not in the assets folder")? } else { path.replace('\\', "/") };
    if !assets.join(&rel).is_file() {
        return Err(format!("no script at assets/{rel}"));
    }
    Ok(rel)
}

/// `editor.script_breakpoints`: list, set, clear or toggle a breakpoint.
pub fn m_script_breakpoints(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    if p_str(&params, "path").is_some() {
        let rel = script_param(world, &params)?;
        let clear_all = params.as_ref().and_then(|p| p.get("clear")).and_then(Value::as_bool) == Some(true);
        if clear_all {
            let mut b = world.get_resource_or_insert_with(ScriptBreakpoints::default);
            let lines: Vec<u32> = b.lines.get(&rel).map(|l| l.iter().copied().collect()).unwrap_or_default();
            for l in lines {
                b.set(&rel, l, false);
            }
        } else {
            let line = p_f32(&params, "line").ok_or("'line' is required (1-based), or clear: true")?;
            if line < 1.0 {
                return Err("'line' is 1-based".into());
            }
            let set = params.as_ref().and_then(|p| p.get("set")).and_then(Value::as_bool);
            let given = |k: &str| params.as_ref().and_then(|p| p.get(k)).map(|v| v.as_str().unwrap_or_default().to_string());
            let (condition, log) = (given("condition"), given("log"));
            let mut b = world.get_resource_or_insert_with(ScriptBreakpoints::default);
            let line = line as u32;
            if (condition.is_some() || log.is_some()) && set != Some(false) {
                // Keys left out keep their current value; "" clears one.
                let now = b.options(&rel, line).cloned().unwrap_or_default();
                b.set_options(&rel, line, BreakpointOptions::new(condition.or(now.condition), log.or(now.log)));
            } else {
                match set {
                    Some(on) => b.set(&rel, line, on),
                    None => b.toggle(&rel, line),
                };
            }
        }
    }
    Ok(state_json(world))
}

/// `editor.script_debug`: where a breakpoint stopped, and step / continue.
pub fn m_script_debug(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let mut note = None;
    if let Some(a) = p_str(&params, "action") {
        let action = DebugAction::parse(&a).ok_or("action: into, over, out, back or continue")?;
        note = Some(act(world, action)?);
    }
    let mut v = state_json(world);
    if let Some(n) = note {
        v["result"] = json!(n);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_ignore_case_and_slashes() {
        let base = Path::new(r"C:\Proj\assets");
        assert_eq!(rel_under(base, Path::new("c:/proj/assets/scripts/a.rhai")).as_deref(), Some("scripts/a.rhai"));
        assert_eq!(rel_under(base, Path::new(r"\\?\C:\Proj\assets\b.rhai")).as_deref(), Some("b.rhai"));
        assert_eq!(rel_under(base, Path::new(r"C:\Proj\assets2\b.rhai")), None);
        assert_eq!(rel_under(base, Path::new(r"C:\Proj\assets")), None);
        assert_eq!(DebugAction::parse("over"), Some(DebugAction::Step(StepAction::Over)));
        assert_eq!(DebugAction::parse("continue"), Some(DebugAction::Continue));
    }
}
