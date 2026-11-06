# To do

What is being worked on and what comes next. Finished items move to
[DONE.md](DONE.md); the goal is in [GOAL.md](GOAL.md).

## In progress

## Next
- [ ] One command table: the menu, the keyboard shortcuts and the Ctrl+K
      command list each name the same actions (Play, Save, Undo, panels …);
      make them read one list (name, shortcut, action, enabled-when) so a new
      command is added once.
- [ ] Split the largest files by concern (`ui/mod.rs`, `ui/code.rs`,
      `scripting/src/lib.rs` are 1000+ lines each).
- [ ] Rhai completion, next step: the fields of a component after
      `this.get("Name").` and a signature hint while typing a call's arguments.
- [ ] Script debugging, next step: conditional breakpoints (stop only when an
      expression is true) and logpoints.

## Rules for working here
- Build and test with `cargo build --workspace` / `cargo test --workspace`
  (2 jobs, 2 test threads); never `-p` (it rebuilds Bevy with other features).
- UI tests: only through the editor's API (screenshots, synthetic input), never
  the real mouse or keyboard, and without moving or focusing the window.
- After a feature: smoke test, docs, commit, refresh `dist/`.
