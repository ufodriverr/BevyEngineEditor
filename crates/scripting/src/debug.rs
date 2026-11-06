//! Breakpoints for Rhai scripts (see `editor_runtime::script_debug`): Rhai's
//! debugger interface stops at a breakpoint line, then steps through the rest
//! of that call statement by statement, recording each step. The recording is
//! handed to the editor after the frame and the game pauses.
//!
//! A breakpoint with a condition only stops when the condition is true; a
//! logpoint logs its message and never stops. Both are evaluated in the
//! statement's scope, with `this` available.
//!
//! Cost when no breakpoint is set: Rhai checks an empty breakpoint list before
//! each statement (the debugger is only armed while breakpoints exist).

use std::sync::{Arc, Mutex, MutexGuard};

use bevy::log::{info, warn};
use editor_runtime::script_debug::{BreakpointOptions, ScriptTrace, TraceStep};
use rhai::debugger::{BreakPoint, DebuggerCommand, DebuggerEvent};
use rhai::{ASTNode, Dynamic, Engine, EvalContext, Position, Stmt};

use super::{Shared, ScriptEntity, format_value, lock};

/// Steps kept per recording.
const MAX_STEPS: usize = 2000;
/// Longest value text kept per variable.
const MAX_VALUE: usize = 160;

pub(crate) struct Recording {
    start_level: usize,
    script: String,
    entity: u64,
    call: String,
    steps: Vec<TraceStep>,
    truncated: bool,
}

#[derive(Default)]
pub(crate) struct DebugShared {
    /// (script path, 1-based line, options); only used while `armed`.
    pub breakpoints: Vec<(String, u32, BreakpointOptions)>,
    pub armed: bool,
    /// A condition or log message is being evaluated (its own debugger events are ignored).
    pub evaluating: bool,
    /// The callback being run (for the trace's `call`).
    pub call: String,
    pub recording: Option<Recording>,
}

pub(crate) type DebugHandle = Arc<Mutex<DebugShared>>;

pub(crate) fn dlock(d: &DebugHandle) -> MutexGuard<'_, DebugShared> {
    d.lock().unwrap_or_else(|e| e.into_inner())
}

fn short(mut s: String) -> String {
    if s.len() > MAX_VALUE {
        let mut end = MAX_VALUE;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push('…');
    }
    s
}

fn record(rec: &mut Recording, context: &EvalContext, line: u32, returned: Option<&Dynamic>, cx: &Shared) {
    if rec.steps.len() >= MAX_STEPS {
        rec.truncated = true;
        return;
    }
    let c = lock(cx);
    let locals = context
        .scope()
        .iter_raw()
        .map(|(name, _, v)| (name.to_string(), short(format_value(v, &c.entities))))
        .collect();
    let this_vars = context
        .this_ptr()
        .and_then(|t| t.clone().try_cast::<ScriptEntity>())
        .and_then(|e| c.vars.get(&e.id))
        .map(|m| m.iter().map(|(k, v)| (k.to_string(), short(format_value(v, &c.entities)))).collect())
        .unwrap_or_default();
    let frames = context.global_runtime_state().debugger().call_stack();
    // Each frame's line is where it is now: the next frame's call site, or this step's line.
    let mut stack: Vec<String> = frames
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let at = frames.get(i + 1).and_then(|n| n.pos.line()).map_or(line, |l| l as u32);
            format!("{}() line {at}", f.fn_name)
        })
        .collect();
    stack.reverse();
    let function = frames.last().map(|f| f.fn_name.to_string()).unwrap_or_else(|| rec.call.clone());
    rec.steps.push(TraceStep {
        line,
        depth: context.call_level(),
        function,
        locals,
        this_vars,
        stack,
        returned: returned.map(|v| if v.is_unit() { "()".to_string() } else { short(format_value(v, &c.entities)) }),
    });
}

/// `this` → `__this` outside strings: an expression evaluated on its own has
/// no `this`, so the entity is passed in as a variable.
fn with_this(expr: &str) -> String {
    let chars: Vec<char> = expr.chars().collect();
    let mut out = String::with_capacity(expr.len() + 8);
    let mut in_str = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 1;
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
        } else if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            out.push_str(if word == "this" { "__this" } else { &word });
        } else {
            in_str = c == '"';
            out.push(c);
            i += 1;
        }
    }
    out
}

/// `speed = {this.speed}` with each `{…}` part replaced by `value(…)`.
fn interpolate(msg: &str, mut value: impl FnMut(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = msg;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else { break };
        out.push_str(&rest[..open]);
        out.push_str(&value(&rest[open + 1..open + close]));
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

/// A breakpoint with a condition or log message was reached: evaluate them in
/// the statement's scope. Returns whether to stop.
fn should_stop(context: &EvalContext, opts: &BreakpointOptions, cx: &Shared, at: &str) -> bool {
    let mut scope = context.scope().clone();
    if let Some(t) = context.this_ptr() {
        scope.push("__this", t.clone());
    }
    let engine = context.engine();
    let mut eval = |expr: &str| engine.eval_expression_with_scope::<Dynamic>(&mut scope, &with_this(expr)).map_err(|e| e.to_string());
    if let Some(cond) = &opts.condition {
        match eval(cond).map(|v| v.as_bool()) {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => return false,
            Ok(Err(ty)) => {
                warn!(target: "script", "[{at}] breakpoint condition `{cond}` is a {ty}, not true / false");
                return false;
            }
            Err(e) => {
                warn!(target: "script", "[{at}] breakpoint condition `{cond}`: {e}");
                return false;
            }
        }
    }
    if let Some(msg) = &opts.log {
        let text = interpolate(msg, |expr| match eval(expr) {
            Ok(v) => format_value(&v, &lock(cx).entities),
            Err(e) => format!("<{e}>"),
        });
        info!(target: "script", "[{at}] {text}");
        return false;
    }
    true
}

/// Hook the debugger into `engine`.
pub(crate) fn install(engine: &mut Engine, dbg: DebugHandle, cx: Shared) {
    let d = dbg.clone();
    #[allow(deprecated)] // "volatile", not deprecated
    engine.register_debugger(
        move |_, mut debugger| {
            let g = dlock(&d);
            if g.armed {
                for (path, line, _) in &g.breakpoints {
                    if let Ok(l) = u16::try_from(*line) {
                        debugger.break_points_mut().push(BreakPoint::AtPosition {
                            source: Some(path.as_str().into()),
                            pos: Position::new(l, 0),
                            enabled: true,
                        });
                    }
                }
            }
            debugger
        },
        move |context, event, node, source, pos| {
            let mut g = dlock(&dbg);
            let line = pos.line().unwrap_or(0) as u32;
            let recording = g.recording.as_ref().is_some_and(|r| !r.truncated);
            match event {
                DebuggerEvent::BreakPoint(_) if g.recording.is_none() && g.armed && !g.evaluating => {
                    // Once per statement (the line's sub-expressions report the breakpoint too).
                    if !matches!(node, ASTNode::Stmt(_)) {
                        return Ok(DebuggerCommand::Continue);
                    }
                    let (script, entity) = {
                        let c = lock(&cx);
                        (c.current_script.clone(), c.current_entity)
                    };
                    let at = source.unwrap_or(&script).to_string();
                    let opts = g.breakpoints.iter().find(|(p, l, _)| *p == at && *l == line).map(|b| b.2.clone()).unwrap_or_default();
                    if !opts.is_plain() {
                        // Evaluating runs the engine again (and this hook): not while holding the lock.
                        g.evaluating = true;
                        drop(g);
                        let stop = should_stop(&context, &opts, &cx, &format!("{at}:{line}"));
                        g = dlock(&dbg);
                        g.evaluating = false;
                        if !stop {
                            return Ok(DebuggerCommand::Continue);
                        }
                    }
                    let call = g.call.clone();
                    let mut rec = Recording { start_level: context.call_level(), script, entity, call, steps: Vec::new(), truncated: false };
                    record(&mut rec, &context, line, None, &cx);
                    g.recording = Some(rec);
                    Ok(DebuggerCommand::StepInto)
                }
                DebuggerEvent::Step | DebuggerEvent::BreakPoint(_) if recording => {
                    // Statements only (not their sub-expressions); Rhai marks a function's entry
                    // with a `Noop` at its `{`, which is not a step anyone wants.
                    if matches!(node, ASTNode::Stmt(s) if !matches!(s, Stmt::Block(..) | Stmt::Noop(..)))
                        && let Some(rec) = g.recording.as_mut()
                    {
                        record(rec, &context, line, None, &cx);
                    }
                    Ok(if g.recording.as_ref().is_some_and(|r| r.truncated) { DebuggerCommand::Continue } else { DebuggerCommand::StepInto })
                }
                DebuggerEvent::FunctionExitWithValue(v) if recording => {
                    // Script functions only (`index$set$` and friends are Rhai internals).
                    let internal = context
                        .global_runtime_state()
                        .debugger()
                        .call_stack()
                        .last()
                        .is_some_and(|f| f.fn_name.contains('$'));
                    if !internal
                        && let Some(rec) = g.recording.as_mut()
                        && context.call_level() >= rec.start_level
                    {
                        // The return step sits on the function's closing `}`.
                        let line = if line > 0 { line } else { rec.steps.last().map_or(0, |s| s.line) };
                        record(rec, &context, line, Some(v), &cx);
                    }
                    Ok(DebuggerCommand::StepInto)
                }
                _ => Ok(DebuggerCommand::Continue),
            }
        },
    );
}

/// The recording made during the call that just ended, if any.
pub(crate) fn take_trace(dbg: &DebugHandle, cx: &Shared) -> Option<ScriptTrace> {
    let rec = dlock(dbg).recording.take()?;
    let entity = bevy::prelude::Entity::try_from_bits(rec.entity)?;
    let entity_name = lock(cx).entities.get(&rec.entity).map(|e| e.name.clone()).unwrap_or_default();
    Some(ScriptTrace { script: rec.script, entity, entity_name, call: rec.call, steps: rec.steps, truncated: rec.truncated })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_becomes_a_variable_outside_strings() {
        assert_eq!(with_this("this.speed > 2.0 && this_one"), "__this.speed > 2.0 && this_one");
        assert_eq!(with_this("\"this\" + this.name"), "\"this\" + __this.name");
        assert_eq!(with_this(r#""a \" this" + this"#), r#""a \" this" + __this"#);
    }

    #[test]
    fn log_messages_fill_in_expressions() {
        assert_eq!(interpolate("x = {x}, y = {y + 1}!", |e| format!("<{e}>")), "x = <x>, y = <y + 1>!");
        assert_eq!(interpolate("no parts", |_| unreachable!()), "no parts");
        assert_eq!(interpolate("open { only", |e| e.to_string()), "open { only");
    }

    #[test]
    fn the_entity_variable_name_is_valid_rhai() {
        let mut scope = rhai::Scope::new();
        scope.push("__this", 5_i64);
        let v = Engine::new().eval_expression_with_scope::<i64>(&mut scope, &with_this("this + 1")).unwrap();
        assert_eq!(v, 6);
    }
}
