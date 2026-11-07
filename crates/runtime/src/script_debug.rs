//! Script debugging data, shared by the scripting plugin (which records) and
//! the editor (which sets breakpoints and shows what was recorded).
//!
//! A script can't be suspended in the middle of a frame (it reads the world
//! while it runs), so a breakpoint records instead: from the breakpoint line to
//! the end of that call (`update`, `start`, `on_message` …), every statement
//! is a [`TraceStep`] with the line, the local variables, the entity's `this.`
//! variables and the call stack. The game pauses at the end of that frame and
//! Step Into / Over / Out / Back move through the recorded steps.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

/// Where the scripts' time goes each frame (smoothed ms), for the Profiler:
/// building the world snapshot scripts read, running the Rhai calls, and
/// applying what they changed.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct ScriptFrameTimes {
    pub snapshot_ms: f32,
    pub run_ms: f32,
    pub apply_ms: f32,
    /// Entities in the snapshot / scripted entities.
    pub entities: usize,
    pub scripts: usize,
}

impl ScriptFrameTimes {
    pub fn record(&mut self, snapshot: f32, run: f32, apply: f32, entities: usize, scripts: usize) {
        let ema = |old: f32, new: f32| if old == 0.0 { new } else { old * 0.9 + new * 0.1 };
        self.snapshot_ms = ema(self.snapshot_ms, snapshot);
        self.run_ms = ema(self.run_ms, run);
        self.apply_ms = ema(self.apply_ms, apply);
        self.entities = entities;
        self.scripts = scripts;
    }
}

/// What a breakpoint does besides stopping.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BreakpointOptions {
    /// Stop only when this Rhai expression is true. It sees the statement's
    /// local variables and `this`, e.g. `this.speed > 2.0`.
    pub condition: Option<String>,
    /// A logpoint: log this message to the Console instead of stopping; each
    /// `{expr}` part is evaluated, e.g. `speed = {this.speed}`.
    pub log: Option<String>,
}

impl BreakpointOptions {
    /// Blank texts count as none.
    pub fn new(condition: Option<String>, log: Option<String>) -> Self {
        let clean = |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        Self { condition: clean(condition), log: clean(log) }
    }

    /// A plain breakpoint: always stops.
    pub fn is_plain(&self) -> bool {
        self.condition.is_none() && self.log.is_none()
    }
}

/// Breakpoints per script (asset-relative path, e.g. `scripts/spinner.rhai`) and 1-based line.
#[derive(Resource, Default, Clone, Debug)]
pub struct ScriptBreakpoints {
    pub lines: BTreeMap<String, BTreeSet<u32>>,
    /// The breakpoints that have a condition or a log message.
    pub options: BTreeMap<(String, u32), BreakpointOptions>,
    /// Increases with every change.
    pub generation: u64,
}

impl ScriptBreakpoints {
    pub fn has(&self, script: &str, line: u32) -> bool {
        self.lines.get(script).is_some_and(|l| l.contains(&line))
    }

    /// Returns whether the breakpoint is now set.
    pub fn set(&mut self, script: &str, line: u32, on: bool) -> bool {
        let set = self.lines.entry(script.to_string()).or_default();
        let changed = if on { set.insert(line) } else { set.remove(&line) };
        if set.is_empty() {
            self.lines.remove(script);
        }
        if !on {
            self.options.remove(&(script.to_string(), line));
        }
        if changed {
            self.generation += 1;
        }
        on
    }

    pub fn options(&self, script: &str, line: u32) -> Option<&BreakpointOptions> {
        self.options.get(&(script.to_string(), line))
    }

    /// Set a breakpoint with these options (a plain one when they are empty).
    pub fn set_options(&mut self, script: &str, line: u32, opts: BreakpointOptions) {
        self.set(script, line, true);
        let key = (script.to_string(), line);
        let changed =
            if opts.is_plain() { self.options.remove(&key).is_some() } else { self.options.insert(key, opts.clone()) != Some(opts) };
        if changed {
            self.generation += 1;
        }
    }

    /// Every breakpoint with its options.
    pub fn all_with_options(&self) -> Vec<(String, u32, BreakpointOptions)> {
        self.all()
            .into_iter()
            .map(|(s, l)| {
                let o = self.options(&s, l).cloned().unwrap_or_default();
                (s, l, o)
            })
            .collect()
    }

    pub fn toggle(&mut self, script: &str, line: u32) -> bool {
        let on = !self.has(script, line);
        self.set(script, line, on)
    }

    pub fn all(&self) -> Vec<(String, u32)> {
        self.lines.iter().flat_map(|(s, l)| l.iter().map(move |n| (s.clone(), *n))).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Lines were inserted (`delta` > 0) or deleted (< 0) in `script`, leaving
    /// the cursor on line `cursor`: breakpoints below the edit move with their
    /// lines; ones on deleted lines join the line the cursor is on.
    pub fn shift(&mut self, script: &str, cursor: u32, delta: i32) {
        if delta == 0 {
            return;
        }
        let Some(set) = self.lines.get_mut(script) else { return };
        let anchor = if delta > 0 { cursor.saturating_sub(delta as u32) } else { cursor };
        let gone = delta.unsigned_abs();
        let map = |l: u32| {
            if l <= anchor {
                l
            } else if delta < 0 && l <= anchor + gone {
                anchor.max(1)
            } else {
                (l as i64 + delta as i64).max(1) as u32
            }
        };
        let moved: BTreeSet<u32> = set.iter().map(|&l| map(l)).collect();
        if moved != *set {
            *set = moved;
            // Options move with their line (on a merge, the topmost one's are kept).
            let script = script.to_string();
            let keys: Vec<(String, u32)> =
                self.options.range((script.clone(), 0)..=(script.clone(), u32::MAX)).map(|(k, _)| k.clone()).collect();
            let mut moved_opts = Vec::new();
            for k in keys {
                if let Some(o) = self.options.remove(&k) {
                    moved_opts.push((map(k.1), o));
                }
            }
            for (l, o) in moved_opts {
                self.options.entry((script.clone(), l)).or_insert(o);
            }
            self.generation += 1;
        }
    }
}

/// One recorded statement (the state just before it runs), or a function's return.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TraceStep {
    pub line: u32,
    /// Script call depth (1 = the callback the engine called, 2 = a function it called …).
    pub depth: usize,
    pub function: String,
    pub locals: Vec<(String, String)>,
    /// The `this.name` variables of the entity the script runs on.
    pub this_vars: Vec<(String, String)>,
    /// Innermost first: `function (line)`.
    pub stack: Vec<String>,
    /// Set on a function's return step: the value it returned.
    pub returned: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScriptTrace {
    pub script: String,
    pub entity: Entity,
    pub entity_name: String,
    /// The callback that hit the breakpoint (`update`, `start`, `on_message` …).
    pub call: String,
    pub steps: Vec<TraceStep>,
    /// More steps than the recording keeps.
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepAction {
    /// The next recorded statement (into called functions).
    Into,
    /// The next statement in this function or its callers.
    Over,
    /// The next statement after this function returns.
    Out,
    /// One step back.
    Back,
}

impl StepAction {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "into" | "step_into" => Some(Self::Into),
            "over" | "step_over" | "next" => Some(Self::Over),
            "out" | "step_out" => Some(Self::Out),
            "back" | "prev" | "previous" => Some(Self::Back),
            _ => None,
        }
    }
}

/// The trace being looked at (the game is paused while there is one).
#[derive(Resource, Default, Clone, Debug)]
pub struct ScriptDebugSession {
    pub trace: Option<ScriptTrace>,
    pub current: usize,
    /// Increases when a trace arrives or the current step changes.
    pub revision: u64,
}

impl ScriptDebugSession {
    pub fn start(&mut self, trace: ScriptTrace) {
        self.trace = Some(trace);
        self.current = 0;
        self.revision += 1;
    }

    pub fn clear(&mut self) {
        if self.trace.take().is_some() {
            self.revision += 1;
        }
        self.current = 0;
    }

    pub fn step_now(&self) -> Option<&TraceStep> {
        self.trace.as_ref()?.steps.get(self.current)
    }

    /// Moves to another recorded step; false at the end (or start) of the recording.
    pub fn step(&mut self, action: StepAction) -> bool {
        let Some(trace) = &self.trace else { return false };
        let Some(cur) = trace.steps.get(self.current) else { return false };
        let after = trace.steps.iter().enumerate().skip(self.current + 1);
        let next = match action {
            StepAction::Into => (self.current + 1 < trace.steps.len()).then_some(self.current + 1),
            StepAction::Over => after.clone().find(|(_, s)| s.depth <= cur.depth).map(|(i, _)| i),
            StepAction::Out => after.clone().find(|(_, s)| s.depth < cur.depth).map(|(i, _)| i),
            StepAction::Back => self.current.checked_sub(1),
        };
        match next {
            Some(i) => {
                self.current = i;
                self.revision += 1;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(depths: &[usize]) -> ScriptTrace {
        ScriptTrace {
            script: "scripts/a.rhai".into(),
            entity: Entity::PLACEHOLDER,
            entity_name: "A".into(),
            call: "update".into(),
            steps: depths.iter().enumerate().map(|(i, d)| TraceStep { line: i as u32 + 1, depth: *d, ..default() }).collect(),
            truncated: false,
        }
    }

    #[test]
    fn stepping_follows_call_depth() {
        let mut s = ScriptDebugSession::default();
        // update: line 1, calls helper (depth 2: lines 2, 3), back in update: 4, 5.
        s.start(trace(&[1, 2, 2, 1, 1]));
        assert!(s.step(StepAction::Over));
        assert_eq!(s.current, 3, "over the helper call");
        assert!(s.step(StepAction::Back));
        assert_eq!(s.current, 2);
        assert!(s.step(StepAction::Out));
        assert_eq!(s.current, 3, "out of the helper");
        assert!(!s.step(StepAction::Out), "nothing recorded after update returns");
        assert!(s.step(StepAction::Into));
        assert_eq!(s.current, 4);
        assert!(!s.step(StepAction::Into), "end of the recording");
        let r = s.revision;
        s.clear();
        assert!(s.trace.is_none() && s.revision > r);
    }

    #[test]
    fn breakpoints_follow_inserted_and_deleted_lines() {
        let mut b = ScriptBreakpoints::default();
        for l in [3, 5, 9] {
            b.set("s", l, true);
        }
        // Enter at the end of line 4 (cursor now on 5): 5 and 9 move down.
        b.shift("s", 5, 1);
        assert_eq!(b.lines["s"].iter().copied().collect::<Vec<_>>(), vec![3, 6, 10]);
        // Backspace joins line 6 into 5 (cursor on 5): 6 joins 5, 10 moves up.
        b.shift("s", 5, -1);
        assert_eq!(b.lines["s"].iter().copied().collect::<Vec<_>>(), vec![3, 5, 9]);
        // Three lines pasted after line 1.
        b.shift("s", 4, 3);
        assert_eq!(b.lines["s"].iter().copied().collect::<Vec<_>>(), vec![6, 8, 12]);
        let g = b.generation;
        b.shift("s", 100, 2);
        assert_eq!(b.generation, g, "an edit below every breakpoint changes nothing");
    }

    #[test]
    fn options_follow_their_breakpoint() {
        let mut b = ScriptBreakpoints::default();
        b.set_options("s", 5, BreakpointOptions::new(Some("x > 1".into()), None));
        assert!(b.has("s", 5), "options set the breakpoint");
        b.shift("s", 3, 2);
        assert_eq!(b.options("s", 7).and_then(|o| o.condition.as_deref()), Some("x > 1"), "they move with the line");
        assert!(b.options("s", 5).is_none());
        b.set_options("s", 7, BreakpointOptions::new(Some("  ".into()), Some(String::new())));
        assert!(b.options("s", 7).is_none() && b.has("s", 7), "blank options make a plain breakpoint");
        b.set_options("s", 7, BreakpointOptions::new(None, Some("hi {x}".into())));
        assert_eq!(b.all_with_options()[0].2.log.as_deref(), Some("hi {x}"));
        b.set("s", 7, false);
        assert!(b.options.is_empty() && b.is_empty(), "clearing the breakpoint drops its options");
    }

    #[test]
    fn breakpoints_toggle() {
        let mut b = ScriptBreakpoints::default();
        assert!(b.toggle("scripts/a.rhai", 3));
        assert!(b.has("scripts/a.rhai", 3));
        assert!(!b.toggle("scripts/a.rhai", 3));
        assert!(b.is_empty(), "empty scripts are dropped");
        b.set("scripts/a.rhai", 1, true);
        b.set("scripts/b.rhai", 2, true);
        assert_eq!(b.all(), vec![("scripts/a.rhai".to_string(), 1), ("scripts/b.rhai".to_string(), 2)]);
    }
}
